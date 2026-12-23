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

function Import-EnvFile {
    # A line taken out of hub.env must not live on in this process.
    Remove-Item Env:TOWNCOMPUTE_ENGINE -ErrorAction SilentlyContinue
    Get-Content -Path $EnvFile | ForEach-Object {
        if ($_ -match '^([A-Z0-9_]+)=(.*)$') { Set-Item -Path ('env:' + $Matches[1]) -Value $Matches[2] }
    }
}
Import-EnvFile

$Mode = if ($env:TOWNCOMPUTE_MODE) { $env:TOWNCOMPUTE_MODE.Trim().ToLower() } else { 'hub' }
$InstallDir = $env:TOWNCOMPUTE_INSTALL_DIR
$LucidPort = if ($env:LUCIDD_PORT) { [int]$env:LUCIDD_PORT } else { 11435 }
$P2pPort = if ($env:LUCIDD_P2P_PORT) { [int]$env:LUCIDD_P2P_PORT } else { 4002 }

# How long the supervisor waits for LUCID to open its control port at startup.
# lucidd checks every model file before it listens; on a cold disk a large model
# can take minutes, so 20 minutes is the cap. deploy/tests/hub-host-supervisor.ps1
# sets the test-only variable to run the same wait in seconds.
$LucidStartWaitSeconds = 1200
$testStartWait = 0
if ($env:TOWNCOMPUTE_TEST_LUCID_START_WAIT_SECONDS -and
    [int]::TryParse($env:TOWNCOMPUTE_TEST_LUCID_START_WAIT_SECONDS, [ref]$testStartWait) -and
    $testStartWait -gt 0) {
    $LucidStartWaitSeconds = $testStartWait
}
# No "alive but not listening" restart before this instant: a freshly started
# lucidd is verifying its models, not hung.
$script:lucidStartGraceUntil = Get-Date
Add-Content -Path $SupervisorLog -Value ("[{0}] starting mode={1} install={2} lucid_port={3} p2p_port={4}" -f (Get-Date -Format o), $Mode, $InstallDir, $LucidPort, $P2pPort) -ErrorAction SilentlyContinue

$env:LUCIDD_HOST = '127.0.0.1'
$env:LUCIDD_PORT = "$LucidPort"

$LucidExe = Join-Path $InstallDir 'lucid\lucidd.exe'
# configure.ps1 records the llama.cpp build it picked (the Vulkan runtime, or
# runtime-cuda when it listed a CUDA device) in node.toml. Follow that here so
# the supervisor, the CLI flag and the PATH all point at the same build.
$NodeToml = Join-Path $Root 'lucid\node.toml'
$LlamaServer = Join-Path $InstallDir 'lucid\runtime\llama-server.exe'
# The reader handles both TOML quote styles: configure.ps1 writes a basic
# string, LUCID's own save writes a literal string.
. (Join-Path $PSScriptRoot 'node-toml.ps1')
$recorded = Get-NodeTomlLlamaBinary -Path $NodeToml
if ($recorded -and (Test-Path -LiteralPath $recorded)) { $LlamaServer = $recorded }
$LlamaDir = Split-Path -Parent $LlamaServer
# LUCID imports VCRUNTIME140.dll, which the installer ships beside the bundled
# PostgreSQL because a clean Windows machine has no Visual C++ runtime. Both
# modes start LUCID, so both need that directory on PATH.
$env:PATH = @(
    $LlamaDir,
    (Join-Path $InstallDir 'lucid\runtime'),
    (Join-Path $InstallDir 'postgres\bin'),
    $env:PATH
) -join ';'

$IdentityPath = Join-Path $Root 'lucid\identity.key'
$ControlToken = Join-Path $Root 'lucid\identity.key.control-token'
$ModelsDir = Join-Path $Root 'models'
$RestartFlag = Join-Path $RunDir 'restart.flag'
$LucidDir = Join-Path $InstallDir 'lucid'

if (Test-Path $StopFlag) { exit 0 }
# A restart requested while the supervisor was down is satisfied by the start
# below, which reads the current hub.env.
Remove-Item -Path $RestartFlag -Force -ErrorAction SilentlyContinue

