# The shipped third-party list and the Windows build must name the exact
# release the installers download. This test reads the pins from
# deploy\third-party.lock and checks that deploy\windows\licenses\THIRD-PARTY.md
# and build.ps1 agree, so a re-pin cannot silently leave the license page (or
# the NVIDIA CUDA notice) stale.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\third-party-licenses-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$lockPath = Join-Path $root 'deploy\third-party.lock'
$docPath = Join-Path $root 'deploy\windows\licenses\THIRD-PARTY.md'
$buildPath = Join-Path $root 'deploy\windows\build.ps1'

$failures = 0

function Ok([string]$Label) {
    Write-Output "ok - $Label"
}

function Not-Ok([string]$Label, [string]$Why) {
    Write-Output "not ok - $Label`: $Why"
    $script:failures++
}

function Read-Scalar([string]$Text, [string]$Key) {
    $pattern = '(?m)^\s*' + [regex]::Escape($Key) + '\s*=\s*"([^"]+)"'
    $m = [regex]::Match($Text, $pattern)
    if (-not $m.Success) { throw "deploy\third-party.lock has no $Key" }
    return $m.Groups[1].Value
}

$lock = Get-Content -Raw -LiteralPath $lockPath
$doc = Get-Content -Raw -LiteralPath $docPath
$build = Get-Content -Raw -LiteralPath $buildPath

$lucid = Read-Scalar $lock 'lucid_commit'
$tag = Read-Scalar $lock 'tag'
$llama = Read-Scalar $lock 'llama_build'

if ($doc.Contains($lucid)) { Ok "THIRD-PARTY.md names the pinned LUCID commit $lucid" }
else { Not-Ok 'THIRD-PARTY.md names the pinned LUCID commit' "no $lucid" }

if ($doc.Contains($tag)) { Ok "THIRD-PARTY.md names the pinned release $tag" }
else { Not-Ok 'THIRD-PARTY.md names the pinned release' "no $tag" }

if ($doc.Contains($llama)) { Ok "THIRD-PARTY.md names the llama.cpp release $llama" }
else { Not-Ok 'THIRD-PARTY.md names the llama.cpp release' "no $llama" }

# The Windows archive ships NVIDIA CUDA runtime DLLs. The notice must be named
# in the list and copied by the build whenever runtime-cuda ships.
if ($doc.Contains('NVIDIA-CUDA-NOTICE.txt')) { Ok 'THIRD-PARTY.md points at the NVIDIA CUDA notice' }
else { Not-Ok 'THIRD-PARTY.md points at the NVIDIA CUDA notice' 'no NVIDIA-CUDA-NOTICE.txt' }

if ($doc.Contains('runtime-cuda')) { Ok 'THIRD-PARTY.md names the CUDA runtime folder' }
else { Not-Ok 'THIRD-PARTY.md names the CUDA runtime folder' 'no runtime-cuda' }

if ($build.Contains('NVIDIA-CUDA-NOTICE.txt')) { Ok 'build.ps1 copies the NVIDIA CUDA notice' }
else { Not-Ok 'build.ps1 copies the NVIDIA CUDA notice' 'no NVIDIA-CUDA-NOTICE.txt' }

# Every package must carry the files NOTICE and the lists above point at.
$deb = Get-Content -Raw -LiteralPath (Join-Path $root 'deploy\linux\build-deb.sh')
$pkg = Get-Content -Raw -LiteralPath (Join-Path $root 'deploy\macos\build-pkg.sh')
foreach ($script in @(@('build.ps1', $build), @('build-deb.sh', $deb), @('build-pkg.sh', $pkg))) {
    foreach ($file in 'SEARXNG.txt', 'PYTHON.txt', 'THIRD_PARTY_LICENSES.txt') {
        if ($script[1].Contains($file)) { Ok "$($script[0]) writes $file" }
        else { Not-Ok "$($script[0]) writes $file" "no $file" }
    }
}

# The list of inner libraries must be for the versions that are pinned.
$inner = Join-Path $root 'deploy\windows\licenses\INNER-LIBRARIES.md'
$innerText = if (Test-Path -LiteralPath $inner) { Get-Content -Raw -LiteralPath $inner } else { '' }
$pins = Get-Content -Raw -LiteralPath (Join-Path $root 'deploy\searxng\pins.env')
$wheels = Get-Content -Raw -LiteralPath (Join-Path $root 'deploy\searxng\requirements-windows-x64.lock')
$pinned = @(
    "CPython $([regex]::Match($pins, '(?m)^PYTHON_VERSION=([0-9.]+)').Groups[1].Value)"
    "PostgreSQL $([regex]::Match($build, 'postgresql-([0-9.]+)-1-windows').Groups[1].Value)"
    "lxml/$([regex]::Match($wheels, '(?m)^lxml==([0-9.]+)').Groups[1].Value)/"
    "curl_cffi/$([regex]::Match($wheels, '(?m)^curl_cffi==([0-9.]+)').Groups[1].Value)/"
    "pydantic_core $([regex]::Match($wheels, '(?m)^pydantic_core==([0-9.]+)').Groups[1].Value)"
    "build $([regex]::Match((Get-Content -Raw -LiteralPath (Join-Path $root 'deploy\third-party.lock')), 'llama_build = "(b[0-9]+)"').Groups[1].Value)"
)
foreach ($name in $pinned) {
    if ($innerText.Contains($name)) { Ok "INNER-LIBRARIES.md is for $name" }
    else { Not-Ok "INNER-LIBRARIES.md is for $name" 'another version, or no file' }
}

