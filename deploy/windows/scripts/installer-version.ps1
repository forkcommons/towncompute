# Which TownCompute version a release installer holds, for the service's update,
# the helper's update, going back and the build. Prints "VERSION <number>" or
# "BAD <reason>". The file is named in TOWNCOMPUTE_SIGNED_FILE.
#
# The released .exe is launcher.cs with a zip behind it; the number is in the
# inner setup program in that zip. It is found the way the launcher finds it
# (the last TCSFX001 marker, then the zip directory), and only in bytes the
# signature covers.
$ErrorActionPreference = 'Stop'
$InnerName = 'TownCompute-Setup-inner.exe'
$temp = $null
$file = $null

function Read-At([long]$Offset, [int]$Length) {
    if ($Offset -lt 0 -or $Length -lt 0 -or $Offset + $Length -gt $file.Length) { throw 'the file is cut short' }
    $bytes = New-Object byte[] $Length
    $file.Position = $Offset
    $done = 0
    while ($done -lt $Length) {
        $read = $file.Read($bytes, $done, $Length - $done)
        if ($read -le 0) { throw 'the file is cut short' }
        $done += $read
    }
    , $bytes
}
function Read-U16([long]$Offset) { [BitConverter]::ToUInt16((Read-At $Offset 2), 0) }
function Read-U32([long]$Offset) { [long][BitConverter]::ToUInt32((Read-At $Offset 4), 0) }

try {
    $file = [IO.File]::OpenRead($env:TOWNCOMPUTE_SIGNED_FILE)

    # Where the signed bytes end: at the certificate table, or at the file's end.
    $optional = (Read-U32 0x3C) + 24
    $directories = $optional + $(if ((Read-U16 $optional) -eq 0x20B) { 112 } else { 96 })
    $signedEnd = Read-U32 ($directories + 32)
    if ($signedEnd -eq 0) { $signedEnd = $file.Length }
    elseif ($signedEnd + (Read-U32 ($directories + 36)) -ne $file.Length) { throw 'bytes follow the signature' }

    $count = [int][Math]::Min($file.Length, 2MB)
    $text = [Text.Encoding]::GetEncoding(28591).GetString((Read-At ($file.Length - $count) $count))
    $found = $text.LastIndexOf('TCSFX001', [StringComparison]::Ordinal)
    if ($found -lt 0) { throw 'no TownCompute payload' }
    $marker = $file.Length - $count + $found
    # Signing pads to 8 bytes. A marker anywhere else was put there later.
    $gap = $signedEnd - $marker - 8
    if ($gap -lt 0 -or $gap -gt 7) { throw 'the payload marker is not where the launcher was signed' }
    $zipEnd = $marker - 8
    $zipStart = $zipEnd - [BitConverter]::ToInt64((Read-At $zipEnd 8), 0)

    $count = [int][Math]::Min($zipEnd - $zipStart, 65557)
    $text = [Text.Encoding]::GetEncoding(28591).GetString((Read-At ($zipEnd - $count) $count))
    $found = $text.LastIndexOf("PK$([char]5)$([char]6)", [StringComparison]::Ordinal)
    if ($found -lt 0) { throw 'the payload is not a zip' }
    $record = $zipEnd - $count + $found
    $entry = $zipStart + (Read-U32 ($record + 16))
    $inner = @()
    foreach ($n in 1..(Read-U16 ($record + 10))) {
        if ((Read-U32 $entry) -ne 0x02014B50) { throw 'the zip directory is damaged' }
        $nameLength = Read-U16 ($entry + 28)
        $name = [Text.Encoding]::UTF8.GetString((Read-At ($entry + 46) $nameLength))
        if ($name -ieq $InnerName) {
            $inner += , @((Read-U16 ($entry + 10)), (Read-U32 ($entry + 20)), (Read-U32 ($entry + 42)))
        }
        $entry += 46 + $nameLength + (Read-U16 ($entry + 30)) + (Read-U16 ($entry + 32))
    }
    if ($inner.Count -ne 1) { throw "$($inner.Count) setup programs in the payload" }
    $method, $size, $header = $inner[0]
    if ($method -ne 0) { throw 'the setup program is compressed' }
    $header += $zipStart
    $data = $header + 30 + (Read-U16 ($header + 26)) + (Read-U16 ($header + 28))

    $temp = Join-Path ([IO.Path]::GetTempPath()) ('towncompute-version-' + [Guid]::NewGuid().ToString('N') + '.exe')
    $out = [IO.File]::Open($temp, 'CreateNew')
    try {
        for ($done = 0L; $done -lt $size; $done += $part.Length) {
            $part = Read-At ($data + $done) ([int][Math]::Min($size - $done, 1MB))
            $out.Write($part, 0, $part.Length)
        }
    }
    finally { $out.Dispose() }
    $version = ([string][Diagnostics.FileVersionInfo]::GetVersionInfo($temp).ProductVersion).Trim()
    if ($version -notmatch '^[0-9]+(\.[0-9]+){2}([-+][0-9A-Za-z.+-]+)?$') { throw 'the setup program has no version' }
    "VERSION $version"
}
catch { "BAD $($_.Exception.Message)" }
finally {
    if ($file) { $file.Dispose() }
    if ($temp) { Remove-Item -LiteralPath $temp -Force -ErrorAction SilentlyContinue }
}