function Test-Listening([int]$Port) {
    return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

# The executable behind a listening port ('' when nothing is listening or the
# owner cannot be read). A foreign program on the port must be reported, not
# mistaken for our service being up.
function Get-PortOwnerPath([int]$Port) {
    $connection = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if (-not $connection) { return '' }
    $process = Get-Process -Id $connection.OwningProcess -ErrorAction SilentlyContinue
    if ($process -and $process.Path) { return [string]$process.Path }
    return ''
}

function Test-PortHeldByOther([int]$Port) {
    $owner = Get-PortOwnerPath $Port
    if (-not $owner) { return $false }
    return -not $owner.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase)
}

function Wait-Port([int]$Port, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while (-not (Test-Listening $Port)) {
        if ((Get-Date) -gt $deadline) { return $false }
        Start-Sleep -Seconds 2
    }
    return $true
}

# Wait for LUCID to open its control port for the first time. It verifies every
# model file before it listens, which can take minutes on a cold disk, so the
# supervisor keeps waiting while the lucidd process is alive instead of giving
# up at a fixed timeout and stranding the hub. A start that outlives the cap is
# replaced and supervised again. The stop flag is the only way out other than a
# listening port.
function Wait-LucidStart {
    $startedAt = Get-Date
    $lastLog = $null
    $delay = 5
    while (-not (Test-Path $StopFlag)) {
        if (Test-Listening $LucidPort) { return $true }
        $alive = $false
        $alivePid = 0
        if ($script:lucid -and -not $script:lucid.HasExited) {
            $alive = $true
            $alivePid = [int]$script:lucid.Id
        }
        elseif (-not $script:lucid) {
            $process = Get-LucidProcess
            if ($process) {
                $alive = $true
                $alivePid = [int]$process.ProcessId
            }
        }
        if ($alive) {
            $waited = ((Get-Date) - $startedAt).TotalSeconds
            if (-not $lastLog -or ((Get-Date) - $lastLog).TotalSeconds -ge 60) {
                Add-Content -Path $SupervisorLog -Value ("[{0}] waiting for LUCID to verify models ({1:N0}s of {2}s)" -f (Get-Date -Format o), $waited, $LucidStartWaitSeconds) -ErrorAction SilentlyContinue
                $lastLog = Get-Date
            }
            if ($waited -ge $LucidStartWaitSeconds) {
                Add-Content -Path $SupervisorLog -Value ("[{0}] LUCID still not listening after {1}s; restarting it" -f (Get-Date -Format o), $LucidStartWaitSeconds) -ErrorAction SilentlyContinue
                Stop-ProcessTree $alivePid
                Stop-Lucid
                $script:lucid = Start-Lucid
                $startedAt = Get-Date
                $lastLog = $null
                $delay = 5
            }
            Start-Sleep -Seconds 2
        }
        else {
            Add-Content -Path $SupervisorLog -Value ("[{0}] LUCID exited during startup; starting it again" -f (Get-Date -Format o)) -ErrorAction SilentlyContinue
            Start-Sleep -Seconds $delay
            $delay = [Math]::Min($delay * 2, 60)
            $script:lucid = Start-LucidIfNeeded
            if (-not $script:lucid -and -not (Get-LucidProcess)) { $script:lucid = Start-Lucid }
            $startedAt = Get-Date
            $lastLog = $null
        }
    }
    return $false
}

