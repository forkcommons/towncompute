# TownCompute installer configuration (runs once, elevated, from the installer).
#
# Two modes:
#   hub     (default) A main hub: %ProgramData%\TownCompute, generated secrets,
#           the embedded Postgres cluster and its Windows service, the hub
#           firewall rule, and the boot-time supervisor that runs LUCID and the
#           TownCompute service.
#   helper  A helper computer: only LUCID and the boot-time supervisor for it.
#           No Postgres cluster is created or registered, no TownCompute
#           service is started, and the dashboard firewall rule is removed.
#           LUCID's peer-to-peer port is opened on the LAN in both modes.
#
# Idempotent: a repair install keeps the existing secrets and data. Re-running
# with -Mode converts an existing install between the two modes.
#
# If -Join is given, the code is kept in config\join.code and hubctl.ps1 start
# sends it to LUCID once LUCID is listening (the installer starts the hub after
# this script returns).

param(
    [Parameter(Mandatory = $true)][string]$InstallDir,
    # Empty keeps the mode already installed (a fresh install is a hub). The
    # value is validated below rather than with ValidateSet so a silent
    # repair install can pass -Mode "".
    [string]$Mode = '',
    [string]$Join = ''
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# The installer passes "%~dp0.."; keep the stored path clean (no .. segments).
$InstallDir = (Resolve-Path -LiteralPath $InstallDir).Path

$PgPort = 5545
$ServicePort = 8090
$LucidPort = 11435
$ServiceName = 'TownComputePostgres'
$TaskName = 'TownComputeHub'
$FirewallRule = 'TownCompute service'
$LucidFirewallRule = 'TownCompute LUCID'

$CurrentUserSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$Root = Join-Path $env:ProgramData 'TownCompute'
$ConfigDir = Join-Path $Root 'config'
$DataDir = Join-Path $Root 'data'
$PgData = Join-Path $Root 'pgdata'
$LucidDir = Join-Path $Root 'lucid'
$ModelsDir = Join-Path $Root 'models'
$BackupsDir = Join-Path $Root 'backups'
$LogDir = Join-Path $Root 'logs'
$RunDir = Join-Path $Root 'run'
$EnvFile = Join-Path $ConfigDir 'hub.env'
$JoinFile = Join-Path $ConfigDir 'join.code'

function New-RandomBytes([int]$Count) {
    $buffer = New-Object byte[] $Count
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try { $rng.GetBytes($buffer) } finally { $rng.Dispose() }
    return $buffer
}

function New-Hex([int]$Bytes) {
    return -join ((New-RandomBytes $Bytes) | ForEach-Object { $_.ToString('x2') })
}

function Read-EnvFile([string]$Path) {
    $values = @{}
    if (Test-Path $Path) {
        foreach ($line in Get-Content -Path $Path) {
            if ($line -match '^([A-Z0-9_]+)=(.*)$') { $values[$Matches[1]] = $Matches[2] }
        }
    }
    return $values
}

$existing = Read-EnvFile $EnvFile

# --- Mode -------------------------------------------------------------------
# An explicit -Mode wins; otherwise keep the mode already installed; a fresh
# install is a main hub.
$Mode = ([string]$Mode).Trim().ToLower()
if (-not $Mode) {
    if ($existing.ContainsKey('TOWNCOMPUTE_MODE') -and $existing['TOWNCOMPUTE_MODE']) {
        $Mode = $existing['TOWNCOMPUTE_MODE'].Trim().ToLower()
    }
    else { $Mode = 'hub' }
}
if ($Mode -notin @('hub', 'helper')) { throw "unknown mode '$Mode'; use hub or helper" }
$JoinCode = if ($Join) { $Join.Trim() } else { '' }

if ($Mode -eq 'hub') {
    New-Item -ItemType Directory -Force $ConfigDir, $DataDir, $PgData, $LucidDir,
        $ModelsDir, $BackupsDir, $LogDir, $RunDir | Out-Null
}
else {
    # A helper needs no database data, backups or generated files.
    New-Item -ItemType Directory -Force $ConfigDir, $LucidDir, $ModelsDir,
        $LogDir, $RunDir | Out-Null
}

$PgBin = Join-Path $InstallDir 'postgres\bin'
$InitDb = Join-Path $PgBin 'initdb.exe'
$PgCtl = Join-Path $PgBin 'pg_ctl.exe'
$Psql = Join-Path $PgBin 'psql.exe'

if ($Mode -eq 'hub') {
    # --- Secret material: reuse on repair, generate on first install --------
    $encKey = $existing['TOWNCOMPUTE_KEY_ENC_KEY']
    $pgPassword = $existing['PG_SUPERUSER_PASSWORD']
    $dbPassword = $existing['PG_APP_PASSWORD']
    if (-not $encKey) { $encKey = [Convert]::ToBase64String((New-RandomBytes 32)) }
    if (-not $pgPassword) { $pgPassword = New-Hex 24 }
    if (-not $dbPassword) { $dbPassword = New-Hex 24 }

    foreach ($exe in @($InitDb, $PgCtl, $Psql)) {
        if (-not (Test-Path $exe)) { throw "missing Postgres binary $exe" }
    }

    # --- Postgres cluster ---------------------------------------------------
    if (-not (Test-Path (Join-Path $PgData 'PG_VERSION'))) {
        $pwFile = Join-Path $env:TEMP ('tc-pg-' + [guid]::NewGuid().ToString('N') + '.txt')
        try {
            Set-Content -Path $pwFile -Value $pgPassword -NoNewline -Encoding ASCII
            & $InitDb -D $PgData -U postgres --pwfile=$pwFile `
                --auth-local=scram-sha-256 --auth-host=scram-sha-256 -E UTF8 --locale=C | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "initdb failed with exit code $LASTEXITCODE" }
        }
        finally {
            Remove-Item -Path $pwFile -Force -ErrorAction SilentlyContinue
        }
        Add-Content -Path (Join-Path $PgData 'postgresql.conf') -Encoding ASCII -Value @(
            '',
            '# TownCompute hub settings',
            "port = $PgPort",
            "listen_addresses = '127.0.0.1'",
            "password_encryption = 'scram-sha-256'"
        )
    }

    # The NetworkService account runs the Postgres service; it must own the data.
    icacls $PgData /grant '*S-1-5-20:(OI)(CI)F' | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'could not grant the Postgres service access to its data directory' }
    icacls $PgData /grant "*$($CurrentUserSid):(OI)(CI)F" | Out-Null

    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if (-not $service) {
        & $PgCtl register -N $ServiceName -D $PgData -U 'NT AUTHORITY\NetworkService' -S auto | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "pg_ctl register failed with exit code $LASTEXITCODE" }
    }

    $service = Get-Service -Name $ServiceName
    if ($service.Status -ne 'Running') { Start-Service -Name $ServiceName }

    $deadline = (Get-Date).AddSeconds(90)
    while (-not (Get-NetTCPConnection -LocalPort $PgPort -State Listen -ErrorAction SilentlyContinue)) {
        if ((Get-Date) -gt $deadline) { throw "Postgres did not listen on 127.0.0.1:$PgPort" }
        Start-Sleep -Seconds 2
    }

    # --- Database and role --------------------------------------------------
    $env:PGPASSWORD = $pgPassword
    function Invoke-Psql([string]$sql) {
        $result = & $Psql -h 127.0.0.1 -p $PgPort -U postgres -d postgres -tAc $sql
        if ($LASTEXITCODE -ne 0) { throw 'psql failed' }
        return ($result | Out-String).Trim()
    }
    $hasRole = Invoke-Psql "SELECT 1 FROM pg_roles WHERE rolname = 'towncompute'"
    if ($hasRole -ne '1') {
        Invoke-Psql "CREATE ROLE towncompute LOGIN PASSWORD '$dbPassword'" | Out-Null
    }
    else {
        Invoke-Psql "ALTER ROLE towncompute WITH LOGIN PASSWORD '$dbPassword'" | Out-Null
    }
    $hasDb = Invoke-Psql "SELECT 1 FROM pg_database WHERE datname = 'towncompute'"
    if ($hasDb -ne '1') {
        Invoke-Psql "CREATE DATABASE towncompute OWNER towncompute" | Out-Null
    }
    Remove-Item Env:\PGPASSWORD -ErrorAction SilentlyContinue

    # --- Config -------------------------------------------------------------
    $envLines = @(
        'TOWNCOMPUTE_MODE=hub',
        "DATABASE_URL=postgres://towncompute:$dbPassword@127.0.0.1:$PgPort/towncompute",
        "PG_SUPERUSER_PASSWORD=$pgPassword",
        "PG_APP_PASSWORD=$dbPassword",
        "TOWNCOMPUTE_KEY_ENC_KEY=$encKey",
        "BIND_ADDR=0.0.0.0:$ServicePort",
        "TOWNCOMPUTE_COOKIE_SECURE=0",
        "TOWNCOMPUTE_DASHBOARD_DIR=$(Join-Path $InstallDir 'dashboard')",
        "TOWNCOMPUTE_DATA_DIR=$DataDir",
        "TOWNCOMPUTE_PG_BIN_DIR=$PgBin",
        "TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LucidPort/v1",
        "TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=$(Join-Path $LucidDir 'identity.key.control-token')",
        "LUCIDD_PORT=$LucidPort",
        "TOWNCOMPUTE_INSTALL_DIR=$InstallDir",
        "TOWNCOMPUTE_HOME=$Root",
        "PGPORT=$PgPort",
        "PGDATA=$PgData"
    )
}
else {
    # --- Convert to helper: stop and drop the hub-only pieces --------------
    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($service) {
        if ($service.Status -ne 'Stopped') { Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue }
        $pgCtlExe = Join-Path $PgBin 'pg_ctl.exe'
        if (Test-Path $pgCtlExe) { & $pgCtlExe unregister -N $ServiceName 2>&1 | Out-Null }
    }
    & netsh advfirewall firewall delete rule name="$FirewallRule" | Out-Null

    $envLines = @(
        'TOWNCOMPUTE_MODE=helper',
        "TOWNCOMPUTE_INSTALL_DIR=$InstallDir",
        "TOWNCOMPUTE_HOME=$Root",
        "TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LucidPort/v1",
        "TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=$(Join-Path $LucidDir 'identity.key.control-token')",
        "LUCIDD_PORT=$LucidPort"
    )
}
Set-Content -Path $EnvFile -Value $envLines -Encoding ASCII

# Pin the shipped llama.cpp runtime in LUCID's node config. hub-host.ps1 passes
# this file with --node-config, so LUCID reports the binary it will run on
# /api/lucid/runtime (status "ready" plus its SHA-256) instead of
# "not_installed". The CLI flag alone is not reflected by that endpoint.
$LlamaServer = Join-Path $InstallDir 'lucid\runtime\llama-server.exe'
if (-not (Test-Path $LlamaServer)) { throw "missing llama.cpp runtime $LlamaServer" }
$llamaSha = (Get-FileHash $LlamaServer -Algorithm SHA256).Hash.ToLower()
$tomlPath = $LlamaServer.Replace('\', '\\')
$nodeToml = Join-Path $LucidDir 'node.toml'
Set-Content -Path $nodeToml -Encoding ASCII -Value @(
    'schema = 1',
    ('llama_server_binary = "{0}"' -f $tomlPath),
    ('llama_server_sha256 = "{0}"' -f $llamaSha)
)

# Only SYSTEM, Administrators and the installing user may read the secrets.
icacls $ConfigDir /inheritance:r | Out-Null
icacls $ConfigDir /grant:r 'SYSTEM:(OI)(CI)F' 'Administrators:(OI)(CI)F' `
    "*$($CurrentUserSid):(OI)(CI)F" | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'could not restrict access to the config directory' }

# --- Firewall ---------------------------------------------------------------
# The hub rule covers the plain HTTP port and 443 (the default port once the
# setup wizard turns HTTPS on). The LUCID rule opens the peer-to-peer port so
# helpers and the hub can reach each other on the local network. Both are
# Private and Domain profiles only.
if ($Mode -eq 'hub') {
    & netsh advfirewall firewall delete rule name="$FirewallRule" | Out-Null
    & netsh advfirewall firewall add rule name="$FirewallRule" dir=in action=allow `
        protocol=TCP localport="$ServicePort,443" profile=private,domain | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'could not add the hub firewall rule' }
}
& netsh advfirewall firewall delete rule name="$LucidFirewallRule" | Out-Null
& netsh advfirewall firewall add rule name="$LucidFirewallRule" dir=in action=allow `
    protocol=TCP localport=4002 profile=private,domain | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'could not add the LUCID firewall rule' }

# --- Boot-time task ---------------------------------------------------------
$hostScript = Join-Path $InstallDir 'scripts\hub-host.ps1'
$action = New-ScheduledTaskAction -Execute 'powershell.exe' `
    -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$hostScript`""
$trigger = New-ScheduledTaskTrigger -AtStartup
$principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger `
    -Principal $principal -Settings $settings -Force | Out-Null

# --- Pending join -----------------------------------------------------------
# The installer starts the supervisor after this script, so the join itself
# runs once LUCID is listening (see hubctl.ps1 start).
if ($JoinCode) {
    Set-Content -Path $JoinFile -Value $JoinCode -Encoding ASCII
}

if ($Mode -eq 'helper') {
    Write-Output 'TownCompute helper configured. This computer adds its AI power to a hub.'
}
else {
    Write-Output 'TownCompute hub configured.'
}
