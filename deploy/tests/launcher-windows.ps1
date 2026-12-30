# The installer launcher and installer-version.ps1 take the payload only from
# where the signed bytes end. Builds small packages whose "setup program" only
# writes a word to a file; no TownCompute installer is ever run.
# TC_LAUNCHER_SOURCE: another launcher.cs to run the same cases against.
# TC_RELEASED_INSTALLER: a signed release, read and copied, never run.
$ErrorActionPreference = 'Stop'
$windows = Join-Path $PSScriptRoot '..\windows'
$source = if ($env:TC_LAUNCHER_SOURCE) { $env:TC_LAUNCHER_SOURCE } else { Join-Path $windows 'launcher\launcher.cs' }
$versionScript = Join-Path $windows 'scripts\installer-version.ps1'
$csc = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$tmp = Join-Path ([IO.Path]::GetTempPath()) ('tc-launcher-test-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $tmp | Out-Null
$log = Join-Path $env:ProgramData 'TownCompute-install-error.log'
$logBefore = if (Test-Path -LiteralPath $log) { [IO.File]::ReadAllBytes($log) }
$script:failures = 0
function Check($label, $expected, $actual) {
    if ("$expected" -ceq "$actual") { "ok - $label" }
    else { "not ok - $label"; "    expected: $expected"; "    actual:   $actual"; $script:failures++ }
}

try {
    $launcher = Join-Path $tmp 'launcher.exe'
    & $csc /nologo /target:winexe /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll "/out:$launcher" $source
    if ($LASTEXITCODE -ne 0) { throw 'launcher compile failed' }

    $ran = Join-Path $tmp 'ran.txt'
    $env:TC_STANDIN_OUT = $ran
    function New-Payload($word) {
        $folder = Join-Path $tmp "payload-$word"
        New-Item -ItemType Directory -Force $folder | Out-Null
        $code = Join-Path $tmp "$word.cs"
        Set-Content -LiteralPath $code -Encoding ASCII -Value @(
            '[assembly: System.Reflection.AssemblyInformationalVersion("9.9.9")]'
            'class S { static int Main() {'
            "System.IO.File.WriteAllText(System.Environment.GetEnvironmentVariable(""TC_STANDIN_OUT""), ""$word""); return 7; } }")
        & $csc /nologo /target:winexe "/out:$(Join-Path $folder 'TownCompute-Setup-inner.exe')" $code
        if ($LASTEXITCODE -ne 0) { throw 'stand-in compile failed' }
        # Stored, not deflated, as 7z -mx=0 writes it. .NET's own zip writer cannot.
        $name = [Text.Encoding]::ASCII.GetBytes('TownCompute-Setup-inner.exe')
        $data = [IO.File]::ReadAllBytes((Join-Path $folder 'TownCompute-Setup-inner.exe'))
        $sizes = [byte[]]((New-Object byte[] 4) + [BitConverter]::GetBytes([int]$data.Length) * 1 +
            [BitConverter]::GetBytes([int]$data.Length) + [BitConverter]::GetBytes([int16]$name.Length))
        $header = [byte[]]([byte[]](0x50, 0x4B, 3, 4, 20, 0) + (New-Object byte[] 8) + $sizes + (New-Object byte[] 2) + $name)
        $central = [byte[]]([byte[]](0x50, 0x4B, 1, 2, 20, 0, 20, 0) + (New-Object byte[] 8) + $sizes +
            (New-Object byte[] 16) + $name)
        $end = [byte[]]([byte[]](0x50, 0x4B, 5, 6, 0, 0, 0, 0, 1, 0, 1, 0) +
            [BitConverter]::GetBytes([int]$central.Length) +
            [BitConverter]::GetBytes([int]($header.Length + $data.Length)) + (New-Object byte[] 2))
        $bytes = [byte[]]($header + $data + $central + $end)
        , [byte[]]($bytes + [BitConverter]::GetBytes([long]$bytes.Length) + [Text.Encoding]::ASCII.GetBytes('TCSFX001'))
    }
    $good = New-Payload 'good'
    $other = New-Payload 'other'
    $plain = [byte[]]([IO.File]::ReadAllBytes($launcher) + $good)

    # What signing does: zero padding to 8 bytes, the table, its entry in the
    # header. (The signature itself is not real; neither reader checks it.)
    function Add-Table([byte[]]$file, [byte[]]$inside, $padByte = 0) {
        $pad = (8 - $file.Length % 8) % 8
        $body = [byte[]](New-Object byte[] 64) + $inside
        $body += [byte[]](New-Object byte[] ((8 - $body.Length % 8) % 8))
        $table = [byte[]]([BitConverter]::GetBytes([int]($body.Length + 8)) + [byte[]](0, 2, 2, 0) + $body)
        $padding = [byte[]](New-Object byte[] $pad)
        if ($pad -gt 0) { $padding[$pad - 1] = $padByte }
        $signed = [byte[]]($file + $padding + $table)
        $optional = [BitConverter]::ToInt32($signed, 0x3C) + 24
        $entry = $optional + $(if ([BitConverter]::ToUInt16($signed, $optional) -eq 0x20B) { 112 } else { 96 }) + 32
        [BitConverter]::GetBytes([int]($file.Length + $pad)).CopyTo($signed, $entry)
        [BitConverter]::GetBytes([int]$table.Length).CopyTo($signed, $entry + 4)
        , $signed
    }

    $signed = Add-Table $plain (New-Object byte[] 0)
    $tooLong = [byte[]]$plain.Clone()
    [BitConverter]::GetBytes([long]$plain.Length).CopyTo($tooLong, $plain.Length - 16)
    # One byte more, so that there is padding to spoil.
    $odd = $plain
    if ($odd.Length % 8 -eq 0) { $odd = [byte[]]($odd[0..($odd.Length - $good.Length - 1)] + [byte[]](0) + $good) }

    $cases = @(
        @{ name = 'unsigned build'; bytes = $plain; runs = 'good' },
        @{ name = 'signed layout'; bytes = $signed; runs = 'good' },
        @{ name = 'a payload put inside the signature'; bytes = (Add-Table $plain $other); runs = '' },
        @{ name = 'a payload added behind an unsigned build'; bytes = [byte[]]($plain + $other + [byte[]](1)); runs = '' },
        @{ name = 'a cut unsigned build'; bytes = [byte[]]$plain[0..($plain.Length - 6)]; runs = '' },
        @{ name = 'a cut signed file'; bytes = [byte[]]$signed[0..($signed.Length - 20)]; runs = '' },
        @{ name = 'a length that reaches into the program'; bytes = $tooLong; runs = '' },
        @{ name = 'padding that is not zero'; bytes = (Add-Table $odd (New-Object byte[] 0) 1); runs = '' })
    $n = 0
    foreach ($case in $cases) {
        $n++
        $exe = Join-Path $tmp "case$n.exe"
        [IO.File]::WriteAllBytes($exe, $case.bytes)
        Remove-Item -LiteralPath $ran -ErrorAction SilentlyContinue
        $process = Start-Process -FilePath $exe -ArgumentList '/VERYSILENT' -PassThru
        if (-not $process.WaitForExit(60000)) { $process.Kill(); throw "$($case.name): the launcher did not end" }
        $word = if (Test-Path -LiteralPath $ran) { Get-Content -LiteralPath $ran -Raw } else { '' }
        Check "$($case.name): what runs" $case.runs $word
        Check "$($case.name): exit code" $(if ($case.runs) { 7 } else { 91 }) $process.ExitCode
        $env:TOWNCOMPUTE_SIGNED_FILE = $exe
        $answer = [string](& $versionScript)
        Check "$($case.name): version check" $(if ($case.runs) { 'VERSION 9.9.9' } else { 'BAD' }) ($answer -replace '^BAD .*', 'BAD')
    }

    if ($env:TC_RELEASED_INSTALLER) {
        $real = [IO.File]::ReadAllBytes($env:TC_RELEASED_INSTALLER)
        $optional = [BitConverter]::ToInt32($real, 0x3C) + 24
        $entry = $optional + $(if ([BitConverter]::ToUInt16($real, $optional) -eq 0x20B) { 112 } else { 96 }) + 32
        $at = [BitConverter]::ToInt32($real, $entry)
        $size = [BitConverter]::ToInt32($real, $entry + 4)
        $mark = [Text.Encoding]::GetEncoding(28591).GetString($real, $at - 16, 16).LastIndexOf('TCSFX001')
        "released layout: file $($real.Length), table at $at size $size, zero padding $(8 - $mark) after the marker"
        $env:TOWNCOMPUTE_SIGNED_FILE = $env:TC_RELEASED_INSTALLER
        Check 'the released installer' 'VERSION 0.1.15' ([string](& $versionScript))
        $extra = [byte[]]($other + (New-Object byte[] ((8 - $other.Length % 8) % 8)))
        # The new launcher's own reading of that file, without running it.
        $find = [Reflection.Assembly]::Load([IO.File]::ReadAllBytes($launcher)).GetType('Launcher').GetMethod(
            'FindPayload', [Reflection.BindingFlags]'NonPublic, Static')
        if ($find) {
            $stream = [IO.File]::OpenRead($env:TC_RELEASED_INSTALLER)
            try {
                $arguments = [object[]]@($stream, [long]0, [long]0)
                Check 'the launcher finds the released payload' 'True' $find.Invoke($null, $arguments)
                Check 'which ends at the marker' ($at - 7 - 8 - 8) ($arguments[1] + $arguments[2])
            }
            finally { $stream.Dispose() }
        }

        # Counted in the signature entry's own length, or only in
        # the table's. Whether Windows still says Valid depends on the computer.
        $copy = Join-Path $tmp 'released-changed.exe'
        foreach ($counted in $true, $false) {
            Copy-Item -LiteralPath $env:TC_RELEASED_INSTALLER -Destination $copy -Force
            $out = [IO.File]::Open($copy, 'Open', 'ReadWrite')
            try {
                $out.Position = $real.Length
                $out.Write($extra, 0, $extra.Length)
                $out.Position = $entry + 4
                $out.Write([BitConverter]::GetBytes([int]($size + $extra.Length)), 0, 4)
                if ($counted) {
                    $out.Position = $at
                    $out.Write([BitConverter]::GetBytes([int]([BitConverter]::ToInt32($real, $at) + $extra.Length)), 0, 4)
                }
            }
            finally { $out.Dispose() }
            "a payload inside the signature (counted=$counted): Windows says $((Get-AuthenticodeSignature -LiteralPath $copy).Status)"
            $env:TOWNCOMPUTE_SIGNED_FILE = $copy
            Check "and the version check refuses it (counted=$counted)" 'BAD the signature holds a payload' ([string](& $versionScript))
        }
    }
}
finally {
    Remove-Item Env:TC_STANDIN_OUT, Env:TOWNCOMPUTE_SIGNED_FILE -ErrorAction SilentlyContinue
    if ($null -ne $logBefore) { [IO.File]::WriteAllBytes($log, $logBefore) }
    else { Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
if ($script:failures) { "$($script:failures) failed"; exit 1 }
'all launcher tests passed'
