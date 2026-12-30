# Start, stop, inspect or join a TownCompute install.
#   powershell -File hubctl.ps1 start|stop|status|url
#   powershell -File hubctl.ps1 update-prep
#   powershell -File hubctl.ps1 join <tcjoin1...>
#   powershell -File hubctl.ps1 models
#   powershell -File hubctl.ps1 get-model [name]
#   powershell -File hubctl.ps1 offer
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
# models lists the models on this computer and whether each is offered.
# get-model downloads one model from the shipped models.lock (the default one
#        when no name is given), checks its size and SHA-256, saves it in
#        LUCID's model folder, imports it and offers it.
# offer  offers every model on this helper to the circle. -Auto (used by the
#        supervisor when LUCID starts) does nothing unless this is a joined
#        helper and offering is not turned off with TOWNCOMPUTE_OFFER_MODELS=0.

param(
    [Parameter(Position = 0)][ValidateSet('start', 'stop', 'status', 'url', 'join', 'models', 'get-model', 'offer', 'update-prep')][string]$Action = 'status',
    [Parameter(Position = 1)][string]$Target = '',
    [switch]$Auto,
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute'),
    [int]$TimeoutSeconds = 600
)

$ErrorActionPreference = 'Stop'

function Test-Administrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    return (New-Object Security.Principal.WindowsPrincipal $identity).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}

# Service and scheduled-task control needs administrator rights. The Start and
# Stop menu shortcuts run unelevated, so ask for elevation instead of failing
# with "Access Denied". The installer and the boot task already run elevated and
# skip this.
if ($Action -in @('start', 'stop', 'update-prep') -and -not (Test-Administrator)) {
    $self = $MyInvocation.MyCommand.Path
    $shell = if ($PSVersionTable.PSEdition -eq 'Core') { 'pwsh.exe' } else { 'powershell.exe' }
    $argumentList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$self`"", $Action)
    if ($Target) { $argumentList += "`"$Target`"" }
    try {
        $elevated = Start-Process -FilePath $shell -Verb RunAs -ArgumentList $argumentList -Wait -PassThru
        exit $elevated.ExitCode
    }
    catch {
        Write-Output 'TownCompute needs administrator rights to start or stop the hub.'
        Write-Output 'Right-click the shortcut and choose "Run as administrator".'
        exit 1
    }
}

# The other commands print an answer, so they do not open a second window. They
# need files in the data folder that only administrators can read. Only `url`
# (the dashboard shortcut) works without.
if ($Action -in @('status', 'join', 'models', 'get-model', 'offer') -and
    $env:TOWNCOMPUTE_HUBCTL_LIB -ne '1' -and -not (Test-Administrator)) {
    Write-Output "TownCompute needs administrator rights for this command: $Action"
    Write-Output 'Right-click PowerShell, choose "Run as administrator", and run the command again.'
    exit 1
}

. (Join-Path $PSScriptRoot 'dashboard-status.ps1')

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

# The executable behind a listening port ('' when nothing is listening or the
# owner cannot be read). Readiness must check this: the supervisor never starts
# the service when a foreign program already holds the port.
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

# With HTTPS on, the service listens on the port the setup wizard saved instead
# of the BIND_ADDR port (see service listen_addr). `start` must wait on that
# port too, the way status and url already read it.
function Select-WaitPort([int]$BindPort, [int]$SavedHttpsPort) {
    if ($SavedHttpsPort -ge 1 -and $SavedHttpsPort -le 65535) { return $SavedHttpsPort }
    return $BindPort
}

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

