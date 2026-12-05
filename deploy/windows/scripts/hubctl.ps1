# Start, stop, inspect or join a TownCompute install.
#   powershell -File hubctl.ps1 start|stop|status|url
#   powershell -File hubctl.ps1 join <tcjoin1...>
#
# start  wakes the boot task (or lets the next boot do it) and waits for the
#        part this computer runs: the dashboard on a hub, LUCID on a helper.
#        A join code left by the installer is sent once LUCID is listening.
# stop   stops the supervisor, lucidd, the service and (on a hub) the Postgres
#        service. Hub data stays on disk.
# status prints the mode, whether LUCID is running, whether its engine is
#        ready, and how many peers are in the circle.
# join   joins the hub with the one code from the hub's "Your computers" page:
#        saves the hub's addresses, restarts LUCID with them, enrolls, asks the
#        hub to enroll back, then offers this computer's models. Prints the
#        result in plain words.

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

# Stop a process and everything it started. A child (llama-server,
# ggml-rpc-server) can inherit its parent's listening socket, so stopping only
# the parent leaves the port taken.
function Stop-ProcessTree([int]$ProcessId) {
    $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $ProcessId" -ErrorAction SilentlyContinue)
    foreach ($child in $children) { Stop-ProcessTree ([int]$child.ProcessId) }
    Stop-Process -Id $ProcessId -Force -ErrorAction SilentlyContinue
}

function Stop-FromPidFile([string]$Name, [string]$ExpectedPathPrefix) {
    $pidFile = Join-Path $RunDir "$Name.pid"
    if (-not (Test-Path $pidFile)) { return }
    $processId = [int](Get-Content -Path $pidFile | Select-Object -First 1)
    $process = Get-Process -Id $processId -ErrorAction SilentlyContinue
    if ($process -and $process.Path -and $process.Path.StartsWith($ExpectedPathPrefix, [StringComparison]::OrdinalIgnoreCase)) {
        if ($Name -eq 'lucid') { Stop-ProcessTree $processId }
        else { Stop-Process -Id $processId -Force -ErrorAction SilentlyContinue }
    }
    Remove-Item -Path $pidFile -Force -ErrorAction SilentlyContinue
}

# Anything still running out of this install's lucid folder is LUCID's tree.
function Stop-LucidLeftovers {
    Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith((Join-Path $InstallDir 'lucid'), [StringComparison]::OrdinalIgnoreCase) } |
        ForEach-Object { Stop-Process -Id ([int]$_.ProcessId) -Force -ErrorAction SilentlyContinue }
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

# --- One join code ----------------------------------------------------------
# Decode `tcjoin1.<base64url JSON>` into invitation, bootstrap addresses, the
# hub's URL and the single-use back token.
function ConvertFrom-Base64Url([string]$Text) {
    $standard = $Text.Replace('-', '+').Replace('_', '/')
    switch ($standard.Length % 4) {
        2 { $standard += '==' }
        3 { $standard += '=' }
    }
    return [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($standard))
}

function Read-JoinCode([string]$Code) {
    $Code = ([string]$Code).Trim()
    if (-not $Code.StartsWith('tcjoin1.', [StringComparison]::Ordinal)) {
        throw 'That is not a TownCompute join code. It should start with tcjoin1.'
    }
    try {
        $json = ConvertFrom-Base64Url $Code.Substring(8)
        $parsed = $json | ConvertFrom-Json
    }
    catch {
        throw 'That is not a TownCompute join code. Ask the hub for a new one.'
    }
    if (-not $parsed.invitation -or -not $parsed.back_token -or -not $parsed.hub_url) {
        throw 'That join code is incomplete. Ask the hub for a new one.'
    }
    return $parsed
}

# Save one value in hub.env, replacing any line already there.
function Set-HubEnvValue([string]$Key, [string]$Value) {
    $lines = @()
    if (Test-Path $EnvFile) { $lines = @(Get-Content -Path $EnvFile) }
    $found = $false
    $updated = @()
    foreach ($line in $lines) {
        if ($line -match "^$Key=") { $updated += "$Key=$Value"; $found = $true }
        else { $updated += $line }
    }
    if (-not $found) { $updated += "$Key=$Value" }
    Set-Content -Path $EnvFile -Value $updated -Encoding ASCII
    Set-Item -Path ('env:' + $Key) -Value $Value
}

function Get-LucidToken {
    if (-not (Test-Path $TokenFile)) { return '' }
    return ([string](Get-Content -Raw -Path $TokenFile)).Trim()
}

function Invoke-LucidControl([string]$Path, $Body) {
    $token = Get-LucidToken
    if (-not $token) { throw 'LUCID is not running on this computer yet.' }
    $uri = "http://127.0.0.1:$LucidPort/api/lucid$Path"
    try {
        return Invoke-RestMethod -Uri $uri -Method Post -ContentType 'application/json' `
            -Body ($Body | ConvertTo-Json -Compress -Depth 6) `
            -Headers @{ Authorization = "Bearer $token" } -TimeoutSec 60
    }
    catch {
        $text = ''
        if ($_.ErrorDetails -and $_.ErrorDetails.Message) { $text = $_.ErrorDetails.Message }
        elseif ($_.Exception.Message) { $text = $_.Exception.Message }
        throw (Get-LucidError $text)
    }
}

function Test-LucidApi {
    return [bool](Get-LucidControl '/status')
}