# Each shipped proprietary runtime DLL is named in NOTICE and THIRD-PARTY.md,
# and a missing LLVM licence stops the build.
$notice = Get-Content -Raw -LiteralPath (Join-Path $root 'NOTICE')
$dlls = [regex]::Matches([regex]::Match($build, '(?s)\$RuntimeDlls = @\((.*?)\)').Groups[1].Value, "'([^']+\.dll)'") |
    ForEach-Object { $_.Groups[1].Value }
foreach ($dll in @($dlls) + 'cudart64_13.dll') {
    if ($notice.Contains($dll) -and $doc.Contains($dll)) { Ok "NOTICE and THIRD-PARTY.md name $dll" }
    else { Not-Ok "NOTICE and THIRD-PARTY.md name $dll" 'missing' }
}
if ($build -match 'LICENSE-LLVM-OpenMP[^\r\n]*SilentlyContinue') {
    Not-Ok 'a missing LLVM licence stops the build' 'the copy ignores errors'
} else { Ok 'a missing LLVM licence stops the build' }

# Stack Builder and its wxWidgets DLLs come with the PostgreSQL zip and are not
# shipped; their licence is not listed for something that is not there.
if ($build -match "stackbuilder\.exe'[^\r\n]*'wx\*\.dll'") { Ok 'the build removes Stack Builder and wxWidgets' }
else { Not-Ok 'the build removes Stack Builder and wxWidgets' 'no such step' }
$innerList = Get-Content -Raw -LiteralPath (Join-Path $root 'deploy\windows\licenses\INNER-LIBRARIES.md')
if ($innerList -notmatch 'wxWidgets') { Ok 'wxWidgets is not listed as shipped' }
else { Not-Ok 'wxWidgets is not listed as shipped' 'INNER-LIBRARIES.md lists it' }

# libcurl.dll of the PostgreSQL zip served Stack Builder alone, so it goes too.
# curl_cffi carries its own libcurl, whose terms stay.
if ($build -match "'libcurl\.dll'") { Ok 'the build removes libcurl' }
else { Not-Ok 'the build removes libcurl' 'no such step' }
if ($innerList -notmatch '(?m)^\| libcurl \|') { Ok 'libcurl is not listed for PostgreSQL' }
else { Not-Ok 'libcurl is not listed for PostgreSQL' 'INNER-LIBRARIES.md lists it' }

# Python on Linux and macOS ships Tk with the itcl and Thread extensions, and
# its PYTHON.txt has none of their terms.
$innerTexts = Get-Content -Raw -LiteralPath (Join-Path $root 'deploy\windows\licenses\INNER-LIBRARIES-TEXTS.txt')
foreach ($library in 'tcl', 'tk', 'itcl', 'thread') {
    if ($innerTexts -match "(?m)^CPython build library: $library\r?$") { Ok "the $library terms are there" }
    else { Not-Ok "the $library terms are there" 'no section' }
}

# The two MPL-2.0 crates: the licence text is installed and NOTICE names them.
$mpl = Join-Path $root 'deploy\windows\licenses\MPL-2.0.txt'
if ((Test-Path -LiteralPath $mpl) -and (Get-Content -Raw -LiteralPath $mpl) -match 'Mozilla Public License Version 2\.0') {
    Ok 'the MPL-2.0 text is there'
} else { Not-Ok 'the MPL-2.0 text is there' 'no MPL-2.0.txt' }
foreach ($crate in 'attohttpc', 'option-ext') {
    if ($notice -match "(?m)^\| .*$crate.*MPL-2\.0") { Ok "NOTICE names $crate with MPL-2.0" }
    else { Not-Ok "NOTICE names $crate with MPL-2.0" 'no line' }
}

# PowerShell variable names ignore case. A loop variable spelled like a variable
# of the script would leave the script's one changed after the loop.
$ast = [System.Management.Automation.Language.Parser]::ParseFile($buildPath, [ref]$null, [ref]$null)
$set = @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.AssignmentStatementAst] }, $true) |
    ForEach-Object { if ($_.Left -is [System.Management.Automation.Language.VariableExpressionAst]) { $_.Left.VariablePath.UserPath } })
$clash = @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.ForEachStatementAst] }, $true) |
    ForEach-Object { $_.Variable.VariablePath.UserPath } | Where-Object { $set -contains $_ })
if ($clash.Count -eq 0) { Ok 'no loop in build.ps1 overwrites a variable of the script' }
else { Not-Ok 'no loop in build.ps1 overwrites a variable of the script' ($clash -join ', ') }

if ($failures -ne 0) {
    Write-Output "$failures test(s) failed"
    exit 1
}
Write-Output 'all third-party license tests passed'
exit 0