# The setup wizard may save an HTTPS port other than 443 when 443 is busy. The
# firewall rule configure.ps1 wrote then no longer matches the port the service
# binds, so make sure it names every port the hub uses. Idempotent; needs admin
# (start has already asked for it). A rule that is already right is left alone.
function Sync-HubFirewallRule([int]$BindPort, [int]$SavedHttpsPort, [bool]$LocalOnly = $false) {
    if ($Mode -ne 'hub') { return }
    if ($LocalOnly) {
        # Only this computer reaches the dashboard: no port is opened for it.
        & netsh advfirewall firewall delete rule name='TownCompute service' | Out-Null
        & netsh advfirewall firewall delete rule name='TownCompute service (public network)' | Out-Null
        return
    }
    $ports = "$BindPort,443"
    if ($SavedHttpsPort -ge 1 -and $SavedHttpsPort -notin @($BindPort, 443)) {
        $ports += ",$SavedHttpsPort"
    }
    $serviceExe = Join-Path $InstallDir 'service\towncompute-service.exe'
    if (-not (Test-FirewallRuleCurrent -Name 'TownCompute service' -Ports $ports -Profiles 'private,domain')) {
        & netsh advfirewall firewall delete rule name='TownCompute service' | Out-Null
        & netsh advfirewall firewall add rule name='TownCompute service' dir=in action=allow `
            protocol=TCP localport="$ports" profile=private,domain | Out-Null
    }
    if (-not (Test-FirewallRuleCurrent -Name 'TownCompute service (public network)' -Ports $ports -Profiles 'public' `
                -RemoteAddress 'LocalSubnet' -Program $serviceExe)) {
        & netsh advfirewall firewall delete rule name='TownCompute service (public network)' | Out-Null
        & netsh advfirewall firewall add rule name='TownCompute service (public network)' dir=in action=allow `
            protocol=TCP localport="$ports" profile=public remoteip=LocalSubnet program="$serviceExe" | Out-Null
    }
}

# Stop a process and everything it started. A child (llama-server,
# ggml-rpc-server) can inherit its parent's listening socket, so stopping only
# the parent leaves the port taken. A child counts only when it names this
# process as its parent AND started at or after it did: Windows keeps a dead
# parent's PID in ParentProcessId and PIDs are reused, so the timestamp keeps an
# unrelated process safe. If the parent is already gone, nothing below it is
# ours to stop.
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

function Stop-FromPidFile([string]$Name, [string]$ExpectedPathPrefix) {
    $pidFile = Join-Path $RunDir "$Name.pid"
    if (-not (Test-Path $pidFile)) { return }
    # A blank or truncated pid file used to throw under -ErrorAction Stop and
    # leave the process running; treat it as "nothing to stop".
    $processId = 0
    $text = ([string](Get-Content -Path $pidFile -ErrorAction SilentlyContinue | Select-Object -First 1)).Trim()
    if (-not [int]::TryParse($text, [ref]$processId)) {
        Remove-Item -Path $pidFile -Force -ErrorAction SilentlyContinue
        return
    }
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

# The bundled SearXNG (web search) runs out of <install>\searxng.
function Stop-SearxngLeftovers {
    Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith((Join-Path $InstallDir 'searxng'), [StringComparison]::OrdinalIgnoreCase) } |
        ForEach-Object { Stop-Process -Id ([int]$_.ProcessId) -Force -ErrorAction SilentlyContinue }
}

# True for a multimodal vision projector, which LUCID does not import as a
# model of its own. Mirrors is_mmproj_filename in the engine.
function Test-MmprojName([string]$Stem) {
    $lower = $Stem.ToLowerInvariant()
    return ($lower -eq 'mmproj' -or $lower.StartsWith('mmproj-') -or
        $lower.StartsWith('mmproj_') -or $lower.StartsWith('mmproj.') -or
        $lower.Contains('-mmproj') -or $lower.Contains('_mmproj'))
}

# How many models LUCID will import from this computer's model folder: the
# *.gguf files directly in it, not vision projectors, and a split model
# ("name-00001-of-00004.gguf") counts once. Mirrors import_local_models.
function Get-ModelFileCount {
    $folder = Get-ModelFolder
    $count = 0
    $splitSeen = @{}
    if (-not (Test-Path -LiteralPath $folder)) { return 0 }
    foreach ($file in @(Get-ChildItem -LiteralPath $folder -Filter '*.gguf' -File -ErrorAction SilentlyContinue)) {
        $stem = [System.IO.Path]::GetFileNameWithoutExtension($file.Name)
        if (Test-MmprojName $stem) { continue }
        if ($stem -match '^(?<base>.+)-[0-9]{5}-of-[0-9]{5}$') {
            $base = $Matches['base']
            if (-not $splitSeen.ContainsKey($base)) {
                $splitSeen[$base] = $true
                $count++
            }
        }
        else {
            $count++
        }
    }
    return $count
}

# How many on-device, non-network models LUCID reports right now.
function Get-OnDeviceModelCount($Models) {
    if (-not $Models -or -not $Models.models) { return 0 }
    return @($Models.models | Where-Object { $_.on_device -eq $true -and $_.source -ne 'network' }).Count
}

# Offer every model that is actually on this computer and fits it. LUCID also
# sets available_locally for network models it can ask another computer for, so
# that flag alone put models here that this computer does not have. A model too
# large for this computer is never offered; if the circle pools memory and the
# model fits the pool, it can still be offered.
# -Skip holds names already offered in this run; -Reported remembers models
# already reported as too large so each line is printed once.
function Enable-LocalModels {
    param($Models, [string[]]$Skip = @(), [hashtable]$Reported = $null)
    $names = @()
    if ($null -eq $Models) { $Models = Get-LucidControl '/models' }
    $clusterEnabled = $false
    if ($Models -and $Models.PSObject.Properties['pool'] -and $Models.pool.cluster_enabled -eq $true) {
        $clusterEnabled = $true
    }
    if ($Models -and $Models.models) {
        foreach ($row in $Models.models) {
            if ($row.on_device -ne $true) { continue }
            if ($row.source -eq 'network') { continue }
            $fits = $row.fits_local -eq $true
            if (-not $fits -and $clusterEnabled -and $row.fits_pool -eq $true) { $fits = $true }
            $name = if ($row.name) { [string]$row.name } else { [string]$row.id }
            if (-not $name) { continue }
            if (-not $fits) {
                if ($null -eq $Reported -or -not $Reported.ContainsKey($name)) {
                    Write-Host ("Not offered: {0} is larger than this computer can run." -f $name)
                    if ($null -ne $Reported) { $Reported[$name] = $true }
                }
                continue
            }
            if ($Skip -contains $name) { continue }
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

# The engine opens its API first and imports its model files in the background,
# so a single /models read right after a start often shows nothing. Poll until
# every model file has been imported or the time limit passes, offering each
# model as soon as it appears. The interval and limit can be overridden by
# tests through TOWNCOMPUTE_OFFER_POLL_SECONDS and TOWNCOMPUTE_OFFER_WAIT_SECONDS.
function Wait-OfferModels {
    $interval = 5
    if ($env:TOWNCOMPUTE_OFFER_POLL_SECONDS) { $interval = [int]$env:TOWNCOMPUTE_OFFER_POLL_SECONDS }
    $limit = 600
    if ($env:TOWNCOMPUTE_OFFER_WAIT_SECONDS) { $limit = [int]$env:TOWNCOMPUTE_OFFER_WAIT_SECONDS }
    $target = Get-ModelFileCount
    $offered = @()
    $reported = @{}
    $elapsed = 0
    while ($true) {
        $models = Get-LucidControl '/models'
        $new = @(Enable-LocalModels -Models $models -Skip $offered -Reported $reported)
        foreach ($name in $new) {
            if (-not ($offered -contains $name)) { $offered += $name }
        }
        if ((Get-OnDeviceModelCount $models) -ge $target) {
            return [pscustomobject]@{ Offered = @($offered); TimedOut = $false }
        }
        if ($elapsed -ge $limit) {
            return [pscustomobject]@{ Offered = @($offered); TimedOut = $true }
        }
        if ($interval -gt 0) {
            Start-Sleep -Seconds $interval
            $elapsed += $interval
        }
        else { $elapsed += 1 }
    }
}

function Get-ModelFolder {
    if ($envValues.ContainsKey('TOWNCOMPUTE_MODEL_DIR') -and $envValues['TOWNCOMPUTE_MODEL_DIR']) {
        return $envValues['TOWNCOMPUTE_MODEL_DIR']
    }
    return (Join-Path $Root 'models')
}

# Offer every local model. -Auto is the supervisor's quiet call when LUCID
# starts: it does nothing unless this is a helper, offering is not turned off
# in hub.env and the computer has joined a hub.
function Invoke-OfferModels([bool]$AutoMode) {
    if ($Mode -ne 'helper') {
        if ($AutoMode) { return }
        throw 'This computer is a main hub. Its models are offered from the dashboard.'
    }
    if ($AutoMode) {
        $setting = ''
        if ($envValues.ContainsKey('TOWNCOMPUTE_OFFER_MODELS')) {
            $setting = ([string]$envValues['TOWNCOMPUTE_OFFER_MODELS']).Trim().ToLower()
        }
        if ($setting -in @('0', 'false', 'no', 'off')) { return }
        # LUCID restores its enrollment a few seconds after a start.
        $deadline = (Get-Date).AddSeconds(90)
        while ((Get-Date) -lt $deadline) {
            if ((Test-LucidApi) -and (Test-Joined)) { break }
            Start-Sleep -Seconds 2
        }
        if (-not (Test-Joined)) { return }
    }
    elseif (-not (Test-LucidApi)) {
        throw 'LUCID is not running on this computer. Start TownCompute first.'
    }

    if ($AutoMode) {
        # The engine imports its model files after its API opens; wait for that
        # import instead of reading /models once and seeing nothing yet.
        $result = Wait-OfferModels
        if ($result.TimedOut) {
            $list = if ($result.Offered.Count -gt 0) { $result.Offered -join ', ' } else { 'none' }
            Write-Output ("Offer check stopped after 10 minutes; offered: " + $list)
            return
        }
        $offered = @($result.Offered)
    }
    else {
        $offered = @(Enable-LocalModels)
    }
    if ($offered.Count -gt 0) {
        Write-Output ("This computer offers: " + ($offered -join ', '))
    }
    else {
        Write-Output 'This computer has no models to offer yet.'
    }
}

# Tests dot-source this file with TOWNCOMPUTE_HUBCTL_LIB=1 to load the functions
# without reading an installed configuration or running an action.
$envValues = @{}
if ($env:TOWNCOMPUTE_HUBCTL_LIB -eq '1') { return }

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

function Test-JoinText($Value, [string]$Pattern) {
    return ($Value -is [string]) -and ($Value -cmatch ('\A(?:' + $Pattern + ')\z'))
}

# Every value in a code has exactly the shape a hub gives it: the same rules as
# the service (role.rs); deploy/tests/join-values.tsv lists cases for all.
function Test-JoinValues($Parsed) {
    if (-not (Test-JoinText $Parsed.invitation 'lucid://join/[A-Za-z0-9_-]+')) { return $false }
    if (-not (Test-JoinText $Parsed.back_token '[A-Za-z0-9_-]+')) { return $false }
    if (-not (Test-JoinText $Parsed.hub_url 'https?://(\[[0-9A-Fa-f:]+\]|[A-Za-z0-9._-]+)(:[0-9]{1,5})?/*')) { return $false }
    if ($Parsed.hub_url -match ':([0-9]+)/*$' -and ([int]$Matches[1] -lt 1 -or [int]$Matches[1] -gt 65535)) { return $false }
    # A hub always sends an address; none would blank the saved ones.
    $addresses = @($Parsed.bootstrap | Where-Object { $null -ne $_ })
    if ($addresses.Count -eq 0) { return $false }
    foreach ($address in $addresses) {
        if ($address -match '^/ip4/([0-9.]+)/' -and @($Matches[1] -split '\.' | Where-Object { [int]$_ -gt 255 }).Count) { return $false }
        if ($address -match '/tcp/([0-9]+)' -and ([int]$Matches[1] -lt 1 -or [int]$Matches[1] -gt 65535)) { return $false }
        if (-not (Test-JoinText $address '/(ip4/[0-9]{1,3}(\.[0-9]{1,3}){3}|ip6/[0-9A-Fa-f:]+|dns[46]?/[A-Za-z0-9.-]+)/tcp/[0-9]{1,5}(/p2p/[1-9A-HJ-NP-Za-km-z]+)?')) { return $false }
    }
    return $true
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
    if (-not (Test-JoinValues $parsed)) {
        throw 'That join code holds something TownCompute does not accept. Ask the hub for a new one.'
    }
    return $parsed
}

# Save one value in hub.env, replacing any line already there.
function Set-HubEnvValue([string]$Key, [string]$Value) {
    # A line break would write a second setting into the file.
    if ($Value -match '\p{Cc}') { throw "the value for $Key holds a line break or another control character" }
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
function Wait-Joined($Enroll) {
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
            # `state` is "connected" as soon as any computer is connected, also
            # one that has not approved this join.
            if ($enrollmentState -in @('connected', 'authorized', 'enrolled')) { return $true }
            if ($enrollmentState -eq 'failed') { return $false }
            if ($enrollmentState -eq 'pending') { $wasPending = $true }
            if ($wasPending -and $enrollmentState -eq 'idle' -and -not $resent) {
                try { Invoke-LucidControl '/enroll' $Enroll | Out-Null } catch { }
                $resent = $true
            }
        }
        Start-Sleep -Seconds 2
    }
    return $false
}

# --- Models without a dashboard ---------------------------------------------
# A helper has no TownCompute service, so it reads the model list that ships
# beside these scripts and asks LUCID directly. TOWNCOMPUTE_MODELS_LOCK points
# the commands at another list (used by the package tests).
function Get-ModelsLockPath {
    if ($env:TOWNCOMPUTE_MODELS_LOCK) { return $env:TOWNCOMPUTE_MODELS_LOCK }
    return (Join-Path $InstallDir 'scripts\models.lock')
}

function Read-ModelsLock {
    $path = Get-ModelsLockPath
    if (-not (Test-Path -LiteralPath $path)) {
        throw 'The model list (models.lock) is missing. Reinstall TownCompute.'
    }
    $catalog = [pscustomobject]@{ Default = ''; Models = @() }
    $models = New-Object System.Collections.ArrayList
    $current = $null
    foreach ($raw in Get-Content -LiteralPath $path) {
        $line = ($raw -replace '#.*$', '').Trim()
        if (-not $line) { continue }
        if ($line -eq '[[models]]') {
            if ($null -ne $current) { [void]$models.Add([pscustomobject]$current) }
            $current = @{}
            continue
        }
        $split = $line -split '=', 2
        if ($split.Count -ne 2) { continue }
        $key = $split[0].Trim()
        $value = $split[1].Trim().Trim('"')
        if ($null -eq $current) {
            if ($key -eq 'default') { $catalog.Default = $value }
        }
        else { $current[$key] = $value }
    }
    if ($null -ne $current) { [void]$models.Add([pscustomobject]$current) }
    $catalog.Models = @($models)
    return $catalog
}

function Get-ModelKey([string]$Name) {
    return ($Name.Trim() -replace ':latest$', '')
}

function Find-ModelEntry($Catalog, [string]$Name) {
    $wanted = Get-ModelKey $Name
    foreach ($entry in $Catalog.Models) {
        if ((Get-ModelKey ([string]$entry.name)) -eq $wanted) { return $entry }
    }
    return $null
}

function Get-ProvidingModels {
    $status = Get-LucidControl '/status'
    if ($status -and $status.providing_models) { return @($status.providing_models) }
    return @()
}

function Test-Joined {
    $status = Get-LucidControl '/status'
    if (-not $status) { return $false }
    $state = ''
    if ($status.enrollment -and $status.enrollment.state) { $state = [string]$status.enrollment.state }
    if ($state -in @('connected', 'authorized', 'enrolled')) { return $true }
    return ($status.state -eq 'connected')
}

# Ask LUCID to import a file that is already in its model folder. This is
# LUCID's Ollama-compatible endpoint, not the /api/lucid control API.
function Invoke-LucidImport([string]$Name) {
    $token = Get-LucidToken
    if (-not $token) { throw 'LUCID is not running on this computer yet.' }
    try {
        return Invoke-RestMethod -Uri "http://127.0.0.1:$LucidPort/api/pull" -Method Post `
            -ContentType 'application/json' `
            -Body (@{ name = $Name; stream = $false } | ConvertTo-Json -Compress) `
            -Headers @{ Authorization = "Bearer $token" } -TimeoutSec 600
    }
    catch {
        $text = ''
        if ($_.ErrorDetails -and $_.ErrorDetails.Message) { $text = $_.ErrorDetails.Message }
        elseif ($_.Exception.Message) { $text = $_.Exception.Message }
        throw (Get-LucidError $text)
    }
}

