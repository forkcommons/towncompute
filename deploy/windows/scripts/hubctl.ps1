# Start, stop or inspect the installed TownCompute hub.
#   powershell -File hubctl.ps1 start|stop|status
#
# start  wakes the boot task (or lets the next boot do it) and waits for the
#        dashboard URL to answer.
# stop   stops the supervisor, lucidd, the service and the Postgres service.
#        Hub data stays on disk.

param(
    [Parameter(Position = 0)][ValidateSet('start', 'stop', 'status')][string]$Action = 'status',
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute'),
    [int]$TimeoutSeconds = 600
)

$ErrorActionPreference = 'Stop'

$TaskName = 'TownComputeHub'
$ServiceName = 'TownComputePostgres'
$EnvFile = Join-Path $Root 'config\hub.env'
$RunDir = Join-Path $Root 'run'
$StopFlag = Join-Path $RunDir 'stop.flag'

function Read-HubEnv {
    $values = @{}
    if (Test-Path $EnvFile) {
        foreach ($line in Get-Content -Path $EnvFile) {
            if ($line -match '^([A-Z0-9_]+)=(.*)$') { $values[$Matches[1]] = $Matches[2] }
        }
    }
    return $values
}

function Test-Listening([int]$Port) {
    return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

function Stop-FromPidFile([string]$Name, [string]$ExpectedPathPrefix) {
    $pidFile = Join-Path $RunDir "$Name.pid"
    if (-not (Test-Path $pidFile)) { return }
    $processId = [int](Get-Content -Path $pidFile | Select-Object -First 1)
    $process = Get-Process -Id $processId -ErrorAction SilentlyContinue
    if ($process -and $process.Path -and $process.Path.StartsWith($ExpectedPathPrefix, [StringComparison]::OrdinalIgnoreCase)) {
        Stop-Process -Id $processId -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -Path $pidFile -Force -ErrorAction SilentlyContinue
}

$envValues = Read-HubEnv
if (-not $envValues.ContainsKey('BIND_ADDR')) { throw "missing $EnvFile; run the installer" }
$ServicePort = ([Uri]('http://' + $envValues['BIND_ADDR'])).Port
$LucidPort = if ($envValues.ContainsKey('LUCIDD_PORT')) { [int]$envValues['LUCIDD_PORT'] } else { 11435 }
$PgPort = [int]$envValues['PGPORT']
$InstallDir = $envValues['TOWNCOMPUTE_INSTALL_DIR']

switch ($Action) {
    'status' {
        $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        Write-Output ("dashboard: " + $(if (Test-Listening $ServicePort) { 'listening' } else { 'down' }) + " on http://127.0.0.1:$ServicePort/")
        Write-Output ("lucid:     " + $(if (Test-Listening $LucidPort) { 'listening' } else { 'down' }) + " on 127.0.0.1:$LucidPort")
        Write-Output ("postgres:  " + $(if (Test-Listening $PgPort) { 'listening' } else { 'down' }) + " on 127.0.0.1:$PgPort")
        Write-Output ("task:      " + $(if ($task) { $task.State } else { 'missing' }))
        Write-Output ("pg service:" + $(if ($service) { $service.Status } else { 'missing' }))
    }
    'start' {
        Remove-Item -Path $StopFlag -Force -ErrorAction SilentlyContinue
        if (Test-Listening $ServicePort) {
            Write-Output "hub already listening on http://127.0.0.1:$ServicePort/"
            return
        }
        $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        if (-not $task) { throw "scheduled task $TaskName is missing; reinstall or run configure.ps1" }
        Start-ScheduledTask -TaskName $TaskName
        $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
        while (-not (Test-Listening $ServicePort)) {
            if ((Get-Date) -gt $deadline) {
                throw "hub did not open http://127.0.0.1:$ServicePort/ within $TimeoutSeconds s; see $Root\logs"
            }
            Start-Sleep -Seconds 3
        }
        Write-Output "hub listening on http://127.0.0.1:$ServicePort/"
    }
    'stop' {
        New-Item -ItemType Directory -Force $RunDir | Out-Null
        Set-Content -Path $StopFlag -Value 'stop' -Encoding ASCII
        Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 2
        Stop-FromPidFile 'lucid' (Join-Path $InstallDir 'lucid')
        Stop-FromPidFile 'service' (Join-Path $InstallDir 'service')
        $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if ($service -and $service.Status -ne 'Stopped') { Stop-Service -Name $ServiceName -Force }
        Remove-Item -Path $StopFlag -Force -ErrorAction SilentlyContinue
        Write-Output 'hub stopped'
    }
}
