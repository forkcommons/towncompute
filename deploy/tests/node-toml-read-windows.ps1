# hub-host.ps1 must follow the llama.cpp runtime that node.toml records, in
# either TOML quote style. configure.ps1 writes a basic string
# ("C:\\Program Files\\..."), while LUCID's own save (for example after an admin
# approves a model) writes a literal string ('C:\Program Files\...'). A reader
# that only matched double quotes silently fell back to the Vulkan runtime.
#
# Runs the same Get-NodeTomlLlamaBinary that hub-host.ps1 dot-sources. Writes
# only under the temp folder.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\node-toml-read-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $here '..\windows\scripts\node-toml.ps1')

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('node-toml-read-' + [guid]::NewGuid().ToString('N'))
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

function Check-Path([string]$Label, [string]$Expected, [string]$Toml) {
    $path = Join-Path $tmp (([guid]::NewGuid().ToString('N')) + '.toml')
    Write-Toml $path $Toml
    $actual = Get-NodeTomlLlamaBinary -Path $path
    if ($null -eq $actual) {
        Not-Ok $Label 'got $null'
    }
    elseif ($actual -ceq $Expected) {
        Ok $Label
    }
    else {
        Not-Ok $Label "expected [$Expected], got [$actual]"
    }
}

try {
    $plain = 'C:\Program Files\TownCompute\lucid\runtime-cuda\llama-server.exe'

    # --- Basic string (configure.ps1): doubled backslashes -------------------
    Check-Path 'a double-quoted path gives the path' $plain @"
schema = 1
llama_server_binary = "C:\\Program Files\\TownCompute\\lucid\\runtime-cuda\\llama-server.exe"
llama_server_sha256 = "abc"
"@

    # --- Literal string (LUCID's own save): taken as written ----------------
    Check-Path 'a single-quoted path gives the path' $plain @"
schema = 1
llama_server_binary = 'C:\Program Files\TownCompute\lucid\runtime-cuda\llama-server.exe'
llama_server_sha256 = 'abc'
"@

    # --- Extended-length prefix is stripped ----------------------------------
    Check-Path 'a \\?\ single-quoted path is stripped' $plain @"
schema = 1
llama_server_binary = '\\?\C:\Program Files\TownCompute\lucid\runtime-cuda\llama-server.exe'
"@

    # --- Key inside a table is not the top-level key ------------------------
    $inTable = Join-Path $tmp 'in-table.toml'
    Write-Toml $inTable @"
schema = 1

[[model_profiles]]
name = "big"
llama_server_binary = '/in-table/llama-server.exe'
"@
    $actual = Get-NodeTomlLlamaBinary -Path $inTable
    if ($null -eq $actual) { Ok 'a key inside a table is ignored' }
    else { Not-Ok 'a key inside a table is ignored' "got [$actual]" }

    # --- Missing key --------------------------------------------------------
    $missing = Join-Path $tmp 'missing.toml'
    Write-Toml $missing @"
schema = 1
model_dirs = ['C:\Models']
"@
    $actual = Get-NodeTomlLlamaBinary -Path $missing
    if ($null -eq $actual) { Ok 'a missing key gives $null' }
    else { Not-Ok 'a missing key gives $null' "got [$actual]" }

    # --- Missing file -------------------------------------------------------
    $actual = Get-NodeTomlLlamaBinary -Path (Join-Path $tmp 'does-not-exist.toml')
    if ($null -eq $actual) { Ok 'a missing file gives $null' }
    else { Not-Ok 'a missing file gives $null' "got [$actual]" }

    # --- Upgrade replaces the key in either quote style ---------------------
    # Set-NodeToml is what configure.ps1 runs on upgrade. LUCID may have saved
    # the key as a literal string; the upgrade must replace that line too.
    $upgrade = Join-Path $tmp 'upgrade.toml'
    Write-Toml $upgrade @"
schema = 1
llama_server_binary = 'C:\Program Files\TownCompute\lucid\runtime-cuda\llama-server.exe'
llama_server_sha256 = 'oldsha'
"@
    $target = 'C:\Program Files\TownCompute\lucid\runtime\llama-server.exe'
    Set-NodeToml -Path $upgrade -Binary $target -Sha256 'newsha'
    $read = Get-NodeTomlLlamaBinary -Path $upgrade
    $sha = @(Get-Content -LiteralPath $upgrade) | Where-Object { $_ -match '^\s*llama_server_sha256\s*=' }
    if ($read -ceq $target -and $sha -match '"newsha"') {
        Ok 'an upgrade replaces the key whatever the quote style'
    }
    else {
        Not-Ok 'an upgrade replaces the key whatever the quote style' "binary=[$read] sha=[$sha]"
    }
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures -ne 0) {
    Write-Output "$failures failure(s)"
    exit 1
}
Write-Output 'all node-toml read tests passed'