# A download that moves slower than 100 KB/s for this many seconds is stopped.
# TOWNCOMPUTE_DOWNLOAD_STALL_SECONDS overrides it (used by the tests).
function Get-DownloadStallSeconds {
    $raw = [string]$env:TOWNCOMPUTE_DOWNLOAD_STALL_SECONDS
    $seconds = 120
    $parsed = 0
    if ($raw -and [int]::TryParse($raw, [ref]$parsed) -and $parsed -gt 0) { $seconds = $parsed }
    return $seconds
}

# An overall ceiling so no download can hang forever, even while bytes trickle
# in just above the stall floor. TOWNCOMPUTE_DOWNLOAD_TIMEOUT_SECONDS overrides.
function Get-DownloadTimeoutSeconds {
    $raw = [string]$env:TOWNCOMPUTE_DOWNLOAD_TIMEOUT_SECONDS
    $seconds = 14400
    $parsed = 0
    if ($raw -and [int]::TryParse($raw, [ref]$parsed) -and $parsed -gt 0) { $seconds = $parsed }
    return $seconds
}

function Get-DownloadStallMessage([int]$StallSeconds) {
    $when = "$StallSeconds seconds"
    if ($StallSeconds -ge 60 -and ($StallSeconds % 60) -eq 0) {
        $minutes = [int]($StallSeconds / 60)
        $when = if ($minutes -eq 1) { '1 minute' } else { "$minutes minutes" }
    }
    return ("The download stopped moving for {0}. Check this computer's internet connection and run the command again." -f $when)
}

