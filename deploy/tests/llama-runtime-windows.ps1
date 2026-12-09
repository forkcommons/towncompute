# The Windows installer must use the CUDA llama.cpp runtime only when that
# llama-server really lists a CUDA device, and fall back to Vulkan when it does
# not (missing build, non-zero exit, no device, or a hung driver).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\llama-runtime-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$picker = Join-Path $root 'deploy\windows\scripts\select-llama-runtime.ps1'
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('llama-runtime-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$failures = 0

function Ok([string]$Label) {
    Write-Output "ok - $Label"
}

function Not-Ok([string]$Label, [string]$Why) {
    Write-Output "not ok - $Label`: $Why"
    $script:failures++
}

function New-FakeServer([string]$Name, [string[]]$Lines, [int]$ExitCode = 0) {
    $path = Join-Path $tmp "$Name.cmd"
    $text = "@echo off`r`n" + (($Lines | ForEach-Object { "echo $_" }) -join "`r`n") +
        "`r`nexit /b $ExitCode`r`n"
    [System.IO.File]::WriteAllText($path, $text)
    return $path
}

$vulkan = New-FakeServer 'vulkan' @('  Vulkan0: AMD Radeon 8060S (24113 MiB, 23800 MiB free)')

# nvidia-smi prints the newest CUDA version the driver supports in its header.
$smiOk = New-FakeServer 'nvidia-smi-135' @(
    'NVIDIA-SMI 610.88   Driver Version: 610.88   CUDA Version: 13.5')
$smiOld = New-FakeServer 'nvidia-smi-130' @(
    'NVIDIA-SMI 610.88   Driver Version: 610.88   CUDA Version: 13.0')
# Newer drivers (seen on 621.24, Dec 9) print "CUDA UMD Version" instead.
$smiUmd = New-FakeServer 'nvidia-smi-umd-135' @(
    'NVIDIA-SMI 621.24                 KMD Version: 621.24        CUDA UMD Version: 13.5')

function Test-Choice([string]$Label, [string]$Cuda, [string]$WantRuntime, [string]$WantReason, [string]$WantDevice, [int]$TimeoutSeconds = 20, [string]$NvidiaSmi = $smiOk) {
    $choice = & $picker -VulkanServer $vulkan -CudaServer $Cuda -NvidiaSmi $NvidiaSmi -TimeoutSeconds $TimeoutSeconds
    $problems = @()
    if ($choice.Runtime -ne $WantRuntime) { $problems += "runtime=$($choice.Runtime) want $WantRuntime" }
    if ($WantRuntime -eq 'cuda' -and $choice.Path -ne $Cuda) { $problems += "path=$($choice.Path) want $Cuda" }
    if ($WantRuntime -eq 'vulkan' -and $choice.Path -ne $vulkan) { $problems += "path=$($choice.Path) want $vulkan" }
    if ($WantDevice -and $choice.Device -ne $WantDevice) { $problems += "device=[$($choice.Device)] want [$WantDevice]" }
    if ($WantReason -and $choice.LogLine -notmatch [regex]::Escape($WantReason)) {
        $problems += "log line [$($choice.LogLine)] has no [$WantReason]"
    }
    if ($WantRuntime -eq 'cuda' -and $choice.LogLine -notmatch 'llama\.cpp runtime: cuda \(device: ') {
        $problems += "log line [$($choice.LogLine)] is not the cuda form"
    }
    if ($WantRuntime -eq 'vulkan' -and $choice.LogLine -notmatch 'llama\.cpp runtime: vulkan \(cuda check: ') {
        $problems += "log line [$($choice.LogLine)] is not the vulkan form"
    }
    if ($problems.Count -eq 0) { Ok $Label }
    else { Not-Ok $Label ($problems -join '; ') }
}

try {
    $cudaOk = New-FakeServer 'cuda-ok' @(
        '  CUDA0: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)')
    Test-Choice 'a CUDA device picks runtime-cuda' $cudaOk 'cuda' '' 'NVIDIA GeForce RTX 5070 Ti'

    $cudaOld = New-FakeServer 'cuda-old' @(
        'ggml_cuda_init: found 1 CUDA devices:',
        '  Device 0: NVIDIA GeForce GTX 1660 Ti (UUID: GPU-1234)')
    Test-Choice 'the older Device output also picks runtime-cuda' $cudaOld 'cuda' '' 'NVIDIA GeForce GTX 1660 Ti'

    $cudaZero = New-FakeServer 'cuda-zero' @('  CUDA0: Fake Adapter (0 MiB, 0 MiB free)')
    Test-Choice 'a CUDA device with 0 MiB is not usable' $cudaZero 'vulkan' 'no CUDA device listed' ''

    $cudaFail = New-FakeServer 'cuda-fail' @('CUDA error: driver too old') 1
    Test-Choice 'a non-zero exit falls back to vulkan' $cudaFail 'vulkan' 'exited 1' ''

    $cudaNone = New-FakeServer 'cuda-none' @('  Vulkan0: AMD Radeon 8060S (24113 MiB, 23800 MiB free)')
    Test-Choice 'a build that lists only Vulkan falls back' $cudaNone 'vulkan' 'no CUDA device listed' ''

    $cudaHang = Join-Path $tmp 'cuda-hang.cmd'
    [System.IO.File]::WriteAllText($cudaHang,
        "@echo off`r`necho starting`r`nping -n 20 127.0.0.1 >nul`r`nexit /b 0`r`n")
    Test-Choice 'a hung CUDA check times out and falls back' $cudaHang 'vulkan' 'timed out' '' 1

    # The driver decides before --list-devices: a driver older than the CUDA
    # toolchain the build used must not pick CUDA even when a device is listed.
    $cudaWithDevice = New-FakeServer 'cuda-with-device' @(
        '  CUDA0: NVIDIA GeForce GTX 1660 Ti (6144 MiB, 5000 MiB free)')
    Test-Choice 'a driver with CUDA 13.5 picks runtime-cuda' $cudaWithDevice 'cuda' '' 'NVIDIA GeForce GTX 1660 Ti' 20 $smiOk
    Test-Choice 'a driver with only CUDA 13.0 falls back to vulkan' $cudaWithDevice 'vulkan' 'driver supports CUDA 13.0, build needs 13.5' '' 20 $smiOld
    Test-Choice 'a driver that prints CUDA UMD Version 13.5 picks runtime-cuda' $cudaWithDevice 'cuda' '' 'NVIDIA GeForce GTX 1660 Ti' 20 $smiUmd

    $smiMissing = Join-Path $tmp 'no-such-smi\nvidia-smi.exe'
    Test-Choice 'a missing nvidia-smi falls back to vulkan' $cudaWithDevice 'vulkan' 'nvidia-smi not found' '' 20 $smiMissing

    $missing = Join-Path $tmp 'no-such-cuda\llama-server.exe'
    Test-Choice 'a missing runtime-cuda falls back' $missing 'vulkan' 'not installed' ''
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures -ne 0) {
    Write-Output "$failures test(s) failed"
    exit 1
}
Write-Output 'all llama runtime tests passed'
exit 0
