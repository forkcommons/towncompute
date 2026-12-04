# Start, stop, inspect or join a TownCompute install.
#   powershell -File hubctl.ps1 start|stop|status|url
#   powershell -File hubctl.ps1 join <lucid://join/...>
#
# start  wakes the boot task (or lets the next boot do it) and waits for the
#        part this computer runs: the dashboard on a hub, LUCID on a helper.
#        A join code left by the installer is sent once LUCID is listening.
# stop   stops the supervisor, lucidd, the service and (on a hub) the Postgres
#        service. Hub data stays on disk.
# status prints the mode, whether LUCID is running, whether its engine is
#        ready, and how many peers are in the circle.
# join   joins the hub's circle with a code made on the hub's "Your machines"
#        page. Prints the result in plain words.

param(
    [Parameter(Position = 0)][ValidateSet('start', 'stop', 'status', 'url', 'join')][string]$Action = 'status',
    [Parameter(Position = 1)][string]$Code = '',
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute'),
    [int]$TimeoutSeconds = 600
)

$ErrorActionPreference = 'Stop'

$TaskName = 'TownComputeHub'
$ServiceName = 'TownComputePostgres'
$EnvFile = Join-Path $Root 'config\hub.env'
$RunDir = Join-Path $Root 'run'
$StopFlag = Join-Path $RunDir 'stop.flag'
$JoinFile = Join-Path $Root 'config\join.code'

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
if (-not $envValues.ContainsKey('TOWNCOMPUTE_INSTALL_DIR')) { throw "missing $EnvFile; run the installer" }
$Mode = if ($envValues.ContainsKey('TOWNCOMPUTE_MODE') -and $envValues['TOWNCOMPUTE_MODE']) {
    $envValues['TOWNCOMPUTE_MODE'].Trim().ToLower()
}
else { 'hub' }
$InstallDir = $envValues['TOWNCOMPUTE_INSTALL_DIR']
$LucidPort = if ($envValues.ContainsKey('LUCIDD_PORT')) { [int]$envValues['LUCIDD_PORT'] } else { 11435 }
$PgPort = if ($envValues.ContainsKey('PGPORT')) { [int]$envValues['PGPORT'] } else { 5545 }
$TokenFile = if ($envValues.ContainsKey('TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE')) {
    $envValues['TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE']
}
else { Join-Path $Root 'lucid\identity.key.control-token' }

if ($Mode -eq 'hub') {
    if (-not $envValues.ContainsKey('BIND_ADDR')) { throw "missing BIND_ADDR in $EnvFile; run the installer" }
    $ServicePort = ([Uri]('http://' + $envValues['BIND_ADDR'])).Port
}
else { $ServicePort = 0 }

