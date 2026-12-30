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
    [string]$Join = '',
    # Print the power and clock changes this script would make and exit before
    # touching anything. Used by the installer tests.
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# Keeps LUCID's node.toml settings on an upgrade; updates only the runtime keys.
. (Join-Path $PSScriptRoot 'node-toml.ps1')
# Keeps the data folder for SYSTEM and Administrators.
. (Join-Path $PSScriptRoot 'protect-data.ps1')

# The installer passes "%~dp0.."; keep the stored path clean (no .. segments).
$InstallDir = (Resolve-Path -LiteralPath $InstallDir).Path

# Default ports. Another program may already hold one; the selection below
# picks a free one in the documented range and records it in hub.env, so every
# script (hub-host, hubctl, join, status, the service) uses the same port.
$DefaultPgPort = 5545
$DefaultServicePort = 8090
$DefaultLucidPort = 11435
$DefaultP2pPort = 4002
$DefaultSearxngPort = 18888
$PgPort = $DefaultPgPort
$ServicePort = $DefaultServicePort
$LucidPort = $DefaultLucidPort
$P2pPort = $DefaultP2pPort
$ServiceName = 'TownComputePostgres'
$TaskName = 'TownComputeHub'
$FirewallRule = 'TownCompute service'
$HubPublicFirewallRule = 'TownCompute service (public network)'
$LucidFirewallRule = 'TownCompute LUCID'
# Many home networks are marked "Public" by Windows. Helpers still have to
# reach the hub's peer port, so this rule allows it from the local subnet only.
$LucidPublicFirewallRule = 'TownCompute LUCID (public network)'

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
$TuningStateFile = Join-Path $ConfigDir 'system-tuning.json'

# --- Power and time ---------------------------------------------------------
# A hub or helper has to stay awake and keep the right time: a sleeping computer
# drops out of the circle, and a drifting clock breaks the tokens the computers
# exchange. Only the plugged-in (AC) settings change; a laptop keeps its battery
# sleep settings. Every change is printed to the install log, and uninstall.ps1
# puts the saved values back.
$PowerSubSleep = '238c9fa8-0aad-41ed-83f4-97be242c8f20'
$PowerStandbyIdle = '29f6c1db-86da-48c5-9fdb-f2b67b1f44da'
$PowerHibernateIdle = '9d7815a6-7ee4-497e-8888-515a05f02364'

function Get-ActivePowerSchemeGuid {
    $out = (& powercfg.exe /getactivescheme) -join "`n"
    if ($out -match '([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})') {
        return $Matches[1]
    }
    return ''
}

function Get-AcTimeOutSeconds([string]$Scheme, [string]$Subgroup, [string]$Setting) {
    if (-not $Scheme) { return $null }
    $path = "HKLM:\SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes\$Scheme\$Subgroup\$Setting"
    try {
        return [int](Get-ItemProperty -Path $path -Name 'ACSettingIndex' -ErrorAction Stop).ACSettingIndex
    }
    catch { return $null }
}