# Plain progress, one line per 10%: no terminal cursor games and no CPU cost.
function Write-DownloadProgress([int64]$Have, [int64]$Total, [ref]$LastStep) {
    if ($Total -le 0) { return }
    $percent = [Math]::Floor(($Have * 100.0) / $Total)
    $step = [int]([Math]::Floor($percent / 10))
    if ($step -gt $LastStep.Value) {
        $LastStep.Value = $step
        Write-Output ("  {0}% ({1:N0} MB of {2:N0} MB)" -f ($step * 10), ($Have / 1MB), ($Total / 1MB))
    }
}

function Quote-ProcessArg([string]$Value) {
    if ($Value -match '[\s"]') {
        return '"' + ($Value -replace '"', '\"') + '"'
    }
    return $Value
}

# curl.exe ships with Windows 10/11. --speed-time stops a transfer that stalls
# instead of waiting on it forever. The file is still checked afterwards.
function Get-ModelFileWithCurl([string]$Url, [string]$Part, [int64]$Size) {
    $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
    $stall = Get-DownloadStallSeconds
    # -sS: no progress meter of curl's own (ours is a plain line every 10%);
    # still print real errors to stderr.
    # --retry-max-time is one second under the stall window: a stalled transfer
    # is reported after that single window instead of being retried into more
    # minutes of waiting, while quick connection errors still get their retries.
    $retryMax = [Math]::Max(1, $stall - 1)
    $arguments = @('-sS', '-fL', '--retry', '3', '--retry-delay', '2', '--connect-timeout', '30',
        '--speed-limit', '102400', '--speed-time', [string]$stall,
        '--retry-max-time', [string]$retryMax, '-o', $Part, $Url)
    $argLine = (@($arguments | ForEach-Object { Quote-ProcessArg ([string]$_) })) -join ' '
    $started = Get-Date
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $curl
    $info.Arguments = $argLine
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($info)
    $errTask = $process.StandardError.ReadToEndAsync()
    $lastStep = 0
    $limit = Get-DownloadTimeoutSeconds
    while (-not $process.HasExited) {
        Start-Sleep -Milliseconds 1000
        if (Test-Path -LiteralPath $Part) {
            Write-DownloadProgress ([int64](Get-Item -LiteralPath $Part).Length) $Size ([ref]$lastStep)
        }
        if (((Get-Date) - $started).TotalSeconds -gt $limit) {
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
            throw ('The download took too long and was stopped. Check this computer''s internet connection and run the command again.')
        }
    }
    $process.WaitForExit()
    $exitCode = $process.ExitCode
    $errorText = $errTask.Result.Trim()
    if ($exitCode -ne 0) {
        if ($errorText -match 'too slow') { throw (Get-DownloadStallMessage $stall) }
        throw ("The download failed. Check this computer's internet connection and run the command again. ({0})" -f $errorText)
    }
}

