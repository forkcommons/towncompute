# TownCompute supervisor. Started by the "TownComputeHub" scheduled task at
# boot (as SYSTEM).
#
# In hub mode it starts Postgres (a Windows service), then lucidd, then the
# Rust service, and restarts either child process with backoff if it exits
# while the hub is meant to be running.
#
# In helper mode it starts and supervises only lucidd. There is no Postgres
# service and no TownCompute service.
#
# Stop it with hubctl.ps1 stop, which writes run\stop.flag.

param(
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute')
)

$ErrorActionPreference = 'Stop'

$EnvFile = Join-Path $Root 'config\hub.env'
$LogDir = Join-Path $Root 'logs'
$RunDir = Join-Path $Root 'run'
$StopFlag = Join-Path $RunDir 'stop.flag'

New-Item -ItemType Directory -Force $LogDir, $RunDir | Out-Null

# A scheduled task has no console: keep the reason it stopped in a log instead
# of losing it.
$SupervisorLog = Join-Path $LogDir 'supervisor.log'
trap {
    $message = "[{0}] {1}{3}{2}" -f (Get-Date -Format o), $_.Exception.Message, ($_ | Out-String), [Environment]::NewLine
    Add-Content -Path $SupervisorLog -Value $message -ErrorAction SilentlyContinue
    exit 1
}

if (-not (Test-Path $EnvFile)) { throw "missing config $EnvFile" }
Get-Content -Path $EnvFile | ForEach-Object {
    if ($_ -match '^([A-Z0-9_]+)=(.*)$') { Set-Item -Path ('env:' + $Matches[1]) -Value $Matches[2] }
}

$Mode = if ($env:TOWNCOMPUTE_MODE) { $env:TOWNCOMPUTE_MODE.Trim().ToLower() } else { 'hub' }
$InstallDir = $env:TOWNCOMPUTE_INSTALL_DIR
$LucidPort = if ($env:LUCIDD_PORT) { [int]$env:LUCIDD_PORT } else { 11435 }
$P2pPort = if ($env:LUCIDD_P2P_PORT) { [int]$env:LUCIDD_P2P_PORT } else { 4002 }
Add-Content -Path $SupervisorLog -Value ("[{0}] starting mode={1} install={2} lucid_port={3} p2p_port={4}" -f (Get-Date -Format o), $Mode, $InstallDir, $LucidPort, $P2pPort) -ErrorAction SilentlyContinue

$env:LUCIDD_HOST = '127.0.0.1'
$env:LUCIDD_PORT = "$LucidPort"

$LucidExe = Join-Path $InstallDir 'lucid\lucidd.exe'
$LlamaServer = Join-Path $InstallDir 'lucid\runtime\llama-server.exe'
# LUCID imports VCRUNTIME140.dll, which the installer ships beside the bundled
# PostgreSQL because a clean Windows machine has no Visual C++ runtime. Both
# modes start LUCID, so both need that directory on PATH.
$env:PATH = @(
    (Join-Path $InstallDir 'lucid\runtime'),
    (Join-Path $InstallDir 'postgres\bin'),
    $env:PATH
) -join ';'

$IdentityPath = Join-Path $Root 'lucid\identity.key'
$ControlToken = Join-Path $Root 'lucid\identity.key.control-token'
$ModelsDir = Join-Path $Root 'models'
$NodeToml = Join-Path $Root 'lucid\node.toml'

if (Test-Path $StopFlag) { exit 0 }