function Set-SystemTuning {
    if ($DryRun) {
        Write-Output 'TownCompute: would run: powercfg /change standby-timeout-ac 0 (never sleep on AC)'
        Write-Output 'TownCompute: would run: powercfg /change hibernate-timeout-ac 0 (never hibernate on AC)'
        Write-Output 'TownCompute: would run: Set-Service -Name w32time -StartupType Automatic'
        Write-Output 'TownCompute: would run: Start-Service -Name w32time'
        Write-Output 'TownCompute: would leave any configured time server as it is'
        return
    }

    # Keep the first saved values: a re-configure must not overwrite the ones the
    # uninstaller has to put back.
    if (-not (Test-Path $TuningStateFile)) {
        $scheme = Get-ActivePowerSchemeGuid
        $timeService = Get-Service -Name w32time -ErrorAction SilentlyContinue
        $state = [ordered]@{
            powerScheme      = $scheme
            standbySeconds   = Get-AcTimeOutSeconds $scheme $PowerSubSleep $PowerStandbyIdle
            hibernateSeconds = Get-AcTimeOutSeconds $scheme $PowerSubSleep $PowerHibernateIdle
            w32timeStartType = if ($timeService) { [string]$timeService.StartType } else { '' }
            w32timeRunning   = if ($timeService) { $timeService.Status -eq 'Running' } else { $false }
        }
        try {
            New-Item -ItemType Directory -Force $ConfigDir | Out-Null
            $state | ConvertTo-Json | Set-Content -Path $TuningStateFile -Encoding ASCII
        }
        catch {
            Write-Output ("TownCompute: could not save the power settings for uninstall ({0})" -f $_.Exception.Message)
        }
    }

    foreach ($pair in @(
            @('standby', 'standby-timeout-ac'),
            @('hibernate', 'hibernate-timeout-ac'))) {
        & powercfg.exe /change $pair[1] 0 | Out-Null
        if ($LASTEXITCODE -eq 0) {
            Write-Output ("TownCompute: {0} timeout on AC set to 0 (never) [powercfg /change {1} 0]" -f $pair[0], $pair[1])
        }
        else {
            Write-Output ("TownCompute: could not set the {0} timeout on AC (powercfg exit {1})" -f $pair[0], $LASTEXITCODE)
        }
    }

    $timeService = Get-Service -Name w32time -ErrorAction SilentlyContinue
    if (-not $timeService) {
        Write-Output 'TownCompute: the Windows Time service (w32time) is not installed; clock sync unchanged'
        return
    }
    if ($timeService.StartType -ne 'Automatic') {
        try {
            Set-Service -Name w32time -StartupType Automatic
            Write-Output 'TownCompute: Windows Time service (w32time) set to start automatically'
        }
        catch {
            Write-Output ("TownCompute: could not set w32time to automatic ({0})" -f $_.Exception.Message)
        }
    }
    else {
        Write-Output 'TownCompute: Windows Time service (w32time) already starts automatically'
    }
    if ($timeService.Status -ne 'Running') {
        try {
            Start-Service -Name w32time
            Write-Output 'TownCompute: Windows Time service (w32time) started'
        }
        catch {
            Write-Output ("TownCompute: could not start w32time ({0})" -f $_.Exception.Message)
        }
    }
    else {
        Write-Output 'TownCompute: Windows Time service (w32time) is already running'
    }
    Write-Output 'TownCompute: the configured time server was left as it is'
}

if ($DryRun) {
    Set-SystemTuning
    exit 0
}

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

# The settings an update copies from hub.env. The file is written as ASCII, so a
# value with another letter stops the run here, before anything changes.
function Assert-KeptValuesAscii([hashtable]$Values) {
    foreach ($key in 'TOWNCOMPUTE_TRUSTED_PROXIES', 'TOWNCOMPUTE_TLS_DIRS', 'TLS_CERT_PATH',
        'TLS_KEY_PATH', 'TOWNCOMPUTE_DEFAULT_MODEL', 'TOWNCOMPUTE_LOCAL_ONLY',
        'TOWNCOMPUTE_SEARCH_PLAN_MODEL', 'TOWNCOMPUTE_RELEASES_URL', 'TOWNCOMPUTE_SEARCH_URL') {
        if ([string]$Values[$key] -match '[^\x00-\x7F]') {
            throw ("the setting $key in hub.env holds a letter outside plain ASCII, which an update " +
                'cannot keep. Write its value with plain letters, then run the installer again.')
        }
    }
}

# Before anything in the data folder is read or written. The boot task shows that
# TownCompute is installed here; only an administrator can make one for SYSTEM.
$bootTask = Get-ScheduledTask -TaskName $TaskName -TaskPath '\' -ErrorAction SilentlyContinue
Protect-DataFolder -Root $Root `
    -Installed:($null -ne $bootTask -and $bootTask.Principal.UserId -in @('SYSTEM', 'S-1-5-18'))

# Get-BindHost and the like.
. (Join-Path $PSScriptRoot 'dashboard-status.ps1')

$existing = Read-EnvFile $EnvFile
Assert-KeptValuesAscii $existing
# The join command saves the hub's addresses here. A re-configure must keep
# them, or the helper loses the hub it already joined.
$ExistingBootstrapPeers = if ($existing.ContainsKey('LUCIDD_BOOTSTRAP_PEERS')) {
    ([string]$existing['LUCIDD_BOOTSTRAP_PEERS']).Trim()
} else { '' }
$BootstrapLine = if ($ExistingBootstrapPeers) { "LUCIDD_BOOTSTRAP_PEERS=$ExistingBootstrapPeers" } else { $null }
# Also saved by the join: the hub's web address, used by the helper's update
# agent. A re-configure keeps it.
$ExistingHubUrl = if ($existing.ContainsKey('TOWNCOMPUTE_HUB_URL')) {
    ([string]$existing['TOWNCOMPUTE_HUB_URL']).Trim()
} else { '' }
$HubUrlLine = if ($ExistingHubUrl) { "TOWNCOMPUTE_HUB_URL=$ExistingHubUrl" } else { $null }
# Set by whoever looks after the computer: 0 turns automatic model offering
# off (hubctl.ps1 offer -Auto). A re-configure keeps it.
$ExistingOfferModels = if ($existing.ContainsKey('TOWNCOMPUTE_OFFER_MODELS')) {
    ([string]$existing['TOWNCOMPUTE_OFFER_MODELS']).Trim()
} else { '' }
$OfferModelsLine = if ($ExistingOfferModels) { "TOWNCOMPUTE_OFFER_MODELS=$ExistingOfferModels" } else { $null }

# --- Ports ------------------------------------------------------------------
# Every port was once fixed. Another program (an Ollama daemon on 11435, for
# example) may already listen there, so check 127.0.0.1 and 0.0.0.0 and pick the
# next free port in the range. A port held by this install's own processes does
# not count on a re-install, and a port already saved in hub.env is kept when
# it is still usable.
function Get-PortListeners([int]$Port) {
    $listeners = @()
    foreach ($address in @('127.0.0.1', '0.0.0.0', '::')) {
        $listeners += @(Get-NetTCPConnection -LocalAddress $address -LocalPort $Port `
                -State Listen -ErrorAction SilentlyContinue)
    }
    return $listeners
}