# Fallback for a Windows without curl.exe: stream with the framework HTTP
# client and time out any single read that takes longer than the stall window.
function Get-ModelFileWithDotNet([string]$Url, [string]$Part, [int64]$Size) {
    Add-Type -AssemblyName System.Net.Http
    $stall = Get-DownloadStallSeconds
    $limit = Get-DownloadTimeoutSeconds
    $started = Get-Date
    $client = New-Object System.Net.Http.HttpClient
    $client.Timeout = [TimeSpan]::FromSeconds($limit)
    $file = $null
    $stream = $null
    try {
        $response = $client.GetAsync($Url, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
        $response.EnsureSuccessStatusCode() | Out-Null
        $stream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        $file = [System.IO.File]::Create($Part)
        $buffer = New-Object byte[] 131072
        $have = [int64]0
        $lastStep = 0
        while ($true) {
            $readTask = $stream.ReadAsync($buffer, 0, $buffer.Length)
            $completed = $false
            try { $completed = $readTask.Wait([TimeSpan]::FromSeconds($stall)) }
            catch [System.AggregateException] { throw $_.Exception.GetBaseException() }
            if (-not $completed) { throw (Get-DownloadStallMessage $stall) }
            $count = $readTask.Result
            if ($count -le 0) { break }
            $file.Write($buffer, 0, $count)
            $have += $count
            Write-DownloadProgress $have $Size ([ref]$lastStep)
            if (((Get-Date) - $started).TotalSeconds -gt $limit) {
                throw ('The download took too long and was stopped. Check this computer''s internet connection and run the command again.')
            }
        }
        $file.Flush()
    }
    finally {
        if ($file) { $file.Dispose() }
        if ($stream) { $stream.Dispose() }
        $client.Dispose()
    }
}

# Download one locked model, verify it, save it, import it and offer it. A
# failed download leaves no half file behind.
function Invoke-GetModel([string]$Name) {
    $catalog = Read-ModelsLock
    if (-not $Name) { $Name = [string]$catalog.Default }
    if (-not $Name) { throw 'The model list does not name a default model.' }
    $entry = Find-ModelEntry $catalog $Name
    if (-not $entry) {
        $available = (@($catalog.Models | ForEach-Object { $_.name }) -join ', ')
        throw ("No model named {0} is in the list. Available: {1}" -f $Name, $available)
    }
    $modelName = [string]$entry.name
    $url = [string]$entry.url
    $sha = ([string]$entry.sha256).ToLower()
    $size = [int64]$entry.size_bytes
    if (-not $url -or -not $sha -or $size -le 0) {
        throw ("The list entry for {0} is incomplete." -f $modelName)
    }
    if ($url -notmatch '^https://' -and $url -notmatch '^http://(127\.0\.0\.1|localhost)([:/]|$)') {
        throw ("The download address for {0} is not https." -f $modelName)
    }
    if ($modelName -notmatch '^[A-Za-z0-9][A-Za-z0-9._:-]{0,119}$') {
        throw 'That model name cannot be used as a file name.'
    }
    $fileName = $modelName.Replace(':', '-')
    $folder = Get-ModelFolder
    New-Item -ItemType Directory -Force $folder | Out-Null
    $target = Join-Path $folder "$fileName.gguf"
    $part = "$target.part"

    $alreadyThere = $false
    if (Test-Path -LiteralPath $target) {
        $item = Get-Item -LiteralPath $target
        $digest = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLower()
        if ($item.Length -eq $size -and $digest -eq $sha) { $alreadyThere = $true }
    }
    if ($alreadyThere) {
        Write-Output ("{0}.gguf is already here." -f $fileName)
    }
    else {
        try {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            $ProgressPreference = 'SilentlyContinue'
            $label = if ($entry.label) { [string]$entry.label } else { $modelName }
            Write-Output ("Downloading {0} ({1:N0} MB)..." -f $label, ($size / 1MB))
            $noCurl = ([string]$env:TOWNCOMPUTE_DOWNLOAD_NO_CURL).Trim().ToLower()
            $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
            if ($noCurl -and $noCurl -notin @('0', 'false', 'no', 'off')) {
                Get-ModelFileWithDotNet $url $part $size
            }
            elseif (Test-Path -LiteralPath $curl) {
                Get-ModelFileWithCurl $url $part $size
            }
            else {
                Get-ModelFileWithDotNet $url $part $size
            }
            $got = (Get-Item -LiteralPath $part).Length
            if ($got -ne $size) {
                throw ("The downloaded model is {0} bytes, but the list says {1} bytes. It was discarded; try the download again." -f $got, $size)
            }
            Write-Output 'Checking the download...'
            $digest = (Get-FileHash -LiteralPath $part -Algorithm SHA256).Hash.ToLower()
            if ($digest -ne $sha) {
                throw 'The downloaded model did not match its checksum (sha256), so it was discarded. Try the download again.'
            }
            if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Force }
            Move-Item -LiteralPath $part -Destination $target -Force
        }
        catch {
            if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue }
            throw $_.Exception.Message
        }
        Write-Output ("Saved {0}.gguf." -f $fileName)
    }

    if (-not (Test-LucidApi)) {
        throw 'The model is saved, but LUCID is not running. Start TownCompute, then run: hubctl.ps1 offer'
    }
    try { Invoke-LucidImport $modelName | Out-Null }
    catch { throw ("The model file is saved, but the AI engine did not import it: " + $_.Exception.Message) }
    Write-Output ("The AI engine imported {0}." -f $modelName)

    $offered = @(Enable-LocalModels)
    if ($offered -contains $modelName) {
        Write-Output ("This computer now offers {0}." -f $modelName)
    }
    else {
        Write-Output ("{0} is ready. If this computer has not joined a hub yet, it is not offered." -f $modelName)
    }
}

