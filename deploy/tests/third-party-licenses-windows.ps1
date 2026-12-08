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

if ($failures -ne 0) {
    Write-Output "$failures test(s) failed"
    exit 1
}
Write-Output 'all third-party license tests passed'
exit 0