function Get-PortHolderName([int]$Port) {
    $listeners = @(Get-PortListeners $Port)
    if ($listeners.Count -eq 0) { return 'another program' }
    $processId = $listeners[0].OwningProcess
    $process = Get-Process -Id $processId -ErrorAction SilentlyContinue
    if ($process) { return "$($process.ProcessName) (process $processId)" }
    return "process $processId"
}

function Test-PortAvailable([int]$Port) {
    foreach ($listener in Get-PortListeners $Port) {
        $process = Get-Process -Id $listener.OwningProcess -ErrorAction SilentlyContinue
        if ($process -and $process.Path -and
            $process.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase)) {
            continue
        }
        return $false
    }
    return $true
}

# Keeps the saved port when it is still usable; otherwise the default, then the
# first free port in the range. Stops with a plain message naming the holder
# when the range is exhausted.
function Select-Port([string]$Label, [int]$Saved, [int]$Default, [int]$First, [int]$Last) {
    if ($Saved -ge 1 -and $Saved -le 65535 -and (Test-PortAvailable $Saved)) { return $Saved }
    if (Test-PortAvailable $Default) { return $Default }
    for ($port = $First; $port -le $Last; $port++) {
        if (Test-PortAvailable $port) { return $port }
    }
    $holder = Get-PortHolderName $Default
    throw ("$Label port: no free port from $First to $Last; port $Default is held by " +
        "$holder. Close that program and run the installer again.")
}

function Get-SavedPort([string]$Key) {
    if (-not $existing.ContainsKey($Key)) { return 0 }
    $value = 0
    if ([int]::TryParse(([string]$existing[$Key]).Trim(), [ref]$value)) { return $value }
    return 0
}

$savedServicePort = 0
if ($existing.ContainsKey('BIND_ADDR')) {
    if ([string]$existing['BIND_ADDR'] -match ':(\d{1,5})\s*$') { $savedServicePort = [int]$Matches[1] }
}

$LucidPort = Select-Port 'LUCID API' (Get-SavedPort 'LUCIDD_PORT') $DefaultLucidPort 11436 11455
$ServicePort = Select-Port 'Dashboard' $savedServicePort $DefaultServicePort 8091 8110
$P2pPort = Select-Port 'LUCID peer-to-peer' (Get-SavedPort 'LUCIDD_P2P_PORT') $DefaultP2pPort 4003 4022
if (-not (Test-PortAvailable 443)) {
    Write-Output ("TownCompute: port 443 is already in use by {0}; the setup wizard will need a different HTTPS port." -f (Get-PortHolderName 443))
}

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
New-Item -ItemType Directory -Force $DataDir, $LogDir | Out-Null

# --- Hardware check ---------------------------------------------------------
# Warn, never block: a small computer still installs, it just gets plain
# advice. The same facts are saved for the dashboard.
$hardwareScript = Join-Path $InstallDir 'scripts\hardware-check.ps1'
if (Test-Path $hardwareScript) {
    try {
        & $hardwareScript -DataDir $DataDir `
            -ModelsLock (Join-Path $InstallDir 'scripts\models.lock') `
            -LlamaServer (Join-Path $InstallDir 'lucid\runtime\llama-server.exe')
    }
    catch {
        Write-Output ("Hardware check: could not run ({0}). The install continues." -f $_.Exception.Message)
    }
}
else {
    Write-Output 'Hardware check: hardware-check.ps1 is missing. The install continues.'
}