function Test-Listening([int]$Port) {
    return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

function Wait-Port([int]$Port, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while (-not (Test-Listening $Port)) {
        if ((Get-Date) -gt $deadline) { return $false }
        Start-Sleep -Seconds 2
    }
    return $true
}

function Start-Lucid {
    $log = Join-Path $LogDir ('lucid-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '.log')
    # Start-Process joins an array without quoting its items on Windows
    # PowerShell, and the install path has a space in it, so quote every path
    # argument ourselves. The p2p listener is on the LAN so peers in the circle
    # can reach this computer; the control API stays on LUCIDD_HOST (loopback).
    $arguments = @(
        '--mode', 'worker', '--worker', 'llama-cpp',
        '--identity-path', "`"$IdentityPath`"",
        '--control-token-file', "`"$ControlToken`"",
        '--llama-server-binary', "`"$LlamaServer`"",
        '--node-config', "`"$NodeToml`"",
        '--model-dir', "`"$ModelsDir`"",
        '--listen-address', "/ip4/0.0.0.0/tcp/$P2pPort",
        '--no-default-bootstrap'
    ) -join ' '
    $process = Start-Process -FilePath $LucidExe -ArgumentList $arguments -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError ($log + '.err')
    Set-Content -Path (Join-Path $RunDir 'lucid.pid') -Value $process.Id
    return $process
}

function Start-ServiceProcess {
    $log = Join-Path $LogDir ('service-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '.log')
    $process = Start-Process -FilePath $ServiceExe -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput $log -RedirectStandardError ($log + '.err')
    Set-Content -Path (Join-Path $RunDir 'service.pid') -Value $process.Id
    return $process
}

if ($Mode -eq 'helper') {
    # --- Helper: LUCID only -------------------------------------------------
    if (-not (Test-Listening $LucidPort)) { $lucid = Start-Lucid }
    else { $lucid = $null }
    if (-not (Wait-Port $LucidPort 120)) { throw "LUCID did not open 127.0.0.1:$LucidPort; see $LogDir" }

    $lucidDelay = 5
    while (-not (Test-Path $StopFlag)) {
        if (-not (Test-Listening $LucidPort)) {
            if ($lucid -and -not $lucid.HasExited) { }
            else {
                Start-Sleep -Seconds $lucidDelay
                $lucidDelay = [Math]::Min($lucidDelay * 2, 60)
                $lucid = Start-Lucid
            }
        }
        else { $lucidDelay = 5 }
        Start-Sleep -Seconds 10
    }

    if ($lucid -and -not $lucid.HasExited) {
        Stop-Process -Id $lucid.Id -Force -ErrorAction SilentlyContinue
    }
    exit 0
}

# --- Hub: Postgres, LUCID and the service -----------------------------------
$PgPort = [int]$env:PGPORT
$ServicePort = ([Uri]('http://' + $env:BIND_ADDR)).Port

# With HTTPS on the service listens on the port the setup wizard saved, not
# the BIND_ADDR port. Read it from the settings once Postgres is up.
function Get-ServicePort {
    $bindPort = ([Uri]('http://' + $env:BIND_ADDR)).Port
    $psql = Join-Path $InstallDir 'postgres\bin\psql.exe'
    if (-not $env:DATABASE_URL -or -not (Test-Path $psql)) { return $bindPort }
    try {
        $row = & $psql $env:DATABASE_URL -t -A -c `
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
    return $bindPort
}

$ServiceExe = Join-Path $InstallDir 'service\towncompute-service.exe'

# Postgres is a service; at boot it may still be starting.
$postgres = Get-Service -Name 'TownComputePostgres' -ErrorAction SilentlyContinue
if ($postgres -and $postgres.Status -ne 'Running') { Start-Service -Name 'TownComputePostgres' }
if (-not (Wait-Port $PgPort 120)) { throw "Postgres did not open 127.0.0.1:$PgPort" }
$ServicePort = Get-ServicePort

if (-not (Test-Listening $LucidPort)) { $lucid = Start-Lucid }
else { $lucid = $null }
if (-not (Wait-Port $LucidPort 120)) { throw "LUCID did not open 127.0.0.1:$LucidPort; see $LogDir" }

if (-not (Test-Listening $ServicePort)) { $service = Start-ServiceProcess }
else { $service = $null }

# Supervise until stop.flag appears. A child that keeps failing backs off, so a
# bad config does not spin in a tight restart loop.
$lucidDelay = 5
$serviceDelay = 5
while (-not (Test-Path $StopFlag)) {
    if (-not (Test-Listening $LucidPort)) {
        if ($lucid -and -not $lucid.HasExited) { }
        else {
            Start-Sleep -Seconds $lucidDelay
            $lucidDelay = [Math]::Min($lucidDelay * 2, 60)
            $lucid = Start-Lucid
        }
    }
    else { $lucidDelay = 5 }

    if (-not (Test-Listening $ServicePort)) {
        if ($service -and -not $service.HasExited) { }
        else {
            Start-Sleep -Seconds $serviceDelay
            $serviceDelay = [Math]::Min($serviceDelay * 2, 60)
            $service = Start-ServiceProcess
        }
    }
    else { $serviceDelay = 5 }

    Start-Sleep -Seconds 10
}

foreach ($process in @($lucid, $service)) {
    if ($process -and -not $process.HasExited) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    }
}
