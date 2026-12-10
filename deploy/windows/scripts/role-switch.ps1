# Make this computer a helper after the first-run setup page asked for it.
#
# The hub service (SYSTEM) writes <Root>\data\setup\role-request.json and starts
# this script through a one-shot scheduled task (TownComputeRoleSwitch), so the
# worker is not a child of the service it is about to stop. The join code stays
# in the request file; it is never on the task's command line.
#
# Nothing in the request is trusted: this script removes it first, checks the
# join code itself ("tcjoin1." then base64url characters, at most 4096), refuses
# a computer that is already a helper, then does what the installer does:
# hubctl stop, configure -Mode helper -Join, hubctl start. It writes
# role-result.json next to the request for the dashboard to read.
#
# -DryRun checks the request and prints what it would do. It changes nothing
# and never touches the scheduled task. The test passes -Root to a scratch
# folder.

param(
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute'),
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$MaxCodeLength = 4096
$MaxRequestBytes = 16384
$SetupDir = Join-Path $Root 'data\setup'
$RequestFile = Join-Path $SetupDir 'role-request.json'
$ResultFile = Join-Path $SetupDir 'role-result.json'
$LogFile = Join-Path $Root 'logs\role-switch.log'
$EnvFile = Join-Path $Root 'config\hub.env'
$TaskName = 'TownComputeRoleSwitch'

function Write-RoleLog([string]$Text) {
    try {
        New-Item -ItemType Directory -Force (Split-Path -Parent $LogFile) | Out-Null
        Add-Content -Path $LogFile -Value ("[{0}] {1}" -f (Get-Date -Format o), $Text)
    }
    catch { }
}

function Write-RoleResult([string]$State, [string]$Message) {
    $Message = ($Message -replace '["\\\r\n]', ' ')
    if ($Message.Length -gt 300) { $Message = $Message.Substring(0, 300) }
    try {
        New-Item -ItemType Directory -Force $SetupDir | Out-Null
        $json = '{{"state":"{0}","message":"{1}"}}' -f $State, $Message
        Set-Content -Path $ResultFile -Value $json -Encoding ASCII
    }
    catch { Write-RoleLog "could not write result: $($_.Exception.Message)" }
}

# The same rule as the service and the shell trigger.
function Test-JoinCode([string]$Code) {
    if (-not $Code) { return $false }
    if ($Code.Length -gt $MaxCodeLength) { return $false }
    return [bool]($Code -cmatch '^tcjoin1\.[A-Za-z0-9_-]+$')
}

function Get-EnvValue([string]$Name) {
    if (-not (Test-Path -LiteralPath $EnvFile)) { return '' }
    foreach ($line in Get-Content -LiteralPath $EnvFile) {
        if ($line -match ('^' + [regex]::Escape($Name) + '=(.*)$')) { return $Matches[1].Trim() }
    }
    return ''
}

function Remove-RoleTask {
    if ($DryRun) { return }
    try { Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue } catch { }
}

function Stop-Refused([string]$Message) {
    Write-RoleLog "refused: $Message"
    Write-RoleResult 'failed' $Message
    Remove-RoleTask
    exit 0
}

# --- Take the request -------------------------------------------------------
$item = Get-Item -LiteralPath $RequestFile -Force -ErrorAction SilentlyContinue
if ($null -eq $item) { Remove-RoleTask; exit 0 }
$text = ''
$plain = (-not $item.PSIsContainer) -and (-not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) -and ($item.Length -le $MaxRequestBytes)
if ($plain) { $text = Get-Content -LiteralPath $RequestFile -Raw }
# Remove it first, whatever it holds, so a bad request cannot run twice.
if (-not $DryRun) { Remove-Item -LiteralPath $RequestFile -Force -ErrorAction SilentlyContinue }
if (-not $plain) { Stop-Refused 'The request was not a plain file, so it was ignored.' }

$code = ''
try { $code = [string](($text | ConvertFrom-Json).join_code) } catch { }
$code = $code.Trim()
if (-not (Test-JoinCode $code)) {
    Stop-Refused 'That is not a TownCompute join code. It should start with tcjoin1.'
}
if ((Get-EnvValue 'TOWNCOMPUTE_MODE').ToLower() -eq 'helper') {
    Stop-Refused 'This computer is already a helper. To join another hub, use the Join step on the hub''s Your computers page.'
}
$InstallDir = Get-EnvValue 'TOWNCOMPUTE_INSTALL_DIR'
if (-not $InstallDir) { $InstallDir = Split-Path -Parent $PSScriptRoot }
$hubctl = Join-Path $InstallDir 'scripts\hubctl.ps1'
$configure = Join-Path $InstallDir 'scripts\configure.ps1'
if (-not ((Test-Path -LiteralPath $hubctl) -and (Test-Path -LiteralPath $configure))) {
    Stop-Refused 'TownCompute''s helper tools are missing from this computer.'
}

if ($DryRun) {
    Write-Output "dry run: the code is valid; would run hubctl stop, configure -Mode helper -Join <code>, hubctl start in $InstallDir"
    exit 0
}

# --- Do the change ----------------------------------------------------------
Write-RoleResult 'running' 'Making this computer a helper.'
Write-RoleLog 'starting helper conversion'
$shell = (Get-Command powershell.exe).Source
function Invoke-RoleStep([string]$Name, [string[]]$Arguments) {
    & $shell -NoProfile -ExecutionPolicy Bypass @Arguments 2>&1 | ForEach-Object { Write-RoleLog "$Name : $_" }
    return $LASTEXITCODE
}
try {
    [void](Invoke-RoleStep 'stop' @('-File', $hubctl, 'stop'))
    $rc = Invoke-RoleStep 'configure' @('-File', $configure, '-InstallDir', $InstallDir, '-Mode', 'helper', '-Join', $code)
    if ($rc -ne 0) {
        # Put the hub back the way it was, so it is not left stopped.
        [void](Invoke-RoleStep 'restart' @('-File', $hubctl, 'start'))
        Write-RoleResult 'failed' 'TownCompute could not make this computer a helper. Check the log on this computer.'
        Remove-RoleTask
        exit 0
    }
    $rc = Invoke-RoleStep 'start' @('-File', $hubctl, 'start')
    if ($rc -ne 0) {
        Write-RoleResult 'failed' 'This computer is now a helper, but it did not start. Check the log on this computer.'
    }
    else {
        Write-RoleResult 'done' 'This computer is now a helper.'
    }
}
catch {
    Write-RoleLog "error: $($_.Exception.Message)"
    Write-RoleResult 'failed' 'TownCompute could not make this computer a helper. Check the log on this computer.'
}
Remove-RoleTask
exit 0
