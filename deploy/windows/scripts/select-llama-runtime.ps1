# Pick the llama.cpp runtime the hub should run.
#
# The Windows deps archive holds a Vulkan build in lucid\runtime\ and, for the
# official CUDA 13.5 build, a second copy in lucid\runtime-cuda\. Two checks
# must both pass before CUDA is used:
#
#   1. The NVIDIA driver must support the CUDA version the build was compiled
#      with. nvidia-smi prints "CUDA Version: X.Y" in its header (20 second
#      limit). A newer driver on an older card is not enough: with driver 610.88
#      on a GTX 1660 Ti the CUDA build lists a device but every model load fails
#      with "the provided PTX was compiled with an unsupported toolchain".
#   2. The CUDA llama-server must exit 0 from --list-devices (20 second limit)
#      and list a CUDA device.
#
# When either check fails, or nvidia-smi is missing or unreadable, fall back to
# the Vulkan build and say why in LogLine.
#
# Re-running configure re-checks, so a driver update can turn CUDA on or off.
#
# Prints one object: Path (the llama-server.exe to pin), Runtime ("cuda" or
# "vulkan"), Device ('' unless CUDA was chosen) and LogLine for the install log.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File select-llama-runtime.ps1 -InstallDir C:\Program Files\TownCompute

param(
    [string]$InstallDir = '',
    # Direct paths override the folders under InstallDir; the tests point these
    # at fake servers. hardware-check.ps1 takes -LlamaServer the same way.
    [string]$VulkanServer = '',
    [string]$CudaServer = '',
    # nvidia-smi on PATH by default; the tests point this at a fake.
    [string]$NvidiaSmi = 'nvidia-smi',
    [int]$TimeoutSeconds = 20
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# The CUDA version the shipped runtime-cuda build was compiled with. A driver
# that reports less than this cannot load a model on that build.
$RequiredCudaVersion = [version]'13.5'

if (-not $VulkanServer) {
    $VulkanServer = Join-Path $InstallDir 'lucid\runtime\llama-server.exe'
}
if (-not $CudaServer) {
    $CudaServer = Join-Path $InstallDir 'lucid\runtime-cuda\llama-server.exe'
}

# Run a candidate with --list-devices under a hard time limit. A hung driver
# must not hang the install. Returns ExitCode (null on timeout), TimedOut and
# the combined stdout+stderr text.
function Invoke-ListDevices([string]$Path) {
    $job = Start-Job -ScriptBlock {
        param($Exe)
        $out = & $Exe --list-devices 2>&1 | Out-String
        [pscustomobject]@{ Exit = $LASTEXITCODE; Output = $out }
    } -ArgumentList $Path
    try {
        if (Wait-Job -Job $job -Timeout $TimeoutSeconds) {
            $result = Receive-Job -Job $job -ErrorAction SilentlyContinue | Select-Object -Last 1
        }
        else {
            Stop-Job -Job $job -ErrorAction SilentlyContinue
            return [pscustomobject]@{ ExitCode = $null; TimedOut = $true; Output = '' }
        }
    }
    finally {
        Remove-Job -Job $job -Force -ErrorAction SilentlyContinue
    }
    if (-not $result) {
        return [pscustomobject]@{ ExitCode = $null; TimedOut = $false; Output = '' }
    }
    return [pscustomobject]@{
        ExitCode = [int]$result.Exit
        TimedOut = $false
        Output   = [string]$result.Output
    }
}

# The first CUDA device the CUDA build lists. Current llama.cpp writes
# "  CUDA0: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)"; older
# builds write "Device 0: ..." lines after "ggml_cuda_init: found N CUDA
# devices". A device that reports 0 MiB is not a usable card.
function Get-CudaDevice([string]$Text) {
    $deviceName = ''
    foreach ($line in ($Text -split "`r?`n")) {
        if ($line -match '^\s*CUDA\d*:\s*(.+?)\s*(?:\(\s*(\d+)\s*MiB,.*\))?\s*$') {
            $name = $Matches[1].Trim()
            if ($name -and (-not $Matches[2] -or [int64]$Matches[2] -gt 0)) {
                return $name
            }
        }
        elseif ($deviceName -eq '' -and $line -match '(?i)^\s*Device\s+\d+\s*:\s*(.+?)\s*\(.*\)\s*$') {
            $deviceName = $Matches[1].Trim()
        }
    }
    # An older build prints "Device 0: ..." after saying how many CUDA devices
    # it found. Only trust a Device line when that CUDA count is above zero.
    if ($deviceName -and $Text -match '(?i)ggml_cuda_init:\s*found\s+[1-9]\d*\s+CUDA devices') {
        return $deviceName
    }
    if ($Text -match '(?i)ggml_cuda_init:\s*found\s+([1-9]\d*)\s+CUDA devices') {
        return 'CUDA device'
    }
    return ''
}

# The newest CUDA version the installed NVIDIA driver supports, from the
# nvidia-smi header ("CUDA Version: 13.5", or "CUDA UMD Version: 13.5" on newer drivers). Returns $null when nvidia-smi is
# missing, times out or prints no version.
function Get-DriverCudaVersion([string]$Exe) {
    $resolved = $Exe
    if (-not (Test-Path -LiteralPath $Exe)) {
        $command = Get-Command $Exe -ErrorAction SilentlyContinue
        if (-not $command) {
            return $null
        }
        $resolved = $command.Source
    }
    $job = Start-Job -ScriptBlock {
        param($Path)
        $out = & $Path 2>&1 | Out-String
        [pscustomobject]@{ Exit = $LASTEXITCODE; Output = $out }
    } -ArgumentList $resolved
    try {
        if (Wait-Job -Job $job -Timeout $TimeoutSeconds) {
            $result = Receive-Job -Job $job -ErrorAction SilentlyContinue | Select-Object -Last 1
        }
        else {
            Stop-Job -Job $job -ErrorAction SilentlyContinue
            return $null
        }
    }
    finally {
        Remove-Job -Job $job -Force -ErrorAction SilentlyContinue
    }
    if (-not $result) {
        return $null
    }
    if ([string]$result.Output -match 'CUDA (?:UMD )?Version:\s*([0-9]+(?:\.[0-9]+)?)') {
        return [version]$Matches[1]
    }
    return $null
}

$vulkan = $VulkanServer
$cuda = $CudaServer
$runtime = 'vulkan'
$device = ''
$reason = 'runtime-cuda is not installed'

if (Test-Path -LiteralPath $cuda) {
    $driverCuda = Get-DriverCudaVersion $NvidiaSmi
    if ($null -eq $driverCuda) {
        $reason = 'nvidia-smi not found or no CUDA version; driver cannot be checked'
    }
    elseif ($driverCuda -lt $RequiredCudaVersion) {
        $reason = ('driver supports CUDA {0}, build needs {1}' -f $driverCuda, $RequiredCudaVersion)
    }
    else {
        $probe = Invoke-ListDevices $cuda
        if ($probe.TimedOut) {
            $reason = 'CUDA check timed out'
        }
        elseif ($null -eq $probe.ExitCode -or $probe.ExitCode -ne 0) {
            $reason = ('CUDA llama-server exited {0}' -f $probe.ExitCode)
        }
        else {
            $device = Get-CudaDevice $probe.Output
            if ($device) {
                $runtime = 'cuda'
                $reason = ''
            }
            else {
                $reason = 'no CUDA device listed'
            }
        }
    }
}

$path = if ($runtime -eq 'cuda') { $cuda } else { $vulkan }
$logLine = if ($runtime -eq 'cuda') {
    ('llama.cpp runtime: cuda (device: {0})' -f $device)
}
else {
    ('llama.cpp runtime: vulkan (cuda check: {0})' -f $reason)
}

Write-Output ([pscustomobject]@{
    Path    = $path
    Runtime = $runtime
    Device  = $device
    LogLine = $logLine
})