$PgBin = Join-Path $InstallDir 'postgres\bin'
$InitDb = Join-Path $PgBin 'initdb.exe'
$PgCtl = Join-Path $PgBin 'pg_ctl.exe'
$Psql = Join-Path $PgBin 'psql.exe'

if ($Mode -eq 'hub') {
    $savedPgPort = Get-SavedPort 'PGPORT'
    $PgPort = Select-Port 'Postgres' $savedPgPort $DefaultPgPort 5546 5565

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
    # The NetworkService account runs the Postgres service; it must own the data.
    # initdb drops its administrator rights, so it needs the user's own right here.
    icacls $PgData /grant '*S-1-5-20:(OI)(CI)F' | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'could not grant the Postgres service access to its data directory' }
    icacls $PgData /grant "*$($CurrentUserSid):(OI)(CI)F" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'could not grant this account access to the Postgres data directory' }

    if (Test-Path (Join-Path $PgData 'PG_VERSION')) {
        # A re-install usually keeps the saved port. If another program took it
        # and a new port was picked, move the existing cluster to that port.
        if ($PgPort -ne $savedPgPort) {
            $pgService = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
            if ($pgService -and $pgService.Status -ne 'Stopped') {
                Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
            }
            $conf = Join-Path $PgData 'postgresql.conf'
            $confText = Get-Content -Raw -Path $conf
            $portLine = "port = $PgPort"
            if ($confText -match '(?m)^#?\s*port\s*=') {
                $confText = [regex]::Replace($confText, '(?m)^#?\s*port\s*=.*$', $portLine, 1)
            }
            else {
                $confText = $confText.TrimEnd() + "`n" + $portLine + "`n"
            }
            Set-Content -Path $conf -Value $confText -Encoding ASCII
        }
    }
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
        Invoke-Psql "CREATE ROLE towncompute LOGIN CREATEDB PASSWORD '$dbPassword'" | Out-Null
    }
    else {
        Invoke-Psql "ALTER ROLE towncompute WITH LOGIN CREATEDB PASSWORD '$dbPassword'" | Out-Null
    }
    $hasDb = Invoke-Psql "SELECT 1 FROM pg_database WHERE datname = 'towncompute'"
    if ($hasDb -ne '1') {
        Invoke-Psql "CREATE DATABASE towncompute OWNER towncompute" | Out-Null
    }
    Remove-Item Env:\PGPASSWORD -ErrorAction SilentlyContinue

    # --- Bundled web search (SearXNG) ---------------------------------------
    # The hub runs its own SearXNG on loopback. Its settings live with the hub
    # data, not with the install folder, so an upgrade keeps them. The secret is
    # generated once; later runs keep it. TOWNCOMPUTE_SEARXNG_PORT overrides the
    # saved port for this run.
    $SearxngPort = Get-SavedPort 'TOWNCOMPUTE_SEARXNG_PORT'
    if ($SearxngPort -lt 1) { $SearxngPort = $DefaultSearxngPort }
    if ($env:TOWNCOMPUTE_SEARXNG_PORT) {
        $overridePort = 0
        if (-not [int]::TryParse($env:TOWNCOMPUTE_SEARXNG_PORT, [ref]$overridePort) -or
            $overridePort -lt 1 -or $overridePort -gt 65535) {
            throw "TOWNCOMPUTE_SEARXNG_PORT must be a port number, not '$env:TOWNCOMPUTE_SEARXNG_PORT'"
        }
        $SearxngPort = $overridePort
    }
    $SearxngDataDir = Join-Path $Root 'searxng'
    $SearxngSettings = Join-Path $SearxngDataDir 'settings.yml'
    New-Item -ItemType Directory -Force $SearxngDataDir | Out-Null
    if (-not (Test-Path $SearxngSettings)) {
        $templatePath = Join-Path $InstallDir 'searxng\settings.template.yml'
        if (-not (Test-Path $templatePath)) { throw "missing web search settings template $templatePath" }
        $settingsText = Get-Content -Raw -LiteralPath $templatePath
        if ($settingsText -notmatch '__SEARXNG_PORT__' -or $settingsText -notmatch '__SEARXNG_SECRET__') {
            throw 'the web search settings template is missing its placeholders'
        }
        $settingsText = $settingsText.Replace('__SEARXNG_PORT__', [string]$SearxngPort)
        $settingsText = $settingsText.Replace('__SEARXNG_SECRET__', (New-Hex 32))
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($SearxngSettings, $settingsText, $utf8NoBom)
    }
    else {
        # Keep the secret and engines; follow a changed port.
        $settingsText = [System.IO.File]::ReadAllText($SearxngSettings)
        $settingsText = [regex]::Replace($settingsText, '(?m)^(\s*port:\s*)\d+', ('${1}' + $SearxngPort))
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($SearxngSettings, $settingsText, $utf8NoBom)
    }

    # --- Config -------------------------------------------------------------
    # Off unless the administrator turned it on.
    $cookieSecure = if ($existing.ContainsKey('TOWNCOMPUTE_COOKIE_SECURE') -and
        ([string]$existing['TOWNCOMPUTE_COOKIE_SECURE']).Trim() -eq '1') { 1 } else { 0 }
    # Web search is the administrator's choice: an empty address (off) stays
    # empty and another server stays. The bundled address follows the current
    # port, and a missing line gets it too.
    $searchUrl = "http://127.0.0.1:$SearxngPort"
    if ($existing.ContainsKey('TOWNCOMPUTE_SEARCH_URL')) {
        $saved = ([string]$existing['TOWNCOMPUTE_SEARCH_URL']).Trim()
        $bare = $saved -replace '^(["''])(.*)\1$', '$2'
        # "localhost" and a slash at the end name the bundled server too.
        $named = $bare.TrimEnd('/') -replace '^http://localhost:', 'http://127.0.0.1:'
        $savedPort = '18888'
        if ($existing.ContainsKey('TOWNCOMPUTE_SEARXNG_PORT')) { $savedPort = ([string]$existing['TOWNCOMPUTE_SEARXNG_PORT']).Trim() }
        if ($bare -eq '') { $searchUrl = '' }
        elseif ($named -ne "http://127.0.0.1:$savedPort") { $searchUrl = $saved }
    }
    # Where the hub listens. An administrator may close it to this computer or
    # to one network address. A first install listens on every address.
    $BindHost = '0.0.0.0'
    if ($existing.ContainsKey('BIND_ADDR')) { $BindHost = Get-BindHost $existing['BIND_ADDR'] }
    $envLines = @(
        'TOWNCOMPUTE_MODE=hub',
        "DATABASE_URL=postgres://towncompute:$dbPassword@127.0.0.1:$PgPort/towncompute",
        "PG_SUPERUSER_PASSWORD=$pgPassword",
        "PG_APP_PASSWORD=$dbPassword",
        "TOWNCOMPUTE_KEY_ENC_KEY=$encKey",
        "BIND_ADDR=${BindHost}:$ServicePort",
        "TOWNCOMPUTE_COOKIE_SECURE=$cookieSecure",
        "TOWNCOMPUTE_DASHBOARD_DIR=$(Join-Path $InstallDir 'dashboard')",
        "TOWNCOMPUTE_DATA_DIR=$DataDir",
        "TOWNCOMPUTE_PG_BIN_DIR=$PgBin",
        "TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LucidPort/v1",
        "TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=$(Join-Path $LucidDir 'identity.key.control-token')",
        "TOWNCOMPUTE_MODEL_DIR=$ModelsDir",
        "TOWNCOMPUTE_SEARCH_URL=$searchUrl",
        "TOWNCOMPUTE_SEARXNG_PORT=$SearxngPort",
        "LUCIDD_PORT=$LucidPort",
        "LUCIDD_P2P_PORT=$P2pPort",
        "TOWNCOMPUTE_INSTALL_DIR=$InstallDir",
        "TOWNCOMPUTE_HOME=$Root",
        "PGPORT=$PgPort",
        "PGDATA=$PgData"
    )
    if ($BootstrapLine) { $envLines += $BootstrapLine }
    if ($OfferModelsLine) { $envLines += $OfferModelsLine }
    # Hub settings an administrator adds by hand. This script never decides
    # them; a re-configure (every update runs one) keeps them. Only these names,
    # so old or broken lines do not live on.
    foreach ($key in 'TOWNCOMPUTE_TRUSTED_PROXIES', 'TOWNCOMPUTE_TLS_DIRS', 'TLS_CERT_PATH',
        'TLS_KEY_PATH', 'TOWNCOMPUTE_DEFAULT_MODEL', 'TOWNCOMPUTE_LOCAL_ONLY',
        'TOWNCOMPUTE_SEARCH_PLAN_MODEL', 'TOWNCOMPUTE_RELEASES_URL') {
        if ($existing.ContainsKey($key)) { $envLines += "$key=$(([string]$existing[$key]).Trim())" }
    }
}
else {
    # --- Convert to helper: stop and drop the hub-only pieces --------------
    # Stop the running hub before its configuration changes. Otherwise the
    # supervisor keeps serving the dashboard from the mode it read at start-up
    # until the next reboot.
    $wasHub = $existing.ContainsKey('TOWNCOMPUTE_MODE') -and
        ([string]$existing['TOWNCOMPUTE_MODE']).Trim().ToLower() -eq 'hub'
    $prep = Join-Path $InstallDir 'scripts\update-prep.ps1'
    if ($wasHub -and (Test-Path $prep)) {
        & $prep -InstallDir $InstallDir -Root $Root | Out-Null
    }
    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($service) {
        if ($service.Status -ne 'Stopped') { Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue }
        $pgCtlExe = Join-Path $PgBin 'pg_ctl.exe'
        if (Test-Path $pgCtlExe) { & $pgCtlExe unregister -N $ServiceName 2>&1 | Out-Null }
    }
    & netsh advfirewall firewall delete rule name="$FirewallRule" | Out-Null
    & netsh advfirewall firewall delete rule name="$HubPublicFirewallRule" | Out-Null

    $envLines = @(
        'TOWNCOMPUTE_MODE=helper',
        "TOWNCOMPUTE_INSTALL_DIR=$InstallDir",
        "TOWNCOMPUTE_HOME=$Root",
        "TOWNCOMPUTE_LUCID_URL=http://127.0.0.1:$LucidPort/v1",
        "TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE=$(Join-Path $LucidDir 'identity.key.control-token')",
        "LUCIDD_PORT=$LucidPort",
        "LUCIDD_P2P_PORT=$P2pPort"
    )
    if ($BootstrapLine) { $envLines += $BootstrapLine }
    if ($HubUrlLine) { $envLines += $HubUrlLine }
    if ($OfferModelsLine) { $envLines += $OfferModelsLine }
}
Set-Content -Path $EnvFile -Value $envLines -Encoding ASCII

