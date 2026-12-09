# Stop everything one TownCompute install runs, before the installer replaces
# its files.
#
# Why this file is shipped inside the installer (Flags: dontcopy) and run from
# {tmp}: an update is installed by the NEW installer, but the copy of hubctl.ps1
# already on disk belongs to the OLD version and has no update-prep action. The
# installer therefore has to carry the stop logic itself.
#
# It stops, in this order:
#   1. the TownComputeHub scheduled task and its supervisor,
#   2. LUCID and every child it started (llama-server and ggml-rpc-server can
#      inherit its listening socket, so stopping only lucidd leaves the port
#      taken),
#   3. the dashboard service process,
#   4. anything else still running out of the install folder,
#   5. the Postgres Windows service (the supervisor starts it again after the
#      install, exactly as at boot).
# Every process is found by its path under the install folder or by its parent,
# never by name alone: other programs may share these names.
#
# The caller (the installer, then [Run] hubctl.ps1 start) starts everything
# again and waits for it to answer.

param(
    [Parameter(Mandatory = $true)][string]$InstallDir,
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute'),
    [int]$TimeoutSeconds = 60
)

$ErrorActionPreference = 'Stop'

# Reinstall after "uninstall, keep my data": the data (and hub.env) are still
# there, but the program folder is gone, so nothing of ours can be running.
# Resolve-Path would throw here and stop the reinstall (exit 1).
if (-not (Test-Path -LiteralPath $InstallDir)) {
    $logDir = Join-Path $Root 'logs'
    New-Item -ItemType Directory -Force $logDir | Out-Null
    Add-Content -Path (Join-Path $logDir 'update-prep.log') -ErrorAction SilentlyContinue -Value (
        "[{0}] update-prep: no program folder at {1}; nothing to stop" -f (Get-Date -Format o), $InstallDir)
    exit 0
}

$InstallDir = (Resolve-Path -LiteralPath $InstallDir).Path
$EnvFile = Join-Path $Root 'config\hub.env'
$RunDir = Join-Path $Root 'run'
$LogDir = Join-Path $Root 'logs'
$StopFlag = Join-Path $RunDir 'stop.flag'
$RestartFlag = Join-Path $RunDir 'restart.flag'
$HostScript = Join-Path $InstallDir 'scripts\hub-host.ps1'
$LucidDir = Join-Path $InstallDir 'lucid'
$ServiceDir = Join-Path $InstallDir 'service'
$SearxngDir = Join-Path $InstallDir 'searxng'
$PostgresBin = Join-Path $InstallDir 'postgres\bin'
$TaskName = 'TownComputeHub'
$ServiceName = 'TownComputePostgres'

New-Item -ItemType Directory -Force $RunDir, $LogDir | Out-Null
$UpdateLog = Join-Path $LogDir 'update-prep.log'

function Write-Prep([string]$Message) {
    $line = "[{0}] {1}" -f (Get-Date -Format o), $Message
    Write-Output $line
    Add-Content -Path $UpdateLog -Value $line -ErrorAction SilentlyContinue
}

# A fresh install has no running parts to stop.
if (-not (Test-Path $EnvFile)) {
    Write-Prep 'update-prep: no installed configuration; nothing to stop'
    exit 0
}

$values = @{}
foreach ($line in Get-Content -Path $EnvFile) {
    if ($line -match '^([A-Z0-9_]+)=(.*)$') { $values[$Matches[1]] = $Matches[2] }
}
$LucidPort = if ($values.ContainsKey('LUCIDD_PORT')) { [int]$values['LUCIDD_PORT'] } else { 11435 }
$PgPort = if ($values.ContainsKey('PGPORT')) { [int]$values['PGPORT'] } else { 5545 }
$ServicePort = 0
if ($values.ContainsKey('BIND_ADDR')) {
    try { $ServicePort = ([Uri]('http://' + $values['BIND_ADDR'])).Port } catch { }
}

function Test-Listening([int]$Port) {
    if ($Port -le 0) { return $false }
    return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

# Stop a process and everything it started. A child counts only when it names
# this process as its parent AND started at or after it did: Windows keeps a
# dead parent's PID in ParentProcessId and PIDs are reused, so the timestamp is
# what keeps an unrelated process (whose old parent had the same PID) safe. If
# the parent is already gone we cannot know when it started, so nothing below it
# is ours to stop.
function Stop-ProcessTree([int]$ProcessId) {
    $parent = Get-CimInstance Win32_Process -Filter "ProcessId = $ProcessId" -ErrorAction SilentlyContinue
    if ($parent -and $parent.CreationDate) {
        $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $ProcessId" -ErrorAction SilentlyContinue | Where-Object {
                $_.CreationDate -and $_.CreationDate -ge $parent.CreationDate
            })
        foreach ($child in $children) { Stop-ProcessTree ([int]$child.ProcessId) }
    }
    Stop-Process -Id $ProcessId -Force -ErrorAction SilentlyContinue
}