# One `--bootstrap-peer` per hub address the join code saved. Without these
# LUCID waits for local-network discovery and a helper may never find the hub.
function Get-BootstrapArguments {
    if (-not $env:LUCIDD_BOOTSTRAP_PEERS) { return @() }
    $arguments = @()
    foreach ($address in ($env:LUCIDD_BOOTSTRAP_PEERS -split ',')) {
        $address = $address.Trim()
        if ($address) { $arguments += @('--bootstrap-peer', "`"$address`"") }
    }
    return $arguments
}

# Stop lucidd and everything it started. On Windows a child (llama-server,
# ggml-rpc-server) can inherit lucidd's listening socket, so stopping only the
# parent leaves the port taken and the next lucidd never starts.
function Stop-ProcessTree([int]$ProcessId) {
    # A child counts only when it names this process as its parent AND started
    # at or after it did: Windows keeps a dead parent's PID in ParentProcessId
    # and PIDs are reused, so the timestamp keeps an unrelated process safe.
    $parent = Get-CimInstance Win32_Process -Filter "ProcessId = $ProcessId" -ErrorAction SilentlyContinue
    if ($parent -and $parent.CreationDate) {
        $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $ProcessId" -ErrorAction SilentlyContinue |
            Where-Object { $_.CreationDate -and $_.CreationDate -ge $parent.CreationDate })
        foreach ($child in $children) { Stop-ProcessTree ([int]$child.ProcessId) }
    }
    Stop-Process -Id $ProcessId -Force -ErrorAction SilentlyContinue
}

# TownCompute's own engine is the service program, started with "engine". The
# hub's dashboard service is the same program without that word.
function Get-OwnEngineProcess {
    $exe = Join-Path $InstallDir 'service\towncompute-service.exe'
    Get-CimInstance Win32_Process -Filter "Name = 'towncompute-service.exe'" -ErrorAction SilentlyContinue |
        Where-Object {
            $_.ExecutablePath -and $_.ExecutablePath.Equals($exe, [StringComparison]::OrdinalIgnoreCase) -and
            $_.CommandLine -match '\.exe"?\s+engine(\s|$)'
        }
}

# TOWNCOMPUTE_ENGINE=own in hub.env starts TownCompute's own engine. Anything
# else, or no line, starts LUCID. Both read the same options.
function Test-OwnEngine { return $env:TOWNCOMPUTE_ENGINE -eq 'own' }

# Every local user may add folders under ProgramData\TownCompute. The engine
# folder says which computers are trusted, so make it here, close it, and
# refuse one that somebody else prepared.
function Test-EngineFolder {
    $folder = Join-Path $Root 'engine'
    New-Item -ItemType Directory -Path $folder -Force | Out-Null
    & icacls.exe $folder /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' | Out-Null
    $trusted = @('S-1-5-18', 'S-1-5-32-544', [Security.Principal.WindowsIdentity]::GetCurrent().User.Value)
    foreach ($item in @(Get-Item -LiteralPath $folder -Force) + @(Get-ChildItem -LiteralPath $folder -Recurse -Force)) {
        $owner = (Get-Acl -LiteralPath $item.FullName).GetOwner([Security.Principal.SecurityIdentifier]).Value
        if ($owner -notin $trusted -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Add-Content -Path $SupervisorLog -Value ("[{0}] the AI engine was not started: {1} was made by {2}, not by TownCompute. Remove it and start again." -f (Get-Date -Format o), $item.FullName, $owner) -ErrorAction SilentlyContinue
            return $false
        }
    }
    return $true
}

function Stop-Lucid {
    $pidFile = Join-Path $RunDir 'lucid.pid'
    if (Test-Path $pidFile) {
        $lucidPid = 0
        if ([int]::TryParse(([string](Get-Content -Path $pidFile | Select-Object -First 1)).Trim(), [ref]$lucidPid)) {
            Stop-ProcessTree $lucidPid
        }
        Remove-Item -Path $pidFile -Force -ErrorAction SilentlyContinue
    }
    foreach ($process in @(Get-OwnEngineProcess)) { Stop-ProcessTree ([int]$process.ProcessId) }
    # Anything still running out of this install's lucid folder is ours too.
    Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($LucidDir, [StringComparison]::OrdinalIgnoreCase) } |
        ForEach-Object { Stop-Process -Id ([int]$_.ProcessId) -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
}

# Ask hubctl.ps1 to offer this helper's models. hubctl decides whether this
# computer is a helper, whether offering is turned off, and whether it has
# joined; a failure here never stops the supervisor.
function Invoke-AutoOffer {
    $hubctl = Join-Path $InstallDir 'scripts\hubctl.ps1'
    if (-not (Test-Path $hubctl)) { return }
    try {
        # Do not wait: hubctl -Auto waits for this helper's enrollment, and the
        # supervisor must keep supervising while it does. hubctl does nothing
        # unless this is a joined helper with offering turned on.
        Start-Process -FilePath 'powershell.exe' -WindowStyle Hidden `
            -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden',
                '-File', "`"$hubctl`"", 'offer', '-Auto') | Out-Null
    }
    catch {
        Add-Content -Path $SupervisorLog -Value ("[{0}] offering models failed: {1}" -f (Get-Date -Format o), $_.Exception.Message) -ErrorAction SilentlyContinue
    }
}

function Get-LucidProcess {
    if (Test-OwnEngine) { return Get-OwnEngineProcess | Select-Object -First 1 }
    Get-CimInstance Win32_Process -Filter "Name = 'lucidd.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($LucidDir, [StringComparison]::OrdinalIgnoreCase) } |
        Select-Object -First 1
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
    )
    $arguments += Get-BootstrapArguments
    $program = $LucidExe
    if (Test-OwnEngine) {
        $program = Join-Path $InstallDir 'service\towncompute-service.exe'
        $arguments = @('engine') + $arguments
        if (-not (Test-EngineFolder)) { return $null }
    }
    $arguments = $arguments -join ' '
    $process = Start-Process -FilePath $program -ArgumentList $arguments -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError ($log + '.err')
    Set-Content -Path (Join-Path $RunDir 'lucid.pid') -Value $process.Id
    # A new lucidd verifies models before it listens: do not treat that as hung.
    $script:lucidStartGraceUntil = (Get-Date).AddSeconds($LucidStartWaitSeconds)
    return $process
}

# Start LUCID unless this install's own lucidd is already running. A port that
# answers with no lucidd behind it is a leftover child holding the socket:
# clear the whole tree first so the next start can bind.
function Start-LucidIfNeeded {
    if (Get-LucidProcess) { return $null }
    if (Test-Listening $LucidPort) { Stop-Lucid }
    return Start-Lucid
}

# The dashboard asks for a restart (turning on "big models across computers")
# by writing run\restart.flag. Re-read hub.env so a new bootstrap list applies.
function Restart-Lucid {
    Remove-Item -Path $RestartFlag -Force -ErrorAction SilentlyContinue
    Add-Content -Path $SupervisorLog -Value ("[{0}] restarting lucidd by request" -f (Get-Date -Format o)) -ErrorAction SilentlyContinue
    if ($lucid -and -not $lucid.HasExited) { Stop-Process -Id $lucid.Id -Force -ErrorAction SilentlyContinue }
    Stop-Lucid
    Import-EnvFile
    $script:lucid = Start-Lucid
}

# --- Web search (bundled SearXNG) ------------------------------------------
# Everything runs out of <install>\searxng: its own Python, the SearXNG source
# and the wheel folder. Stop it by ExecutablePath under that folder, never by
# image name, exactly like lucidd.
function Get-SearxngProcess {
    Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($SearxngDir, [StringComparison]::OrdinalIgnoreCase) } |
        Select-Object -First 1
}

function Stop-Searxng {
    $pidFile = Join-Path $RunDir 'searxng.pid'
    if (Test-Path $pidFile) {
        $searchPid = 0
        if ([int]::TryParse(([string](Get-Content -Path $pidFile | Select-Object -First 1)).Trim(), [ref]$searchPid)) {
            $process = Get-Process -Id $searchPid -ErrorAction SilentlyContinue
            if ($process -and $process.Path -and
                $process.Path.StartsWith($SearxngDir, [StringComparison]::OrdinalIgnoreCase)) {
                Stop-ProcessTree $searchPid
            }
        }
        Remove-Item -Path $pidFile -Force -ErrorAction SilentlyContinue
    }
    Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($SearxngDir, [StringComparison]::OrdinalIgnoreCase) } |
        ForEach-Object { Stop-Process -Id ([int]$_.ProcessId) -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
}

function Start-Searxng {
    $log = Join-Path $LogDir ('searxng-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '.log')
    # PYTHONPATH points at the wheel folder shipped beside the interpreter; the
    # settings file lives with the hub data so an upgrade keeps the secret.
    $env:PYTHONPATH = $SearxngSite
    $env:SEARXNG_SETTINGS_PATH = $SearxngSettings
    $process = Start-Process -FilePath $SearxngPython -ArgumentList @('-m', 'searx.webapp') `
        -WorkingDirectory $SearxngSrc -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError ($log + '.err')
    Set-Content -Path (Join-Path $RunDir 'searxng.pid') -Value $process.Id
    return $process
}

function Start-SearxngIfNeeded {
    if (Get-SearxngProcess) { return $null }
    if (Test-Listening $SearxngPort) { Stop-Searxng }
    return Start-Searxng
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
    $lucid = Start-LucidIfNeeded
    if (-not (Wait-LucidStart)) {
        Stop-Lucid
        exit 0
    }
    # A helper offers its models again whenever LUCID starts.
    Invoke-AutoOffer

    $lucidDelay = 5
    $lucidStuckSince = $null
    while (-not (Test-Path $StopFlag)) {
        $lucidStarted = $false
        if (Test-Path $RestartFlag) { Restart-Lucid; $lucidStarted = $true; $lucidStuckSince = $null }
        if (-not (Test-Listening $LucidPort)) {
            if ($lucid -and -not $lucid.HasExited) {
                # The process is alive but its control port is not. Give it a
                # grace period, then replace the whole tree instead of leaving a
                # hung engine running until someone notices.
                if (-not $lucidStuckSince) { $lucidStuckSince = Get-Date }
                elseif (((Get-Date) - $lucidStuckSince).TotalSeconds -ge 60 -and
                        (Get-Date) -ge $script:lucidStartGraceUntil) {
                    Add-Content -Path $SupervisorLog -Value ("[{0}] lucidd is alive but not listening; restarting it" -f (Get-Date -Format o)) -ErrorAction SilentlyContinue
                    Stop-ProcessTree $lucid.Id
                    Stop-Lucid
                    $lucid = Start-LucidIfNeeded
                    $lucidStarted = $true
                    $lucidStuckSince = $null
                }
            }
            else {
                Start-Sleep -Seconds $lucidDelay
                $lucidDelay = [Math]::Min($lucidDelay * 2, 60)
                $lucid = Start-Lucid
                $lucidStarted = $true
                $lucidStuckSince = $null
            }
        }
        else { $lucidDelay = 5; $lucidStuckSince = $null }
        if ($lucidStarted) { Invoke-AutoOffer }
        Start-Sleep -Seconds 10
    }

    if ($lucid -and -not $lucid.HasExited) {
        Stop-ProcessTree $lucid.Id
    }
    Stop-Lucid
    exit 0
}

# --- Hub: Postgres, LUCID and the service -----------------------------------
$PgPort = [int]$env:PGPORT
$ServicePort = ([Uri]('http://' + $env:BIND_ADDR)).Port

# The bundled SearXNG (web search) runs on loopback only. These are hub-only;
# helper mode never starts it.
$SearxngPort = if ($env:TOWNCOMPUTE_SEARXNG_PORT) { [int]$env:TOWNCOMPUTE_SEARXNG_PORT } else { 18888 }
$SearxngDir = Join-Path $InstallDir 'searxng'
$SearxngPython = Join-Path $SearxngDir 'python\python.exe'
$SearxngSrc = Join-Path $SearxngDir 'src'
$SearxngSite = Join-Path $SearxngDir 'site'
$SearxngSettings = Join-Path $Root 'searxng\settings.yml'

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
                $parts[1].Trim() -in @('cert', 'self_signed', 'acme')) {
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

$lucid = Start-LucidIfNeeded

# Web search: start the bundled SearXNG after Postgres and before the service.
# A port held by another program (or a missing install) turns search off with a
# log line; the hub itself must keep running either way.
$searxng = $null
$searxngDelay = 5
$searchOff = $false
$searchPortWarned = $false
if (-not (Test-Path $SearxngPython) -or -not (Test-Path $SearxngSettings)) {
    Add-Content -Path $SupervisorLog -Value ("[{0}] web search is off: the bundled SearXNG is not installed ({1})" -f (Get-Date -Format o), $SearxngDir) -ErrorAction SilentlyContinue
    $searchOff = $true
}
elseif (Test-Listening $SearxngPort) {
    if (Test-PortHeldByOther $SearxngPort) {
        Add-Content -Path $SupervisorLog -Value ("[{0}] port {1} is held by {2}, not this install; web search is off" -f (Get-Date -Format o), $SearxngPort, (Get-PortOwnerPath $SearxngPort)) -ErrorAction SilentlyContinue
        $searchOff = $true
    }
}
else {
    $searxng = Start-Searxng
    if (-not (Wait-Port $SearxngPort 30)) {
        if (Test-PortHeldByOther $SearxngPort) {
            Add-Content -Path $SupervisorLog -Value ("[{0}] port {1} is held by {2}, not this install; web search is off" -f (Get-Date -Format o), $SearxngPort, (Get-PortOwnerPath $SearxngPort)) -ErrorAction SilentlyContinue
            $searchOff = $true
            Stop-Searxng
        }
        else {
            Add-Content -Path $SupervisorLog -Value ("[{0}] SearXNG has not opened port {1} yet; the hub continues and will keep trying" -f (Get-Date -Format o), $SearxngPort) -ErrorAction SilentlyContinue
        }
    }
}

# Start the service now, before waiting for LUCID: it only needs Postgres, and
# it answers "AI not answering yet" itself, so sign-in and the dashboard work
# while LUCID verifies its models.
if (-not (Test-Listening $ServicePort)) { $service = Start-ServiceProcess }
else {
    $service = $null
    if (Test-PortHeldByOther $ServicePort) {
        Add-Content -Path $SupervisorLog -Value ("[{0}] port {1} is held by {2}, not this install; the dashboard service was not started" -f (Get-Date -Format o), $ServicePort, (Get-PortOwnerPath $ServicePort)) -ErrorAction SilentlyContinue
    }
}

# Wait for LUCID at startup without a fixed give-up: it may take minutes on a
# cold disk. Only the stop flag ends this early.
if (-not (Wait-LucidStart)) {
    foreach ($process in @($lucid, $service, $searxng)) {
        if ($process -and -not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    }
    Stop-Lucid
    Stop-Searxng
    exit 0
}

# Supervise until stop.flag appears. A child that keeps failing backs off, so a
# bad config does not spin in a tight restart loop.
$lucidDelay = 5
$serviceDelay = 5
$lucidStuckSince = $null
$servicePortWarned = $false
while (-not (Test-Path $StopFlag)) {
    if (Test-Path $RestartFlag) { Restart-Lucid; $lucidStuckSince = $null }
    if (-not (Test-Listening $LucidPort)) {
        if ($lucid -and -not $lucid.HasExited) {
            # Alive but not listening: give it a grace period, then replace the
            # tree instead of leaving a hung engine behind.
            if (-not $lucidStuckSince) { $lucidStuckSince = Get-Date }
            elseif (((Get-Date) - $lucidStuckSince).TotalSeconds -ge 60 -and
                    (Get-Date) -ge $script:lucidStartGraceUntil) {
                Add-Content -Path $SupervisorLog -Value ("[{0}] lucidd is alive but not listening; restarting it" -f (Get-Date -Format o)) -ErrorAction SilentlyContinue
                Stop-ProcessTree $lucid.Id
                Stop-Lucid
                $lucid = Start-LucidIfNeeded
                $lucidStuckSince = $null
            }
        }
        else {
            Start-Sleep -Seconds $lucidDelay
            $lucidDelay = [Math]::Min($lucidDelay * 2, 60)
            $lucid = Start-LucidIfNeeded
            $lucidStuckSince = $null
        }
    }
    else { $lucidDelay = 5; $lucidStuckSince = $null }

    if (-not (Test-Listening $ServicePort)) {
        if ($service -and -not $service.HasExited) { }
        else {
            Start-Sleep -Seconds $serviceDelay
            $serviceDelay = [Math]::Min($serviceDelay * 2, 60)
            $service = Start-ServiceProcess
        }
    }
    else {
        $serviceDelay = 5
        # A foreign program on the port looks like "the service is up" forever.
        # Say so instead of silently never restarting ours.
        if (-not $servicePortWarned -and (Test-PortHeldByOther $ServicePort)) {
            Add-Content -Path $SupervisorLog -Value ("[{0}] port {1} is held by {2}, not this install; the dashboard service is not running" -f (Get-Date -Format o), $ServicePort, (Get-PortOwnerPath $ServicePort)) -ErrorAction SilentlyContinue
            $servicePortWarned = $true
        }
    }

    # SearXNG: restart it with backoff if it exits, like lucidd. A foreign
    # program on its port turns search off for this run instead.
    if (-not $searchOff) {
        if (-not (Test-Listening $SearxngPort)) {
            if (Test-PortHeldByOther $SearxngPort) {
                if (-not $searchPortWarned) {
                    Add-Content -Path $SupervisorLog -Value ("[{0}] port {1} is held by {2}, not this install; web search is off" -f (Get-Date -Format o), $SearxngPort, (Get-PortOwnerPath $SearxngPort)) -ErrorAction SilentlyContinue
                    $searchPortWarned = $true
                }
                $searchOff = $true
            }
            elseif ($searxng -and -not $searxng.HasExited) { }
            else {
                Start-Sleep -Seconds $searxngDelay
                $searxngDelay = [Math]::Min($searxngDelay * 2, 60)
                $searxng = Start-SearxngIfNeeded
            }
        }
        else { $searxngDelay = 5 }
    }

    Start-Sleep -Seconds 10
}

foreach ($process in @($lucid, $service, $searxng)) {
    if ($process -and -not $process.HasExited) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    }
}
# Stop LUCID's whole tree last so no child keeps its listening socket.
Stop-Lucid
Stop-Searxng