# Pin the shipped llama.cpp runtime in LUCID's node config. hub-host.ps1 passes
# this file with --node-config, so LUCID reports the binary it will run on
# /api/lucid/runtime (status "ready" plus its SHA-256) instead of
# "not_installed". The CLI flag alone is not reflected by that endpoint.
$runtimePicker = Join-Path $PSScriptRoot 'select-llama-runtime.ps1'
$runtimeChoice = & $runtimePicker -InstallDir $InstallDir
$LlamaServer = $runtimeChoice.Path
if (-not (Test-Path $LlamaServer)) { throw "missing llama.cpp runtime $LlamaServer" }
Write-Output $runtimeChoice.LogLine
$llamaSha = (Get-FileHash $LlamaServer -Algorithm SHA256).Hash.ToLower()
$nodeToml = Join-Path $LucidDir 'node.toml'
# Keep what LUCID and the admin saved there (model folders, approved models,
# peer labels, cluster settings, [[model_profiles]]); only the runtime keys
# change, and a fresh install gets the same three lines as before.
Set-NodeToml -Path $nodeToml -Binary $LlamaServer -Sha256 $llamaSha

# Only SYSTEM, Administrators and the installing user may read the secrets.
icacls $ConfigDir /inheritance:r | Out-Null
icacls $ConfigDir /grant:r 'SYSTEM:(OI)(CI)F' 'Administrators:(OI)(CI)F' `
    "*$($CurrentUserSid):(OI)(CI)F" | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'could not restrict access to the config directory' }

# --- Firewall ---------------------------------------------------------------
# Normalize a port list or profile list for comparison: order and spacing are
# ignored, values are lowercased.
function ConvertTo-NormalizedSet($Value) {
    $items = @()
    foreach ($piece in @($Value)) {
        foreach ($part in ([string]$piece -split ',')) {
            $item = $part.Trim().ToLower()
            if ($item) { $items += $item }
        }
    }
    return (($items | Sort-Object) -join ',')
}

# True when exactly one firewall rule with this name already has the direction,
# action, protocol, ports, profiles, remote address and program we would add.
# Deleting and re-adding an unchanged rule drops live connections and, on some
# Windows 11 PCs, leaves stale copies that keep blocking traffic.
function Test-FirewallRuleCurrent {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][string]$Ports,
        [Parameter(Mandatory = $true)][string]$Profiles,
        [string]$RemoteAddress = '',
        [string]$Program = ''
    )
    $rules = @(Get-NetFirewallRule -DisplayName $Name -ErrorAction SilentlyContinue)
    if ($rules.Count -ne 1) { return $false }
    $rule = $rules[0]
    if ($null -eq $rule) { return $false }
    if ([string]$rule.Direction -ne 'Inbound') { return $false }
    if ([string]$rule.Action -ne 'Allow') { return $false }
    if ((ConvertTo-NormalizedSet $rule.Profile) -ne (ConvertTo-NormalizedSet $Profiles)) { return $false }
    $portFilter = Get-NetFirewallPortFilter -AssociatedNetFirewallRule $rule -ErrorAction SilentlyContinue
    if (-not $portFilter) { return $false }
    if ([string]$portFilter.Protocol -ne 'TCP') { return $false }
    if ((ConvertTo-NormalizedSet $portFilter.LocalPort) -ne (ConvertTo-NormalizedSet $Ports)) { return $false }
    if ($RemoteAddress) {
        $addressFilter = Get-NetFirewallAddressFilter -AssociatedNetFirewallRule $rule -ErrorAction SilentlyContinue
        if (-not $addressFilter) { return $false }
        if ((ConvertTo-NormalizedSet $addressFilter.RemoteAddress) -ne (ConvertTo-NormalizedSet $RemoteAddress)) { return $false }
    }
    if ($Program) {
        $appFilter = Get-NetFirewallApplicationFilter -AssociatedNetFirewallRule $rule -ErrorAction SilentlyContinue
        if (-not $appFilter) { return $false }
        if (-not ([string]$appFilter.Program).Equals($Program, [StringComparison]::OrdinalIgnoreCase)) { return $false }
    }
    return $true
}

# The hub rule covers the plain HTTP port and 443 (the default port once the
# setup wizard turns HTTPS on). If the wizard had to choose a different HTTPS
# port (443 busy), read it from the settings and open that too. The LUCID rule
# opens the peer-to-peer port so helpers and the hub can reach each other on the
# local network.
function Get-SavedPublicPort {
    if (-not (Test-Path $Psql)) { return 0 }
    $previousPassword = $env:PGPASSWORD
    $env:PGPASSWORD = $pgPassword
    try {
        $row = & $Psql -h 127.0.0.1 -p $PgPort -U postgres -d towncompute -tAc `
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
        if ($null -eq $previousPassword) { Remove-Item Env:PGPASSWORD -ErrorAction SilentlyContinue }
        else { $env:PGPASSWORD = $previousPassword }
    }
    return 0
}

