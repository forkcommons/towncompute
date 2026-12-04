# Start, stop or inspect the installed TownCompute hub.
#   powershell -File hubctl.ps1 start|stop|status
#
# start  wakes the boot task (or lets the next boot do it) and waits for the
#        dashboard URL to answer.
# stop   stops the supervisor, lucidd, the service and the Postgres service.
#        Hub data stays on disk.

param(
    [Parameter(Position = 0)][ValidateSet('start', 'stop', 'status', 'url')][string]$Action = 'status',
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

# With HTTPS on the service listens on the port the setup wizard saved, not
# the BIND_ADDR port. Ask the database (it must already be running). Returns
# the port and the scheme the dashboard answers on.
function Get-ServiceEndpoint {
    $bindPort = ([Uri]('http://' + $envValues['BIND_ADDR'])).Port
    $endpoint = @{ Port = $bindPort; Scheme = 'http' }
    $psql = Join-Path $InstallDir 'postgres\bin\psql.exe'
    if (-not $envValues['DATABASE_URL'] -or -not (Test-Path $psql)) { return $endpoint }
    # -w: never prompt for a password (a prompt has no one to answer it in the
    # shortcut path); a short connect timeout so a starting database returns.
    $previousConnectTimeout = $env:PGCONNECT_TIMEOUT
    $env:PGCONNECT_TIMEOUT = '5'
    try {
        $row = & $psql -w $envValues['DATABASE_URL'] -t -A -c `
            "SELECT COALESCE(public_port::text, '') || '|' || COALESCE(tls_mode, 'none') FROM org_settings WHERE id" 2>$null
        if ($LASTEXITCODE -eq 0 -and $row) {
            $parts = ([string]($row | Select-Object -First 1)).Trim() -split '\|'
            $saved = 0
            if ([int]::TryParse($parts[0].Trim(), [ref]$saved) -and
                $saved -ge 1 -and $saved -le 65535 -and
                $parts[1].Trim() -in @('cert', 'self_signed')) {
                $endpoint.Port = $saved
                $endpoint.Scheme = 'https'
            }
        }
    }
    catch { }
    finally {
        if ($null -eq $previousConnectTimeout) { Remove-Item Env:PGCONNECT_TIMEOUT -ErrorAction SilentlyContinue }
        else { $env:PGCONNECT_TIMEOUT = $previousConnectTimeout }
    }
    return $endpoint
}

function Get-ServicePort {
    return (Get-ServiceEndpoint).Port
}

# The path the dashboard link should open: the wizard while setup is not
# complete, the dashboard after it. A self-signed certificate is accepted for
# this one loopback call; the browser still shows its own warning.
function Get-DashboardPath([string]$Scheme, [int]$Port) {
    $previous = [System.Net.ServicePointManager]::ServerCertificateValidationCallback
    try {
        [System.Net.ServicePointManager]::ServerCertificateValidationCallback = { $true }
        $status = Invoke-RestMethod -Uri "${Scheme}://localhost:$Port/setup/status" -TimeoutSec 5 -UseBasicParsing
        if ($status -and $status.needs_setup) { return '/setup' }
        return '/'
    }
    catch {
        return '/setup'
    }
    finally {
        [System.Net.ServicePointManager]::ServerCertificateValidationCallback = $previous
    }
}

switch ($Action) {
    'status' {
        $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if (Test-Listening $PgPort) { $ServicePort = Get-ServicePort }
        Write-Output ("dashboard: " + $(if (Test-Listening $ServicePort) { 'listening' } else { 'down' }) + " on port $ServicePort")
        Write-Output ("lucid:     " + $(if (Test-Listening $LucidPort) { 'listening' } else { 'down' }) + " on 127.0.0.1:$LucidPort")
        Write-Output ("postgres:  " + $(if (Test-Listening $PgPort) { 'listening' } else { 'down' }) + " on 127.0.0.1:$PgPort")
        Write-Output ("task:      " + $(if ($task) { $task.State } else { 'missing' }))
        Write-Output ("pg service:" + $(if ($service) { $service.Status } else { 'missing' }))
    }
    'start' {
        Remove-Item -Path $StopFlag -Force -ErrorAction SilentlyContinue
        $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        if (-not $task) { throw "scheduled task $TaskName is missing; reinstall or run configure.ps1" }
        # The service port can only be read once Postgres answers; start the
        # task first, then wait for Postgres, then for the service.
        if (-not (Test-Listening $PgPort)) { Start-ScheduledTask -TaskName $TaskName }
        $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
        while (-not (Test-Listening $PgPort)) {
            if ((Get-Date) -gt $deadline) {
                throw "Postgres did not open 127.0.0.1:$PgPort within $TimeoutSeconds s; see $Root\logs"
            }
            Start-Sleep -Seconds 3
        }
        $ServicePort = Get-ServicePort
        if (-not (Test-Listening $ServicePort)) { Start-ScheduledTask -TaskName $TaskName }
        while (-not (Test-Listening $ServicePort)) {
            if ((Get-Date) -gt $deadline) {
                throw "hub did not open port $ServicePort within $TimeoutSeconds s; see $Root\logs"
            }
            Start-Sleep -Seconds 3
        }
        Write-Output "hub listening on port $ServicePort"
    }
    'url' {
        $endpoint = Get-ServiceEndpoint
        $path = if (Test-Listening $endpoint.Port) {
            Get-DashboardPath $endpoint.Scheme $endpoint.Port
        }
        else { '/setup' }
        Write-Output ("{0}://localhost:{1}{2}" -f $endpoint.Scheme, $endpoint.Port, $path)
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
