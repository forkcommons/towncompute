# Go back to the previous TownCompute version after a dashboard update.
#
# The dashboard offers this only on Windows, only to a staff admin, and only
# after a confirm dialog: the database goes back to the backup taken just
# before the update, so chats and other changes made since then are lost.
#
# The service schedules this script as a one-time task (SYSTEM, highest) so the
# work continues after the service stops. Order matters:
#   1. stop everything (update-prep), so nothing reads the database,
#   2. start the database service again (update-prep stopped it),
#   3. pg_restore the pre-update backup into the same database,
#   4. run the previous installer silently; its own start step brings the hub
#      back up.
# Step 3 must finish before the old service starts: the older version cannot
# read a database that the newer migrations changed, which is why the backup is
# required at all. Restoring before the installer runs guarantees that.
#
# Every step is appended to <Root>\logs\update-rollback.log. -DryRun logs the
# plan and changes nothing; the test uses it.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File update-rollback.ps1 `
#       -InstallDir "C:\Program Files\TownCompute" `
#       -InstallerPath "C:\ProgramData\TownCompute\data\updates\TownCompute-0.1.4.exe" `
#       -BackupFile "C:\Backups\towncompute-20261206-120000.dump"

param(
    [Parameter(Mandatory = $true)][string]$InstallDir,
    [Parameter(Mandatory = $true)][string]$InstallerPath,
    [Parameter(Mandatory = $true)][string]$BackupFile,
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute'),
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

$LogDir = Join-Path $Root 'logs'
$LogFile = Join-Path $LogDir 'update-rollback.log'
$EnvFile = Join-Path $Root 'config\hub.env'
$PrepScript = Join-Path $InstallDir 'scripts\update-prep.ps1'
$PostgresBin = Join-Path $InstallDir 'postgres\bin'
$InstallLog = Join-Path $LogDir 'rollback-install.log'
$ServiceName = 'TownComputePostgres'

New-Item -ItemType Directory -Force $LogDir | Out-Null

function Write-Step([string]$Message) {
    $line = "[{0}] {1}" -f (Get-Date -Format o), $Message
    Write-Output $line
    Add-Content -Path $LogFile -Value $line -ErrorAction SilentlyContinue
}

function Read-EnvFile([string]$Path) {
    $values = @{}
    if (-not (Test-Path -LiteralPath $Path)) { return $values }
    foreach ($line in Get-Content -LiteralPath $Path) {
        if ($line -match '^([A-Z0-9_]+)=(.*)$') { $values[$Matches[1]] = $Matches[2] }
    }
    return $values
}

Write-Step ("update-rollback: install={0} installer={1} backup={2} dry_run={3}" -f `
        $InstallDir, $InstallerPath, $BackupFile, [bool]$DryRun)

if (-not (Test-Path -LiteralPath $InstallerPath)) {
    Write-Step "update-rollback: the previous installer is missing: $InstallerPath"
    exit 2
}
if (-not (Test-Path -LiteralPath $BackupFile)) {
    Write-Step "update-rollback: the backup taken before the update is missing: $BackupFile"
    exit 2
}

if ($DryRun) {
    Write-Step (("update-rollback: dry run; would stop the hub, restore {0} into the database, " +
        "then run {1}. Nothing was changed.") -f $BackupFile, $InstallerPath)
    exit 0
}

$values = Read-EnvFile $EnvFile
if (-not $values.ContainsKey('DATABASE_URL') -or -not $values['DATABASE_URL']) {
    Write-Step 'update-rollback: hub.env has no DATABASE_URL; nothing was changed'
    exit 1
}

$uri = [Uri]$values['DATABASE_URL']
$userInfo = $uri.UserInfo
$user = $uri.UserInfo
$password = ''
if ($userInfo.Contains(':')) {
    $parts = $userInfo.Split(':', 2)
    $user = $parts[0]
    $password = $parts[1]
}
$user = [Uri]::UnescapeDataString($user)
$password = [Uri]::UnescapeDataString($password)
$dbHost = $uri.Host
$dbPort = if ($uri.Port -gt 0) { $uri.Port } else { 5432 }
$dbName = $uri.AbsolutePath.TrimStart('/')

try {
    Write-Step 'update-rollback: stopping TownCompute'
    if (-not (Test-Path -LiteralPath $PrepScript)) {
        throw "update-prep.ps1 is missing; reinstall TownCompute"
    }
    & $PrepScript -InstallDir $InstallDir -Root $Root
    if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) {
        throw "update-prep exited with code $LASTEXITCODE"
    }

    # update-prep stops the database so files can be replaced. pg_restore needs
    # it running, and nothing else may use it while the restore runs.
    $pgService = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($pgService -and $pgService.Status -ne 'Running') {
        Write-Step 'update-rollback: starting the database service for the restore'
        Start-Service -Name $ServiceName
        (Get-Service -Name $ServiceName).WaitForStatus('Running', '00:01:00')
    }

    $pgRestore = Join-Path $PostgresBin 'pg_restore.exe'
    if (-not (Test-Path -LiteralPath $pgRestore)) { $pgRestore = 'pg_restore.exe' }
    $previousPassword = $env:PGPASSWORD
    if ($password) { $env:PGPASSWORD = $password }
    try {
        Write-Step ("update-rollback: restoring {0} into {1}" -f $BackupFile, $dbName)
        & $pgRestore --no-owner --clean --if-exists -h $dbHost -p $dbPort -U $user -d $dbName $BackupFile
        if ($LASTEXITCODE -ne 0) {
            throw "pg_restore exited with code $LASTEXITCODE"
        }
    }
    finally {
        if ($null -eq $previousPassword) { Remove-Item Env:\PGPASSWORD -ErrorAction SilentlyContinue }
        else { $env:PGPASSWORD = $previousPassword }
    }

    Write-Step ("update-rollback: installing the previous version from {0}" -f $InstallerPath)
    & $InstallerPath /VERYSILENT /SUPPRESSMSGBOXES /NORESTART "/LOG=$InstallLog"
    if ($LASTEXITCODE -ne 0) {
        throw "the installer exited with code $LASTEXITCODE"
    }

    Write-Step 'update-rollback: done; the hub starts again from the installer'
    exit 0
}
catch {
    Write-Step ("update-rollback: failed: {0}" -f $_.Exception.Message)
    exit 1
}
