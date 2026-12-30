# Which TownCompute version a release installer holds, for the service's update,
# the helper's update, going back and the build. Prints "VERSION <number>" or
# "BAD <reason>", or "UNCHECKED <reason>" when this computer could not read or
# write. The file is named in TOWNCOMPUTE_SIGNED_FILE.
#
# The released .exe is launcher.cs with a zip behind it; the number is in the
# inner setup program in that zip. It is found by the launcher's own rule: the
# payload ends where the signed bytes end.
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

    # The same rule as FindPayload in launcher.cs.
    $pe = Read-U32 0x3C
    $optional = $pe + 24
    $directories = $optional + $(if ((Read-U16 $optional) -eq 0x20B) { 112 } else { 96 })
    $tableAt = Read-U32 ($directories + 32)
    $tableSize = Read-U32 ($directories + 36)
    $programEnd = 0L
    $sectionTable = $optional + (Read-U16 ($pe + 20))
    for ($i = 0; $i -lt (Read-U16 ($pe + 6)); $i++) {
        $section = $sectionTable + 40 * $i
        $programEnd = [Math]::Max($programEnd, (Read-U32 ($section + 16)) + (Read-U32 ($section + 20)))
    }

    $signedEnd = $file.Length
    $padding = 0
    $latin = [Text.Encoding]::GetEncoding(28591)
    if ($tableAt -ne 0 -or $tableSize -ne 0) {
        if ($tableAt + $tableSize -ne $file.Length -or $tableSize -gt 1MB) { throw 'bytes follow the signature' }
        if ($latin.GetString((Read-At $tableAt $tableSize)).Contains('TCSFX001')) {
            throw 'the signature holds a payload'
        }
        $signedEnd = $tableAt
        $padding = 7
    }

    $zipEnd = -1L
    $take = [int][Math]::Min($signedEnd, 16 + $padding)
    $tail = Read-At ($signedEnd - $take) $take
    for ($pad = 0; $pad -le $padding; $pad++) {
        $at = $take - $pad - 8
        if ($at -lt 8 -or ($pad -gt 0 -and $tail[$take - $pad] -ne 0)) { break }
        if ($latin.GetString($tail, $at, 8) -cne 'TCSFX001') { continue }
        $zipEnd = $signedEnd - $take + $at - 8
        break
    }
    if ($zipEnd -lt 0) { throw 'no TownCompute payload where the signed bytes end' }
    $length = [BitConverter]::ToInt64((Read-At $zipEnd 8), 0)
    if ($length -le 0 -or $length -gt $zipEnd - $programEnd) { throw 'the payload length is wrong' }
    $zipStart = $zipEnd - $length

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
catch {
    # A full disk or a locked file says nothing about the installer.
    $cause = $_.Exception.GetBaseException()
    if ($cause -is [IO.IOException] -or $cause -is [UnauthorizedAccessException]) { "UNCHECKED $($cause.Message)" }
    else { "BAD $($_.Exception.Message)" }
}
finally {
    if ($file) { $file.Dispose() }
    if ($temp) { Remove-Item -LiteralPath $temp -Force -ErrorAction SilentlyContinue }
}