if ($Mode -eq 'hub' -and (Test-LoopbackHost $BindHost)) {
    # Only this computer reaches the dashboard: no port is opened for it, and
    # rules an earlier version added go.
    & netsh advfirewall firewall delete rule name="$FirewallRule" | Out-Null
    & netsh advfirewall firewall delete rule name="$HubPublicFirewallRule" | Out-Null
}
elseif ($Mode -eq 'hub') {
    $firewallPorts = "$ServicePort,443"
    $savedHttpsPort = Get-SavedPublicPort
    if ($savedHttpsPort -ge 1 -and $savedHttpsPort -notin @($ServicePort, 443)) {
        $firewallPorts += ",$savedHttpsPort"
    }
    if (-not (Test-FirewallRuleCurrent -Name $FirewallRule -Ports $firewallPorts -Profiles 'private,domain')) {
        & netsh advfirewall firewall delete rule name="$FirewallRule" | Out-Null
        & netsh advfirewall firewall add rule name="$FirewallRule" dir=in action=allow `
            protocol=TCP localport="$firewallPorts" profile=private,domain | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'could not add the hub firewall rule' }
    }
    # Windows marks many home networks "Public". Members must still reach the
    # dashboard, so mirror the LUCID public rule: local subnet only, and only
    # for this install's own service binary.
    if (-not (Test-FirewallRuleCurrent -Name $HubPublicFirewallRule -Ports $firewallPorts -Profiles 'public' `
                -RemoteAddress 'LocalSubnet' -Program (Join-Path $InstallDir 'service\towncompute-service.exe'))) {
        & netsh advfirewall firewall delete rule name="$HubPublicFirewallRule" | Out-Null
        & netsh advfirewall firewall add rule name="$HubPublicFirewallRule" dir=in action=allow `
            protocol=TCP localport="$firewallPorts" profile=public remoteip=LocalSubnet `
            program="$(Join-Path $InstallDir 'service\towncompute-service.exe')" | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'could not add the public-network hub firewall rule' }
    }
}
if (-not (Test-FirewallRuleCurrent -Name $LucidFirewallRule -Ports "$P2pPort" -Profiles 'private,domain')) {
    & netsh advfirewall firewall delete rule name="$LucidFirewallRule" | Out-Null
    & netsh advfirewall firewall add rule name="$LucidFirewallRule" dir=in action=allow `
        protocol=TCP localport=$P2pPort profile=private,domain | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'could not add the LUCID firewall rule' }
}

# Windows marks many home networks "Public". The peer port must still accept
# the hub (or its helpers) from the local subnet only, and only for our own
# LUCID, so the rule cannot be used to reach anything else.
if (-not (Test-FirewallRuleCurrent -Name $LucidPublicFirewallRule -Ports "$P2pPort" -Profiles 'public' `
            -RemoteAddress 'LocalSubnet' -Program (Join-Path $InstallDir 'lucid\lucidd.exe'))) {
    & netsh advfirewall firewall delete rule name="$LucidPublicFirewallRule" | Out-Null
    & netsh advfirewall firewall add rule name="$LucidPublicFirewallRule" dir=in action=allow `
        protocol=TCP localport=$P2pPort profile=public remoteip=LocalSubnet `
        program="$(Join-Path $InstallDir 'lucid\lucidd.exe')" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'could not add the public-network LUCID firewall rule' }
}