# Every process whose executable lives under $Prefix, optionally skipping
# postgres (its service is stopped separately, and its children are not ours to
# kill by force).
function Get-ProcessesUnder([string]$Prefix) {
    return @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
            $_.ExecutablePath -and
            $_.ExecutablePath.StartsWith($Prefix, [StringComparison]::OrdinalIgnoreCase) -and
            -not $_.ExecutablePath.StartsWith($PostgresBin, [StringComparison]::OrdinalIgnoreCase)
        })
}

function Stop-ProcessesUnder([string]$Prefix) {
    foreach ($process in Get-ProcessesUnder $Prefix) {
        Write-Prep ("update-prep: stopping {0} process {1} ({2})" -f $process.Name, $process.ProcessId, $process.ExecutablePath)
        Stop-ProcessTree ([int]$process.ProcessId)
    }
}

function Stop-PidFile([string]$Name, [string]$ExpectedPrefix) {
    $pidFile = Join-Path $RunDir "$Name.pid"
    if (-not (Test-Path $pidFile)) { return }
    $processId = 0
    if ([int]::TryParse(([string](Get-Content -Path $pidFile | Select-Object -First 1)).Trim(), [ref]$processId)) {
        $process = Get-Process -Id $processId -ErrorAction SilentlyContinue
        if ($process -and $process.Path -and
            $process.Path.StartsWith($ExpectedPrefix, [StringComparison]::OrdinalIgnoreCase)) {
            Write-Prep ("update-prep: stopping {0} process {1} ({2})" -f $Name, $processId, $process.Path)
            Stop-ProcessTree $processId
        }
    }
    Remove-Item -Path $pidFile -Force -ErrorAction SilentlyContinue
}

function Wait-PortsFree([int[]]$Ports, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        $busy = @($Ports | Where-Object { Test-Listening $_ })
        if ($busy.Count -eq 0) { return $true }
        Start-Sleep -Milliseconds 500
    }
    return $false
}

Write-Prep ("update-prep: install={0} lucid_port={1} dashboard_port={2} postgres_port={3}" -f `
        $InstallDir, $LucidPort, $ServicePort, $PgPort)
# A leftover stop request from an earlier run must not stop the new supervisor.
Remove-Item -Path $RestartFlag -Force -ErrorAction SilentlyContinue
Set-Content -Path $StopFlag -Value 'stop' -Encoding ASCII

# 1. The supervisor (TownComputeHub task). It stops LUCID and the service on
#    its own when the flag appears; give it a moment, then make sure.
$deadline = (Get-Date).AddSeconds(20)
while ((Get-Date) -lt $deadline) {
    $supervisors = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
            $_.CommandLine -and
            $_.CommandLine.IndexOf($HostScript, [StringComparison]::OrdinalIgnoreCase) -ge 0
        })
    if ($supervisors.Count -eq 0) { break }
    Start-Sleep -Seconds 1
}
Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
Start-Sleep -Seconds 1
Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
    $_.CommandLine -and
    $_.CommandLine.IndexOf($HostScript, [StringComparison]::OrdinalIgnoreCase) -ge 0
} | ForEach-Object {
    Write-Prep ("update-prep: stopping supervisor process {0}" -f $_.ProcessId)
    Stop-ProcessTree ([int]$_.ProcessId)
}

# 2. LUCID's tree, including llama-server and ggml-rpc-server children that hold
#    the inherited listening socket.
Stop-PidFile 'lucid' $LucidDir
Stop-ProcessesUnder $LucidDir

# 3. The dashboard service process.
Stop-PidFile 'service' $ServiceDir
Stop-ProcessesUnder $ServiceDir

# 3b. The bundled SearXNG (web search), found by its path under the install.
Stop-PidFile 'searxng' $SearxngDir
Stop-ProcessesUnder $SearxngDir

# 4. Anything else out of the install folder.
Stop-ProcessesUnder $InstallDir

# 5. Postgres. The supervisor starts the service again after the install.
$pgService = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($pgService -and $pgService.Status -ne 'Stopped') {
    Write-Prep ("update-prep: stopping {0} service ({1})" -f $ServiceName, $pgService.Status)
    Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $deadline) {
        $pgService = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if (-not $pgService -or $pgService.Status -eq 'Stopped') { break }
        Start-Sleep -Milliseconds 500
    }
}

# Files can only be replaced once every listener has closed.
if (-not (Wait-PortsFree @($LucidPort, $ServicePort, $PgPort) 30)) {
    Write-Prep 'update-prep: warning: a port is still listening; the install may need a reboot'
}

Remove-Item -Path $StopFlag -Force -ErrorAction SilentlyContinue
Write-Prep 'update-prep: done'
exit 0