# Join the hub with one code: save the hub's addresses, restart LUCID, enroll,
# ask the hub to enroll back, then offer this computer's models.
# One join at a time: each one rewrites hub.env and restarts LUCID.
function Invoke-Join([string]$Code) {
    $one = New-Object System.Threading.Mutex($false, 'Global\TownComputeJoin')
    $mine = $false
    try {
        try { $mine = $one.WaitOne(0) }
        catch [System.Threading.AbandonedMutexException] { $mine = $true }
        if (-not $mine) {
            Write-Host 'Could not join: another join is running on this computer. Wait for it to finish.'
            return $false
        }
        $before = @(Get-Content -Path $EnvFile -ErrorAction SilentlyContinue)
        $joined = Invoke-OneJoin $Code
        if (-not $joined -and $before.Count -and
            (Compare-Object $before @(Get-Content -Path $EnvFile) -SyncWindow 0)) {
            # A failed join leaves this computer as it was: the settings, and
            # LUCID started again without the address of a hub it did not join.
            Set-Content -Path $EnvFile -Value $before -Encoding ASCII
            foreach ($key in 'LUCIDD_BOOTSTRAP_PEERS', 'TOWNCOMPUTE_HUB_URL') {
                $line = $before | Where-Object { $_.StartsWith("$key=") } | Select-Object -First 1
                Set-Item -Path ('env:' + $key) -Value $(if ($line) { $line.Substring($key.Length + 1) } else { '' })
            }
            [void](Restart-LucidForJoin)
        }
        return $joined
    }
    finally {
        if ($mine) { $one.ReleaseMutex() }
        $one.Dispose()
    }
}

# LUCID makes an invitation only once it has loaded a model, which takes a while
# after a restart. TOWNCOMPUTE_INVITE_TRIES lets the tests shorten the wait.
function Get-HelperInvitation {
    $tries = 30
    if ([string]$env:TOWNCOMPUTE_INVITE_TRIES -match '^[0-9]{1,3}\z') { $tries = [int]$env:TOWNCOMPUTE_INVITE_TRIES }
    for ($i = 0; $i -lt $tries; $i++) {
        if ($i -gt 0) { Start-Sleep -Seconds 2 }
        try {
            $made = Invoke-LucidControl '/invitations' @{}
            if ($made -and $made.invitation) { return [string]$made.invitation }
        }
        catch { }
    }
    return $null
}