# A hub whose own network is Public still works with these rules, but say so:
# Windows will not let this computer be found by name, and some routers block
# computer-to-computer traffic.
if ($Mode -eq 'hub') {
    $publicProfiles = @(Get-NetConnectionProfile -ErrorAction SilentlyContinue |
        Where-Object { $_.NetworkCategory -eq 'Public' })
    if ($publicProfiles.Count -gt 0) {
        $names = ($publicProfiles | ForEach-Object { $_.Name }) -join ', '
        Write-Output ("TownCompute: Windows treats this hub's network as Public ({0}). " -f $names)
        Write-Output '  The peer port is open to this local network only. If helpers cannot join,'
        Write-Output '  mark the network Private in Windows Settings.'
    }
}

# --- Power and time ---------------------------------------------------------
Set-SystemTuning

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

# --- Helper update agent ----------------------------------------------------
# A helper follows the hub's version: every 15 minutes (and at start) a SYSTEM
# task runs `towncompute-service helper-agent`, which asks the hub for its
# version and updates when the hub is newer. A hub has no such task. The
# update itself is started by another one-time task (TownComputeHelperUpdate),
# so re-registering this task here never stops a running installer.
$AgentTaskName = 'TownComputeHelperAgent'
if ($Mode -eq 'helper') {
    $agentExe = Join-Path $InstallDir 'service\towncompute-service.exe'
    $agentAction = New-ScheduledTaskAction -Execute $agentExe -Argument 'helper-agent'
    $agentTriggers = @(
        (New-ScheduledTaskTrigger -AtStartup),
        (New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(2) `
            -RepetitionInterval (New-TimeSpan -Minutes 15) -RepetitionDuration (New-TimeSpan -Days 3650))
    )
    $agentPrincipal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
    $agentSettings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
        -StartWhenAvailable -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Hours 1)
    Register-ScheduledTask -TaskName $AgentTaskName -Action $agentAction -Trigger $agentTriggers `
        -Principal $agentPrincipal -Settings $agentSettings -Force | Out-Null
}
else {
    Unregister-ScheduledTask -TaskName $AgentTaskName -Confirm:$false -ErrorAction SilentlyContinue
}

# --- Pending join -----------------------------------------------------------
# The installer starts the supervisor after this script, so the join itself
# runs once LUCID is listening (see hubctl.ps1 start).
if ($JoinCode) {
    Set-Content -Path $JoinFile -Value $JoinCode -Encoding ASCII
}

if ($Mode -eq 'helper') {
    # A conversion stopped the supervisor above; start it again so it reads the
    # helper configuration now, not at the next boot.
    $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($task) { Start-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue }
    Write-Output 'TownCompute helper configured. This computer adds its AI power to a hub.'
}
else {
    Write-Output 'TownCompute hub configured.'
}
Write-Output "lucid_port=$LucidPort"
Write-Output "lucid_p2p_port=$P2pPort"
if ($Mode -eq 'hub') {
    Write-Output "dashboard_port=$ServicePort"
    $shownHost = Get-LocalName $BindHost
    if ($BindHost -in @('0.0.0.0', '[::]')) { $shownHost = $env:COMPUTERNAME }
    Write-Output ("dashboard_address=http://{0}:{1}/" -f $shownHost, $ServicePort)
    Write-Output "postgres_port=$PgPort"
}
