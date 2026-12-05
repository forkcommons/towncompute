# Hardware check for the installer (plan step 5).
#
# Looks at memory, free disk, the OS and the graphics devices llama.cpp can
# see, prints plain advice, and saves the same facts to
# <data dir>\hardware-check.json for the dashboard's "Your computers" page.
#
# It never blocks an install and never changes anything on the computer.

param(
    [Parameter(Mandatory = $true)][string]$DataDir,
    [string]$ModelsLock = '',
    [string]$LlamaServer = ''
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Get-TotalMemory {
    try {
        return [int64](Get-CimInstance -ClassName Win32_ComputerSystem).TotalPhysicalMemory
    }
    catch {
        return [int64]0
    }
}

function Get-FreeDisk([string]$Path) {
    try {
        $root = [System.IO.Path]::GetPathRoot($Path)
        $drive = New-Object System.IO.DriveInfo($root)
        return [int64]$drive.AvailableFreeSpace
    }
    catch {
        return [int64]0
    }
}

function Get-OsName {
    try {
        $os = Get-CimInstance -ClassName Win32_OperatingSystem
        return ("{0} {1}" -f $os.Caption, $os.Version).Trim()
    }
    catch {
        return [System.Environment]::OSVersion.VersionString
    }
}

function Get-Graphics([string]$Exe) {
    if (-not $Exe -or -not (Test-Path -LiteralPath $Exe)) {
        return @{
            text    = 'llama-server was not found, so the graphics card could not be checked.'
            devices = @()
            memory  = [int64]0
            name    = ''
        }
    }
    try {
        # A graphics driver can hang while listing devices; cap the wait.
        $job = Start-Job -ScriptBlock {
            param($Path)
            & $Path --list-devices 2>&1 | Out-String
        } -ArgumentList $Exe
        if (Wait-Job -Job $job -Timeout 20) {
            $text = Receive-Job -Job $job | Out-String
        }
        else {
            Stop-Job -Job $job -ErrorAction SilentlyContinue
            $text = 'The graphics check took too long and was stopped.'
        }
        Remove-Job -Job $job -Force -ErrorAction SilentlyContinue
    }
    catch {
        $text = ("The graphics check could not run: {0}" -f $_.Exception.Message)
    }
    $devices = @()
    $memory = [int64]0
    $name = ''
    foreach ($line in ($text -split "`n")) {
        $line = $line.Trim()
        # llama.cpp b12651 and later list one line per device, for every
        # backend: "  Vulkan0: NVIDIA GeForce RTX 5070 Ti (15995 MiB, 15227 MiB free)".
        # A CPU math library is not a graphics card: skip BLAS/CPU backends and
        # devices that report 0 MiB (e.g. "  BLAS: Accelerate (0 MiB, 0 MiB free)").
        if ($line -match '^([A-Za-z][A-Za-z0-9]*):\s*(.+?)\s*\((\d+)\s*MiB,\s*(\d+)\s*MiB free\)$') {
            $backend = ($Matches[1] -replace '\d+$', '').ToUpperInvariant()
            $description = $Matches[2].Trim()
            $mib = [int64]$Matches[3]
            if ($backend -eq 'BLAS' -or $backend -eq 'CPU' -or $mib -eq 0) { continue }
            $bytes = $mib * 1MB
            $devices += $description
            if ($bytes -gt $memory) {
                $memory = $bytes
                $name = $description
            }
        }
        elseif ($line -match '(?i)^device\s+\d+\s*:\s*(.+)$') {
            $devices += $Matches[1].Trim()
            if (-not $name) { $name = $Matches[1].Trim() }
        }
        elseif ($line -match '(?i)^ggml_[a-z0-9_]+:\s*\d+\s*=\s*(.+)$') {
            $devices += $Matches[1].Trim()
            if (-not $name) { $name = $Matches[1].Trim() }
        }
    }
    return @{ text = $text.Trim(); devices = $devices; memory = $memory; name = $name }
}

function Get-Models([string]$Path) {
    $models = @()
    if (-not $Path -or -not (Test-Path -LiteralPath $Path)) { return $models }
    $name = ''
    $label = ''
    foreach ($line in Get-Content -LiteralPath $Path) {
        if ($line -match '^\s*name\s*=\s*"([^"]*)"') { $name = $Matches[1] }
        elseif ($line -match '^\s*label\s*=\s*"([^"]*)"') { $label = $Matches[1] }
        elseif ($line -match '^\s*size_bytes\s*=\s*(\d+)') {
            $models += [pscustomobject]@{
                name       = $name
                label      = $label
                size_bytes = [int64]$Matches[1]
            }
        }
    }
    return $models
}

$totalMemory = Get-TotalMemory
$freeDisk = Get-FreeDisk $DataDir
$osName = Get-OsName
$graphics = Get-Graphics $LlamaServer
$models = @(Get-Models $ModelsLock)

$advice = New-Object System.Collections.Generic.List[string]
if ($totalMemory -gt 0 -and $totalMemory -le 8GB) {
    $advice.Add('8 GB of memory or less: only small AI models will run well.')
}
if ($graphics.devices.Count -eq 0) {
    $advice.Add('No graphics card found: answers will be slow.')
}
elseif ($graphics.memory -gt 0) {
    $advice.Add(('Graphics card found: {0} ({1:N1} GB).' -f $graphics.name, ($graphics.memory / 1GB)))
}
else {
    $advice.Add(('Graphics card found: {0}.' -f $graphics.name))
}
if ($freeDisk -gt 0 -and $freeDisk -lt 20GB) {
    $advice.Add('Less than 20 GB free disk: there is no room for most models.')
}

# A model fits when it has room to load and the disk has room for the file.
$fits = @()
foreach ($model in $models) {
    if ($totalMemory -gt 0 -and $model.size_bytes -gt 0 -and
        ($model.size_bytes * 1.3) -le $totalMemory -and
        ($freeDisk -eq 0 -or ($model.size_bytes * 1.2) -le $freeDisk)) {
        $fits += $model
    }
}
if ($fits.Count -gt 0) {
    $sizes = ($fits | ForEach-Object { '{0} ({1:N1} GB)' -f $_.label, ($_.size_bytes / 1GB) }) -join ', '
    $advice.Add("This computer fits: $sizes.")
}
elseif ($models.Count -gt 0) {
    $advice.Add('This computer fits none of the starter models; it is best as a helper.')
}

$role = if ($totalMemory -ge 16GB -and $graphics.devices.Count -gt 0) { 'Good main hub' } else { 'Good helper' }

$record = [ordered]@{
    generated_at          = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    os                    = $osName
    data_dir              = $DataDir
    total_memory_bytes    = $totalMemory
    free_disk_bytes       = $freeDisk
    graphics_devices      = @($graphics.devices)
    graphics_memory_bytes = $graphics.memory
    graphics_text         = $graphics.text
    advice                = @($advice)
    role                  = $role
    fits_models           = @($fits)
    models                = @($models)
}

New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
$jsonPath = Join-Path $DataDir 'hardware-check.json'
$json = $record | ConvertTo-Json -Depth 6
# UTF-8 without a byte-order mark, so the service can read it directly.
[System.IO.File]::WriteAllText($jsonPath, $json, (New-Object System.Text.UTF8Encoding($false)))

Write-Output ("Hardware check: memory {0:N1} GB, free disk {1:N1} GB, {2}" -f ($totalMemory / 1GB), ($freeDisk / 1GB), $osName)
foreach ($line in $advice) { Write-Output ("Hardware check: $line") }
Write-Output ("Hardware check: suggested role: $role")
Write-Output ("Hardware check: saved to $jsonPath")

# The installer shows these lines on its last page. Plain text keeps the
# setup script free of a JSON parser.
$textPath = Join-Path $DataDir 'hardware-check.txt'
$textLines = @('This computer:')
$textLines += ("  Memory {0:N1} GB, free disk {1:N1} GB" -f ($totalMemory / 1GB), ($freeDisk / 1GB))
$textLines += ("  Suggested role: $role")
foreach ($line in $advice) { $textLines += "  $line" }
[System.IO.File]::WriteAllLines($textPath, $textLines, (New-Object System.Text.UTF8Encoding($false)))