# Ask the supervisor to restart LUCID with the bootstrap addresses just saved.
# If the supervisor is not running, start it; it reads hub.env on start.
function Restart-LucidForJoin {
    $flag = Join-Path $RunDir 'restart.flag'
    New-Item -ItemType Directory -Force $RunDir | Out-Null
    Set-Content -Path $flag -Value 'restart' -Encoding ASCII
    $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($task -and $task.State -ne 'Running') { Start-ScheduledTask -TaskName $TaskName }
    $deadline = (Get-Date).AddSeconds(120)
    while ((Test-Path $flag) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 1 }
    while (-not (Test-LucidApi)) {
        if ((Get-Date) -gt $deadline) { return $false }
        Start-Sleep -Seconds 2
    }
    return $true
}

# Wait until LUCID reports the join authorized. A restart drops a pending join
# back to idle; re-send the enrollment once when that happens.
function Wait-Joined([string]$Invitation) {
    $deadline = (Get-Date).AddSeconds(120)
    $wasPending = $false
    $resent = $false
    while ((Get-Date) -lt $deadline) {
        $status = Get-LucidControl '/status'
        if ($status) {
            $enrollmentState = ''
            if ($status.enrollment -and $status.enrollment.state) {
                $enrollmentState = [string]$status.enrollment.state
            }
            if ($enrollmentState -in @('connected', 'authorized', 'enrolled')) { return $true }
            if ($status.state -eq 'connected') { return $true }
            if ($enrollmentState -eq 'pending') { $wasPending = $true }
            if ($wasPending -and $enrollmentState -eq 'idle' -and -not $resent) {
                try { Invoke-LucidControl '/enroll' @{ invitation = $Invitation } | Out-Null } catch { }
                $resent = $true
            }
        }
        Start-Sleep -Seconds 2
    }
    return $false
}

# Offer every model already on this computer to the circle.
function Enable-LocalModels {
    $names = @()
    $models = Get-LucidControl '/models'
    if ($models -and $models.models) {
        foreach ($row in $models.models) {
            if (-not $row.available_locally) { continue }
            $name = if ($row.name) { [string]$row.name } else { [string]$row.id }
            if (-not $name) { continue }
            try {
                Invoke-LucidControl '/provide' @{
                    model_name = $name
                    enable = $true
                    confirm_permission = $true
                } | Out-Null
                if (-not ($names -contains $name)) { $names += $name }
            }
            catch {
                Write-Host ("Could not offer {0}: {1}" -f $name, $_.Exception.Message)
            }
        }
    }
    return $names
}

# Join the hub with one code: save the hub's addresses, restart LUCID, enroll,
# ask the hub to enroll back, then offer this computer's models.
function Invoke-Join([string]$Code) {
    $Code = ([string]$Code).Trim()
    if (-not $Code) {
        Write-Host 'Could not join: paste the join code first.'
        return $false
    }
    try { $join = Read-JoinCode $Code }
    catch {
        Write-Host ("Could not join: " + $_.Exception.Message)
        return $false
    }
    if (-not (Test-Path $TokenFile)) {
        Write-Host 'Could not join: LUCID is not running on this computer yet.'
        return $false
    }

    $bootstrap = @()
    if ($join.bootstrap) { $bootstrap = @($join.bootstrap) }
    Set-HubEnvValue 'LUCIDD_BOOTSTRAP_PEERS' ($bootstrap -join ',')

    if (-not (Restart-LucidForJoin)) {
        Write-Host 'Could not join: LUCID did not come back after the restart. See the logs.'
        return $false
    }

    try {
        Invoke-LucidControl '/enroll' @{ invitation = [string]$join.invitation } | Out-Null
    }
    catch {
        Write-Host ("Could not join: " + $_.Exception.Message)
        return $false
    }
    if (-not (Wait-Joined ([string]$join.invitation))) {
        Write-Host 'Could not join: the hub did not accept this computer. Ask the hub for a new code.'
        return $false
    }

    # Trust both ways: make our own invitation and let the hub enroll with it.
    $helperInvitation = $null
    try {
        $made = Invoke-LucidControl '/invitations' @{}
        if ($made -and $made.invitation) { $helperInvitation = [string]$made.invitation }
    }
    catch { }
    if ($helperInvitation) {
        $hubUrl = ([string]$join.hub_url).TrimEnd('/')
        $body = @{ back_token = [string]$join.back_token; invitation = $helperInvitation } |
            ConvertTo-Json -Compress
        try {
            Invoke-RestMethod -Uri "$hubUrl/helper/enroll-back" -Method Post `
                -ContentType 'application/json' -Body $body -TimeoutSec 60 | Out-Null
        }
        catch {
            Write-Host 'Joined, but the hub could not enroll back. The hub may not be able to use this computer yet.'
        }
    }

    $offered = Enable-LocalModels
    if ($offered.Count -gt 0) {
        Write-Host ("Joined the hub. This computer now offers: " + ($offered -join ', '))
    }
    else {
        Write-Host 'Joined the hub. This computer has no models to offer yet.'
    }
    return $true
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
        if (-not $Code) { throw 'usage: hubctl.ps1 join <tcjoin1...>' }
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
        Stop-LucidLeftovers
        Stop-FromPidFile 'service' (Join-Path $InstallDir 'service')
        $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if ($service -and $service.Status -ne 'Stopped') { Stop-Service -Name $ServiceName -Force }
        Remove-Item -Path $StopFlag -Force -ErrorAction SilentlyContinue
        Write-Output 'TownCompute stopped'
    }
}