# --- LUCID control API ------------------------------------------------------
function Get-LucidControl([string]$Path) {
    if (-not (Test-Path $TokenFile)) { return $null }
    $token = ([string](Get-Content -Raw -Path $TokenFile)).Trim()
    if (-not $token) { return $null }
    try {
        return Invoke-RestMethod -Uri "http://127.0.0.1:$LucidPort/api/lucid$Path" `
            -Headers @{ Authorization = "Bearer $token" } -TimeoutSec 15
    }
    catch { return $null }
}

function Get-LucidError([string]$Text) {
    $message = $Text
    try {
        $parsed = $Text | ConvertFrom-Json
        if ($parsed.message) { $message = [string]$parsed.message }
        elseif ($parsed.error) { $message = [string]$parsed.error }
    }
    catch { }
    $message = ([string]$message).Trim()
    if (-not $message) { $message = 'the hub did not accept the code' }
    return $message
}

# Send a code to this computer's LUCID. Prints a plain sentence either way.
function Invoke-Join([string]$Invitation) {
    $Invitation = ([string]$Invitation).Trim()
    if (-not $Invitation) {
        Write-Host 'Could not join: paste the invitation code first.'
        return $false
    }
    if (-not (Test-Path $TokenFile)) {
        Write-Host 'Could not join: LUCID is not running on this computer yet.'
        return $false
    }
    if (-not (Test-Listening $LucidPort)) {
        Write-Host 'Could not join: LUCID is not running on this computer yet.'
        return $false
    }
    $token = ([string](Get-Content -Raw -Path $TokenFile)).Trim()
    $body = @{ invitation = $Invitation } | ConvertTo-Json -Compress
    try {
        $response = Invoke-WebRequest -Uri "http://127.0.0.1:$LucidPort/api/lucid/enroll" `
            -Method Post -ContentType 'application/json' -Body $body `
            -Headers @{ Authorization = "Bearer $token" } -TimeoutSec 60 -UseBasicParsing
        $parsed = $null
        try { $parsed = $response.Content | ConvertFrom-Json } catch { }
        if ($parsed -and $parsed.state -eq 'connected') {
            Write-Host 'Joined.'
        }
        else {
            $detail = if ($parsed -and $parsed.message) { [string]$parsed.message } else { '' }
            Write-Host (('Waiting for the hub to accept.' + $(if ($detail) { " $detail" } else { '' })).Trim())
        }
        return $true
    }
    catch {
        $text = ''
        if ($_.ErrorDetails -and $_.ErrorDetails.Message) { $text = $_.ErrorDetails.Message }
        elseif ($_.Exception.Message) { $text = $_.Exception.Message }
        Write-Host ("Could not join: " + (Get-LucidError $text))
        return $false
    }
}

# The port the setup wizard saved when HTTPS is on (0 when it has not). The
# dashboard then listens there instead of the BIND_ADDR port.
function Get-SavedHttpsPort {
    if ($Mode -ne 'hub') { return 0 }
    if (-not $envValues.ContainsKey('DATABASE_URL')) { return 0 }
    $psql = Join-Path $InstallDir 'postgres\bin\psql.exe'
    if (-not (Test-Path $psql)) { return 0 }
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
                return $saved
            }
        }
    }
    catch { }
    finally {
        if ($null -eq $previousConnectTimeout) { Remove-Item Env:PGCONNECT_TIMEOUT -ErrorAction SilentlyContinue }
        else { $env:PGCONNECT_TIMEOUT = $previousConnectTimeout }
    }
    return 0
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
        Write-Output ("mode:      " + $Mode)

        $lucidUp = Test-Listening $LucidPort
        Write-Output ("lucid:     " + $(if ($lucidUp) { 'running' } else { 'down' }) + " on 127.0.0.1:$LucidPort")

        $runtime = Get-LucidControl '/runtime'
        $engine = 'unknown'
        if ($runtime -and $runtime.runtime -and $runtime.runtime.status) { $engine = [string]$runtime.runtime.status }
        elseif (-not $lucidUp) { $engine = 'unknown (LUCID is down)' }
        Write-Output ("engine:    " + $engine)

        $peers = Get-LucidControl '/peers'
        $peerCount = 'unknown'
        if ($peers -and $null -ne $peers.peer_count) { $peerCount = [string]$peers.peer_count }
        Write-Output ("circle:    " + $peerCount + " peers")

        if ($Mode -eq 'hub') {
            if (Test-Listening $PgPort) {
                $savedPort = Get-SavedHttpsPort
                if ($savedPort) { $ServicePort = $savedPort }
            }
            Write-Output ("dashboard: " + $(if (Test-Listening $ServicePort) { 'listening' } else { 'down' }) + " on http://localhost:$ServicePort")
            Write-Output ("postgres:  " + $(if (Test-Listening $PgPort) { 'listening' } else { 'down' }) + " on 127.0.0.1:$PgPort")
            Write-Output ("task:      " + $(if ($task) { $task.State } else { 'missing' }))
            $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
            Write-Output ("pg service:" + $(if ($service) { $service.Status } else { 'missing' }))
        }
        else {
            Write-Output "dashboard: not used (helper computer)"
            Write-Output ("task:      " + $(if ($task) { $task.State } else { 'missing' }))
        }
    }
    'start' {
        Remove-Item -Path $StopFlag -Force -ErrorAction SilentlyContinue
        $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        if (-not $task) { throw "scheduled task $TaskName is missing; reinstall or run configure.ps1" }
        Start-ScheduledTask -TaskName $TaskName
        $deadline = (Get-Date).AddSeconds($TimeoutSeconds)

        if ($Mode -eq 'hub') {
            while (-not (Test-Listening $PgPort)) {
                if ((Get-Date) -gt $deadline) {
                    throw "Postgres did not open 127.0.0.1:$PgPort within $TimeoutSeconds s; see $Root\logs"
                }
                Start-Sleep -Seconds 3
            }
            $ServicePort = ([Uri]('http://' + $envValues['BIND_ADDR'])).Port
            while (-not (Test-Listening $ServicePort)) {
                if ((Get-Date) -gt $deadline) {
                    throw "hub did not open port $ServicePort within $TimeoutSeconds s; see $Root\logs"
                }
                Start-Sleep -Seconds 3
            }
            Write-Output "hub listening on port $ServicePort"
        }
        else {
            while (-not (Test-Listening $LucidPort)) {
                if ((Get-Date) -gt $deadline) {
                    throw "LUCID did not open 127.0.0.1:$LucidPort within $TimeoutSeconds s; see $Root\logs"
                }
                Start-Sleep -Seconds 3
            }
            Write-Output 'helper running; LUCID is listening'
        }

        if (Test-Path $JoinFile) {
            $pending = ([string](Get-Content -Raw -Path $JoinFile)).Trim()
            if ($pending) {
                $joined = Invoke-Join $pending
                if ($joined) { Remove-Item -Path $JoinFile -Force -ErrorAction SilentlyContinue }
            }
        }
    }
    'join' {
        if (-not $Code) { throw 'usage: hubctl.ps1 join <lucid://join/...>' }
        $ok = Invoke-Join $Code
        if ($ok) { Remove-Item -Path $JoinFile -Force -ErrorAction SilentlyContinue }
        else { exit 1 }
    }
    'url' {
        if ($Mode -ne 'hub') { throw 'this computer is a helper; open the dashboard on the hub' }
        $endpointPort = ([Uri]('http://' + $envValues['BIND_ADDR'])).Port
        $scheme = 'http'
        $psql = Join-Path $InstallDir 'postgres\bin\psql.exe'
        if ($envValues.ContainsKey('DATABASE_URL') -and (Test-Path $psql)) {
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
                        $endpointPort = $saved
                        $scheme = 'https'
                    }
                }
            }
            catch { }
            finally {
                if ($null -eq $previousConnectTimeout) { Remove-Item Env:PGCONNECT_TIMEOUT -ErrorAction SilentlyContinue }
                else { $env:PGCONNECT_TIMEOUT = $previousConnectTimeout }
            }
        }
        $path = if (Test-Listening $endpointPort) { Get-DashboardPath $scheme $endpointPort } else { '/setup' }
        Write-Output ("{0}://localhost:{1}{2}" -f $scheme, $endpointPort, $path)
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
        Write-Output 'TownCompute stopped'
    }
}