function Invoke-OneJoin([string]$Code) {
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
    # The hub's web address, for the helper's update agent. Always https: the
    # agent accepts the hub's certificate for this one call only.
    Set-HubEnvValue 'TOWNCOMPUTE_HUB_URL' (([string]$join.hub_url) -replace '^http://', 'https://').TrimEnd('/')

    if (-not (Restart-LucidForJoin)) {
        Write-Host 'Could not join: LUCID did not come back after the restart. See the logs.'
        return $false
    }

    # The hub offers trust in both directions, and this accepts it: the hub may
    # use this computer's models. A hub before 0.2.0 offers one direction only.
    $enroll = @{ invitation = [string]$join.invitation; accept_mutual = $true }
    $bothWays = $false
    try {
        $bothWays = (Invoke-LucidControl '/invite/inspect' @{ invitation = [string]$join.invitation }).mutual -eq $true
    }
    catch { }
    try {
        Invoke-LucidControl '/enroll' $enroll | Out-Null
    }
    catch {
        Write-Host ("Could not join: " + $_.Exception.Message)
        return $false
    }
    if (-not (Wait-Joined $enroll)) {
        Write-Host 'Could not join: the hub did not accept this computer. Ask the hub for a new code.'
        return $false
    }

    # An older hub: make our own invitation and let the hub enroll with it.
    $helperInvitation = $null
    if (-not $bothWays) {
        $helperInvitation = Get-HelperInvitation
        if (-not $helperInvitation) {
            Write-Host "Joined, but the hub cannot use this computer's models yet. Update the hub, or get a model on this computer. Then make a new code on the hub and join again."
        }
    }
    if ($bothWays -or $helperInvitation) {
        $hubUrl = ([string]$join.hub_url).TrimEnd('/')
        # After a join in both directions this only closes the code at the hub.
        $back = @{ back_token = [string]$join.back_token }
        if ($bothWays) { $back.joined = $true } else { $back.invitation = $helperInvitation }
        $body = $back | ConvertTo-Json -Compress
        # The hub's certificate is usually its own, so the join code says which
        # one it is. A code without that has the certificate checked by Windows.
        $previous = [System.Net.ServicePointManager]::ServerCertificateValidationCallback
        $seen = @{ other = $false }
        try {
            $hubCert = [string]$join.hub_cert
            if ($hubCert -match '^[0-9a-f]{64}\z') {
                [System.Net.ServicePointManager]::ServerCertificateValidationCallback = {
                    param($source, $certificate, $chain, $errors)
                    $sha = [System.Security.Cryptography.SHA256]::Create()
                    $sum = $sha.ComputeHash($certificate.GetRawCertData())
                    $same = ([BitConverter]::ToString($sum) -replace '-', '') -eq $hubCert
                    if (-not $same) { $seen.other = $true }
                    return $same
                }.GetNewClosure()
            }
            Invoke-RestMethod -Uri "$hubUrl/helper/enroll-back" -Method Post `
                -ContentType 'application/json' -Body $body -TimeoutSec 60 | Out-Null
        }
        catch {
            if ($seen.other) {
                Write-Host "Joined, but the hub's certificate is not the one in this join code, so nothing was sent to it. Make a new code on the hub and join again."
            }
            elseif ($bothWays) {
                Write-Host 'Joined. The hub could not be told to close this code, so it stays valid until it ends by itself. Do not share it.'
            }
            else {
                Write-Host 'Joined, but the hub could not enroll back. The hub may not be able to use this computer yet.'
            }
        }
        finally {
            [System.Net.ServicePointManager]::ServerCertificateValidationCallback = $previous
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
                $parts[1].Trim() -in @('cert', 'self_signed', 'acme')) {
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
function Get-DashboardPath([string]$Scheme, [int]$Port, [string]$HostName = 'localhost') {
    # No answer counts as "not set up yet".
    if ((Get-SetupNeeded $Scheme $Port $HostName) -eq $false) { return '/' }
    return '/setup'
}

switch ($Action) {
    'status' {
        $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        Write-Output ("mode:      " + $Mode)

        # "running" means this install's own lucidd exists. A port that answers
        # with no lucidd behind it is an orphaned child (usually llama-server)
        # holding the socket; say who holds it instead of calling that running.
        $lucidProcess = Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
            Where-Object {
                $_.Name -eq 'lucidd.exe' -and $_.ExecutablePath -and
                $_.ExecutablePath.StartsWith((Join-Path $InstallDir 'lucid'), [StringComparison]::OrdinalIgnoreCase)
            } |
            Select-Object -First 1
        $lucidUp = $null -ne $lucidProcess
        $lucidLine = "lucid:     " + $(if ($lucidUp) { 'running' } else { 'down' }) + " on 127.0.0.1:$LucidPort"
        if (-not $lucidUp) {
            $holder = Get-NetTCPConnection -LocalPort $LucidPort -State Listen -ErrorAction SilentlyContinue |
                Select-Object -First 1
            if ($holder) {
                $owner = Get-CimInstance Win32_Process -Filter "ProcessId = $($holder.OwningProcess)" -ErrorAction SilentlyContinue
                if ($owner -and $owner.Name) {
                    $ownerPath = if ($owner.ExecutablePath) { " (" + [string]$owner.ExecutablePath + ")" } else { '' }
                    $lucidLine += "; port held by $([string]$owner.Name) process $($holder.OwningProcess)$ownerPath"
                }
                else {
                    $lucidLine += "; port held by process $($holder.OwningProcess)"
                }
            }
        }
        Write-Output $lucidLine

        $runtime = Get-LucidControl '/runtime'
        $engine = 'unknown'
        if ($runtime -and $runtime.runtime -and $runtime.runtime.status) { $engine = [string]$runtime.runtime.status }
        elseif (-not $lucidUp) { $engine = 'unknown (LUCID is down)' }
        Write-Output ("engine:    " + $engine)

        # peer_count is every open network link, including unapproved helpers
        # that come and go; authorized_peer_count is the real circle.
        $peers = Get-LucidControl '/peers'
        $peerCount = 'unknown'
        if ($peers -and $null -ne $peers.peer_count) { $peerCount = [string]$peers.peer_count }
        $lucidStatus = Get-LucidControl '/status'
        if ($lucidStatus -and $null -ne $lucidStatus.authorized_peer_count) {
            Write-Output ("circle:    " + [string]$lucidStatus.authorized_peer_count +
                " approved peers linked (" + $peerCount + " computers seen)")
        }
        else {
            Write-Output ("circle:    " + $peerCount + " peers")
        }

        if ($Mode -eq 'hub') {
            if (Test-Listening $PgPort) {
                $savedPort = Get-SavedHttpsPort
                if ($savedPort) { $ServicePort = $savedPort }
            }
            Write-Output ("dashboard: " + $(if (Test-Listening $ServicePort) { 'listening' } else { 'down' }) + " on http://$(Get-LocalName (Get-BindHost $envValues['BIND_ADDR'])):$ServicePort")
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
            # The supervisor starts Postgres at boot; start the service here too
            # so a restart after an update does not depend on that ordering.
            $pgService = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
            if ($pgService -and $pgService.Status -ne 'Running') {
                Start-Service -Name $ServiceName -ErrorAction SilentlyContinue
            }
            while (-not (Test-Listening $PgPort)) {
                if ((Get-Date) -gt $deadline) {
                    throw "Postgres did not open 127.0.0.1:$PgPort within $TimeoutSeconds s; see $Root\logs"
                }
                Start-Sleep -Seconds 3
            }
            # HTTPS binds the wizard's saved port, not BIND_ADDR. Read it from
            # the database, exactly as status and url do.
            $bindPort = ([Uri]('http://' + $envValues['BIND_ADDR'])).Port
            $savedHttpsPort = Get-SavedHttpsPort
            $ServicePort = Select-WaitPort $bindPort $savedHttpsPort
            Sync-HubFirewallRule $bindPort $savedHttpsPort (Test-LoopbackHost (Get-BindHost $envValues['BIND_ADDR']))
            if (Test-PortHeldByOther $ServicePort) {
                throw ("port $ServicePort is already used by another program (" +
                    (Get-PortOwnerPath $ServicePort) +
                    "); stop it and run TownCompute again. See $Root\logs")
            }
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
        if (-not $Target) { throw 'usage: hubctl.ps1 join <tcjoin1...>' }
        $ok = Invoke-Join $Target
        if ($ok) { Remove-Item -Path $JoinFile -Force -ErrorAction SilentlyContinue }
        else { exit 1 }
    }
    'models' {
        try {
            if (-not (Test-LucidApi)) { throw 'LUCID is not running on this computer. Start TownCompute first.' }
            $models = Get-LucidControl '/models'
            # `on_device` is true only when the files are on this computer.
            # `available_locally` is also true for a network model another
            # computer can serve, so it must not list an empty computer.
            $rows = @()
            $network = @()
            if ($models -and $models.models) {
                $rows = @($models.models | Where-Object { $_.on_device -eq $true -and $_.source -ne 'network' })
                $network = @($models.models | Where-Object { $_.source -eq 'network' -and $_.can_request -eq $true })
            }
            if ($rows.Count -eq 0) {
                Write-Output 'This computer has no models yet.'
                Write-Output 'Download one with: hubctl.ps1 get-model'
            }
            else {
                $providing = @(Get-ProvidingModels)
                Write-Output 'Models on this computer:'
                foreach ($row in $rows) {
                    $name = if ($row.name) { [string]$row.name } else { [string]$row.id }
                    if (-not $name) { continue }
                    $state = if ($providing -contains $name) { 'offered to the circle' } else { 'not offered' }
                    Write-Output ("  {0,-32} {1}" -f $name, $state)
                }
            }
            if ($network.Count -gt 0) {
                Write-Output ''
                Write-Output 'Offered by other computers:'
                foreach ($row in $network) {
                    $name = if ($row.name) { [string]$row.name } else { [string]$row.id }
                    if ($name) { Write-Output ("  {0}" -f $name) }
                }
            }
        }
        catch {
            Write-Output ('Could not list models: ' + $_.Exception.Message)
            exit 1
        }
    }
    'get-model' {
        try { Invoke-GetModel $Target }
        catch {
            Write-Output ('Could not get the model: ' + $_.Exception.Message)
            exit 1
        }
    }
    'offer' {
        try { Invoke-OfferModels ([bool]$Auto) }
        catch {
            Write-Output ('Could not offer models: ' + $_.Exception.Message)
            exit 1
        }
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
                        $parts[1].Trim() -in @('cert', 'self_signed', 'acme')) {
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
        $name = Get-LocalName (Get-BindHost $envValues['BIND_ADDR'])
        $path = if (Test-Listening $endpointPort) { Get-DashboardPath $scheme $endpointPort $name } else { '/setup' }
        Write-Output ("{0}://{1}:{2}{3}" -f $scheme, $name, $endpointPort, $path)
    }
    'update-prep' {
        # The same stop sequence the installer runs before it replaces files;
        # kept in a script so the hand upgrade and the dashboard path share it.
        $prep = Join-Path $InstallDir 'scripts\update-prep.ps1'
        if (-not (Test-Path $prep)) { throw 'update-prep.ps1 is missing; reinstall TownCompute.' }
        & $prep -InstallDir $InstallDir -Root $Root
    }
    'stop' {
        New-Item -ItemType Directory -Force $RunDir | Out-Null
        Set-Content -Path $StopFlag -Value 'stop' -Encoding ASCII
        Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 2
        Stop-FromPidFile 'lucid' (Join-Path $InstallDir 'lucid')
        Stop-LucidLeftovers
        Stop-FromPidFile 'service' (Join-Path $InstallDir 'service')
        Stop-FromPidFile 'searxng' (Join-Path $InstallDir 'searxng')
        Stop-SearxngLeftovers
        $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if ($service -and $service.Status -ne 'Stopped') { Stop-Service -Name $ServiceName -Force }
        Remove-Item -Path $StopFlag -Force -ErrorAction SilentlyContinue
        Write-Output 'TownCompute stopped'
    }
}
