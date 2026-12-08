# An install and an upgrade must not wipe LUCID's node.toml. A fresh install
# gets the three lines as before; an existing file keeps every other line
# (model folders with \\?\ paths, approved model lists, peer labels, the new
# [[model_profiles]] tables) and only the runtime keys change. Missing keys are
# added before the first table header; a key inside a table is left alone.
#
# Runs the same Set-NodeToml that configure.ps1 dot-sources. Writes only under
# the temp folder.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\node-toml-keep-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $here '..\windows\scripts\node-toml.ps1')

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('node-toml-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$failures = 0

function Ok([string]$Label) { Write-Output "ok - $Label" }

function Not-Ok([string]$Label, [string]$Why) {
    Write-Output "not ok - $Label"
    Write-Output "  $Why"
    $script:failures++
}

function Write-Toml([string]$Path, [string]$Text) {
    [System.IO.File]::WriteAllText($Path, $Text, [System.Text.Encoding]::ASCII)
}

function Write-TomlUtf8([string]$Path, [string]$Text) {
    [System.IO.File]::WriteAllText($Path, $Text, (New-Object System.Text.UTF8Encoding($false)))
}

function Get-Utf8Bytes([string]$Text) {
    return (New-Object System.Text.UTF8Encoding($false)).GetBytes($Text)
}

function Test-BytesContain([byte[]]$Haystack, [byte[]]$Needle) {
    if ($Needle.Length -eq 0 -or $Needle.Length -gt $Haystack.Length) { return $false }
    for ($i = 0; $i -le $Haystack.Length - $Needle.Length; $i++) {
        $match = $true
        for ($j = 0; $j -lt $Needle.Length; $j++) {
            if ($Haystack[$i + $j] -ne $Needle[$j]) { $match = $false; break }
        }
        if ($match) { return $true }
    }
    return $false
}

function Check-Lines([string]$Label, [string[]]$Expected, [string[]]$Actual) {
    if ($Expected.Count -ne $Actual.Count) {
        Not-Ok $Label "expected $($Expected.Count) lines, got $($Actual.Count)"
        return
    }
    for ($i = 0; $i -lt $Expected.Count; $i++) {
        if ($Expected[$i] -cne $Actual[$i]) {
            Not-Ok $Label "line $($i + 1): expected [$($Expected[$i])], got [$($Actual[$i])]"
            return
        }
    }
    Ok $Label
}

try {
    $binary = 'C:\Program Files\TownCompute\lucid\runtime\llama-server.exe'
    $binLine = 'llama_server_binary = "C:\\Program Files\\TownCompute\\lucid\\runtime\\llama-server.exe"'

    # --- Fresh install ------------------------------------------------------
    $fresh = Join-Path $tmp 'fresh\node.toml'
    New-Item -ItemType Directory -Path (Split-Path -Parent $fresh) | Out-Null
    Set-NodeToml -Path $fresh -Binary $binary -Sha256 'abc123'
    Check-Lines 'a fresh install writes the three lines as before' @(
        'schema = 1',
        $binLine,
        'llama_server_sha256 = "abc123"'
    ) @(Get-Content -LiteralPath $fresh)
    $bytes = [System.IO.File]::ReadAllBytes($fresh)
    if ($bytes.Length -gt 0 -and $bytes[0] -eq 0xEF) {
        Not-Ok 'the fresh file has no BOM' 'the file starts with a BOM'
    }
    else {
        Ok 'the fresh file has no BOM'
    }

    # --- Existing file: settings survive, only the runtime keys change ------
    $existing = Join-Path $tmp 'existing\node.toml'
    New-Item -ItemType Directory -Path (Split-Path -Parent $existing) | Out-Null
    Write-Toml $existing @'
# Saved by the admin.
schema = 1
model_dirs = ['\\?\C:\Models', 'D:\models']
approved_provide_models = ['qwen3-8b', 'llama-3.2-3b']
approved_model_sources = ['local']
approved_local_models = ['qwen3-8b']
onboarding_completed = true
llama_server_binary = '/old/runtime/llama-server.exe'
llama_server_sha256 = 'oldsha'

[peer_labels]
abc = "Basement PC"

[cluster]
enabled = true

[[model_profiles]]
name = "big"
ctx = 8192

[[model_profiles]]
name = "small"
ctx = 2048
'@
    $before = @(Get-Content -LiteralPath $existing)
    Set-NodeToml -Path $existing -Binary $binary -Sha256 'newsha'

    $expected = New-Object System.Collections.Generic.List[string]
    foreach ($line in $before) {
        if ($line -match '^llama_server_binary\s*=') { $expected.Add($binLine) }
        elseif ($line -match '^llama_server_sha256\s*=') { $expected.Add('llama_server_sha256 = "newsha"') }
        else { $expected.Add($line) }
    }
    Check-Lines 'an upgrade keeps every other line and replaces only the runtime keys' `
        $expected.ToArray() @(Get-Content -LiteralPath $existing)

    # Both runtime keys must stay above the first table header.
    $after = @(Get-Content -LiteralPath $existing)
    $table = -1
    for ($i = 0; $i -lt $after.Count; $i++) {
        if ($after[$i] -match '^\s*\[') { $table = $i; break }
    }
    $binIndex = [array]::IndexOf($after, $binLine)
    $shaIndex = [array]::IndexOf($after, 'llama_server_sha256 = "newsha"')
    if ($table -ge 0 -and $binIndex -ge 0 -and $binIndex -lt $table -and $shaIndex -ge 0 -and $shaIndex -lt $table) {
        Ok 'runtime keys stay above the first table header'
    }
    else {
        Not-Ok 'runtime keys stay above the first table header' `
            "table=$table bin=$binIndex sha=$shaIndex"
    }

    # The model_dirs line with the \\?\ path is untouched.
    if ($after -ccontains "model_dirs = ['\\?\C:\Models', 'D:\models']") {
        Ok 'the model_dirs line with the \\?\ path is untouched'
    }
    else {
        Not-Ok 'the model_dirs line with the \\?\ path is untouched' 'the line changed'
    }

    # --- Missing runtime keys are inserted before the first table -----------
    $nokeys = Join-Path $tmp 'nokeys\node.toml'
    New-Item -ItemType Directory -Path (Split-Path -Parent $nokeys) | Out-Null
    Write-Toml $nokeys @'
schema = 1
model_dirs = ['\\?\C:\Models']

[peer_labels]
abc = "Basement PC"
'@
    Set-NodeToml -Path $nokeys -Binary $binary -Sha256 'newsha'
    Check-Lines 'missing runtime keys are added before the first table header' @(
        'schema = 1',
        "model_dirs = ['\\?\C:\Models']",
        '',
        $binLine,
        'llama_server_sha256 = "newsha"',
        '[peer_labels]',
        'abc = "Basement PC"'
    ) @(Get-Content -LiteralPath $nokeys)

    # --- A key inside a table is not touched --------------------------------
    $intable = Join-Path $tmp 'intable\node.toml'
    New-Item -ItemType Directory -Path (Split-Path -Parent $intable) | Out-Null
    Write-Toml $intable @'
schema = 1
llama_server_binary = "/top/llama-server.exe"
llama_server_sha256 = "topsha"

[[model_profiles]]
name = "big"
llama_server_binary = "/in-table/llama-server.exe"
'@
    Set-NodeToml -Path $intable -Binary $binary -Sha256 'newsha'
    $lines = @(Get-Content -LiteralPath $intable)
    if ($lines -ccontains 'llama_server_binary = "/in-table/llama-server.exe"') {
        Ok 'a llama_server_binary inside a table is left alone'
    }
    else {
        Not-Ok 'a llama_server_binary inside a table is left alone' 'the in-table line changed'
    }
    if ($lines[1] -ceq $binLine) {
        Ok 'the top-level llama_server_binary is still replaced'
    }
    else {
        Not-Ok 'the top-level llama_server_binary is still replaced' "got [$($lines[1])]"
    }

    # --- Missing schema is added at the top ---------------------------------
    $noschema = Join-Path $tmp 'noschema\node.toml'
    New-Item -ItemType Directory -Path (Split-Path -Parent $noschema) | Out-Null
    Write-Toml $noschema "llama_server_binary = `"/old/llama-server.exe`"`r`nllama_server_sha256 = `"oldsha`"`r`n"
    Set-NodeToml -Path $noschema -Binary $binary -Sha256 'newsha'
    $first = @(Get-Content -LiteralPath $noschema)[0]
    if ($first -ceq 'schema = 1') {
        Ok 'a missing schema is added at the top'
    }
    else {
        Not-Ok 'a missing schema is added at the top' "first line is [$first]"
    }

    # --- Non-ASCII text is kept byte for byte (UTF-8 without BOM) -----------
    # LUCID writes node.toml as UTF-8. A model folder with a non-ASCII letter
    # must not turn into '?' (Windows PowerShell 5.1 reads a no-BOM file as the
    # ANSI code page) and the file must still have no BOM.
    $unicode = Join-Path $tmp 'unicode\node.toml'
    New-Item -ItemType Directory -Path (Split-Path -Parent $unicode) | Out-Null
    # Built from char codes so this script stays pure ASCII and Windows
    # PowerShell 5.1 does not depend on the .ps1 file's own encoding.
    $eDiaeresis = [char]0x00EB   # 'e' with diaeresis, as in Zoe
    $eGrave = [char]0x00E8       # 'e' with grave, as in Modeles
    $modelLine = "model_dirs = ['\\?\C:\Users\Zo" + $eDiaeresis + "\models', '\\?\D:\Mod" + $eGrave + "les']"
    $unicodeText = "schema = 1`n$modelLine`nllama_server_binary = '/old/runtime/llama-server.exe'`nllama_server_sha256 = 'oldsha'`n"
    Write-TomlUtf8 $unicode $unicodeText
    Set-NodeToml -Path $unicode -Binary $binary -Sha256 'newsha'

    $afterText = [System.IO.File]::ReadAllText($unicode, (New-Object System.Text.UTF8Encoding($false)))
    if ($afterText.Contains($modelLine)) {
        Ok 'the non-ASCII model_dirs line is unchanged (UTF-8 read)'
    }
    else {
        Not-Ok 'the non-ASCII model_dirs line is unchanged (UTF-8 read)' "read back [$afterText]"
    }

    $afterBytes = [System.IO.File]::ReadAllBytes($unicode)
    if (Test-BytesContain $afterBytes (Get-Utf8Bytes $modelLine)) {
        Ok 'the non-ASCII model_dirs line is unchanged (raw bytes)'
    }
    else {
        Not-Ok 'the non-ASCII model_dirs line is unchanged (raw bytes)' 'the UTF-8 bytes of the line are not in the file'
    }
    if ($afterBytes.Length -ge 3 -and $afterBytes[0] -eq 0xEF -and $afterBytes[1] -eq 0xBB -and $afterBytes[2] -eq 0xBF) {
        Not-Ok 'the non-ASCII file has no BOM' 'the file starts with a UTF-8 BOM'
    }
    else {
        Ok 'the non-ASCII file has no BOM'
    }
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures -ne 0) {
    Write-Output "$failures failure(s)"
    exit 1
}
Write-Output 'all node-toml tests passed'
