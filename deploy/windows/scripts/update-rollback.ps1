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
#   3. restore the pre-update backup into a NEW database, then swap the names,
#   4. run the previous installer silently; its own start step brings the hub
#      back up,
#   5. delete the newer database.
# Step 3 must finish before the old service starts: the older version cannot
# read a database that the newer migrations changed, which is why the backup is
# required at all. The backup is not restored over the live database: tables
# that the newer version added are not in the backup, so the old tables they
# point at cannot be dropped and the restore stops halfway. With a new database
# the live one stays whole until the restore has worked. When a step fails, the
# live database is put back and the hub starts again on the current version.
#
# Every step is appended to <Root>\logs\update-rollback.log. -DryRun logs the
# plan and changes nothing; the test uses it.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File update-rollback.ps1 `
#       -InstallDir "C:\Program Files\TownCompute" `
#       -InstallerPath "C:\ProgramData\TownCompute\data\updates\TownCompute-0.1.4.exe" `
#       -BackupFile "C:\Backups\towncompute-20261206-120000.dump" `
#       -InstallerSha256 "<the hex SHA-256 recorded at download>"

param(
    [Parameter(Mandatory = $true)][string]$InstallDir,
    [Parameter(Mandatory = $true)][string]$InstallerPath,
    [Parameter(Mandatory = $true)][string]$BackupFile,
    [Parameter(Mandatory = $true)][string]$InstallerSha256,
    [Parameter(Mandatory = $true)][string]$PreviousVersion,
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute'),
    [int]$SignatureSeconds = 60,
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

# The previous installer deletes the scripts folder before it copies its own. A
# copy of the stop script lets a failed install still be undone. It goes in the
# program folder, where only administrators can write.
if (Test-Path -LiteralPath $PrepScript) {
    $prepCopy = Join-Path $InstallDir 'update-prep-for-rollback.ps1'
    Copy-Item -LiteralPath $PrepScript -Destination $prepCopy -Force
    $PrepScript = $prepCopy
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

$TaskName = 'TownComputeHub'
$stamp = Get-Date -Format 'yyyyMMddHHmmss'
$restoredName = "towncompute_goback_$stamp"
$newerName = "towncompute_newer_$stamp"
$created = $false
$swapped = $false

$psql = Join-Path $PostgresBin 'psql.exe'
if (-not (Test-Path -LiteralPath $psql)) { $psql = 'psql.exe' }
$pgRestore = Join-Path $PostgresBin 'pg_restore.exe'
if (-not (Test-Path -LiteralPath $pgRestore)) { $pgRestore = 'pg_restore.exe' }

# Run a PostgreSQL tool and log what it says. Its messages go to stderr, which
# must not stop this script: the exit code decides.
function Invoke-Pg([string]$Exe, [string[]]$Arguments, [string]$What) {
    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $said = @(& $Exe @Arguments 2>&1 | ForEach-Object { [string]$_ })
        $code = $LASTEXITCODE
    }
    finally { $ErrorActionPreference = $previousPreference }
    if ($code -ne 0) {
        foreach ($line in ($said | Select-Object -Last 10)) { Write-Step "update-rollback:   $line" }
        throw "$What failed with code $code"
    }
    $said
}

# Database names are changed from the maintenance database, one statement each.
function Invoke-Sql([string]$Sql, [string]$What) {
    Invoke-Pg $psql @('-X', '-w', '-q', '-v', 'ON_ERROR_STOP=1', '-h', $dbHost, '-p', "$dbPort",
        '-U', $user, '-d', 'postgres', '-c', $Sql) $What | Out-Null
}

$previousPassword = $env:PGPASSWORD
if ($password) { $env:PGPASSWORD = $password }
try {
    # The name goes into SQL without quotes: Windows PowerShell drops double
    # quotes inside an argument. The installer always uses a plain name.
    if ($dbName -cnotmatch '^[a-z_][a-z0-9_]*$') { throw "the database name $dbName cannot be used" }

    Write-Step 'update-rollback: stopping TownCompute'
    if (-not (Test-Path -LiteralPath $PrepScript)) {
        throw "update-prep.ps1 is missing; reinstall TownCompute"
    }
    & $PrepScript -InstallDir $InstallDir -Root $Root
    if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) {
        throw "update-prep exited with code $LASTEXITCODE"
    }

    # update-prep stops the database so files can be replaced. The restore needs
    # it running, and nothing else may use it while the restore runs.
    $pgService = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($pgService -and $pgService.Status -ne 'Running') {
        Write-Step 'update-rollback: starting the database service for the restore'
        Start-Service -Name $ServiceName
        (Get-Service -Name $ServiceName).WaitForStatus('Running', '00:01:00')
    }

    Write-Step ("update-rollback: restoring {0} into the new database {1}" -f $BackupFile, $restoredName)
    Invoke-Sql "CREATE DATABASE $restoredName" 'making the new database'
    $created = $true
    Invoke-Pg $pgRestore @('--no-password', '--no-owner', '--exit-on-error', '-h', $dbHost,
        '-p', "$dbPort", '-U', $user, '-d', $restoredName, $BackupFile) 'pg_restore' | Out-Null

    Write-Step ("update-rollback: the restore worked; putting it in the place of {0}" -f $dbName)
    Invoke-Sql "ALTER DATABASE $dbName RENAME TO $newerName" 'setting the newer database aside'
    $swapped = $true
    Invoke-Sql "ALTER DATABASE $restoredName RENAME TO $dbName" 'putting the restored database in place'
    $created = $false

    Write-Step ("update-rollback: installing the previous version from {0}" -f $InstallerPath)
    # Start-Process -Wait: PowerShell does not wait for a windowed program that
    # it starts with "&".
    # Checked again here, directly before it runs as SYSTEM: the restore can
    # take minutes. The same rule as the service (helper_agent.rs).
    if ((Get-FileHash -LiteralPath $InstallerPath -Algorithm SHA256).Hash -ne $InstallerSha256) {
        throw 'the previous installer no longer matches its checksum, so it was not started'
    }
    # Each check runs on its own with a time limit: the hub is stopped now, and
    # a hanging check would leave it that way.
    function Get-CheckAnswer([string]$Script) {
        $answerFile = Join-Path $LogDir 'signature-answer.txt'
        $env:TOWNCOMPUTE_SIGNED_FILE = $InstallerPath
        # Windows PowerShell, also when this script was started with another one,
        # whose module path would hide the signature command.
        $modulePath = $env:PSModulePath
        $env:PSModulePath = $null
        $check = Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe') `
            -WindowStyle Hidden -PassThru -RedirectStandardOutput $answerFile -ArgumentList @('-NoProfile',
            '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', "`"$(Join-Path $PSScriptRoot $Script)`"")
        $answer = ''
        if ($check.WaitForExit($SignatureSeconds * 1000)) {
            $answer = "$(Get-Content -LiteralPath $answerFile -ErrorAction SilentlyContinue | Select-Object -Last 1)".Trim()
        }
        else {
            # Only the program started here.
            Stop-Process -Id $check.Id -Force -ErrorAction SilentlyContinue
            $check.WaitForExit(10000) | Out-Null
        }
        $env:PSModulePath = $modulePath
        Remove-Item Env:\TOWNCOMPUTE_SIGNED_FILE -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $answerFile -Force -ErrorAction SilentlyContinue
        $answer
    }
    $answer = Get-CheckAnswer 'check-signature.ps1'
    if ($answer -cne 'OK') {
        if ($answer -clike 'BAD *' -and $answer -cne 'BAD status UnknownError') {
            throw "the previous installer is not signed by the TownCompute publisher ($answer), so it was not started"
        }
        throw "the previous installer's signature could not be checked ($answer), so it was not started. Try again"
    }
    # A signature says who made the file, not which version it is.
    $answer = Get-CheckAnswer 'installer-version.ps1'
    if ($answer -cne ('VERSION ' + $PreviousVersion.TrimStart('v'))) {
        if ($answer -clike 'BAD *' -or $answer -clike 'VERSION *') {
            throw "the previous installer is not version $PreviousVersion ($answer), so it was not started"
        }
        throw "the previous installer's version could not be checked ($answer), so it was not started. Try again"
    }
    $setup = Start-Process -FilePath $InstallerPath -PassThru -Wait -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$InstallLog`"")
    # 9 (towncompute.iss): the files are in place but the setup step failed. The
    # older program is installed, so its database stays; the newer one is kept.
    $setupFailed = $setup.ExitCode -eq 9
    if ($setup.ExitCode -ne 0 -and -not $setupFailed) {
        throw "the installer exited with code $($setup.ExitCode)"
    }

    # The confirm dialog said that changes since the backup are lost. The newer
    # database holds them, so it does not stay on the disk.
    # Delete it only when the older version is really up.
    $port = 0
    if ($values.ContainsKey('BIND_ADDR')) { try { $port = ([Uri]('http://' + $values['BIND_ADDR'])).Port } catch { } }
    # With HTTPS on, the service listens on the port the setup wizard saved
    # (hub-host.ps1 reads it the same way).
    try {
        $saved = Invoke-Pg $psql @('-X', '-w', '-t', '-A', '-h', $dbHost, '-p', "$dbPort", '-U', $user, '-d', $dbName, '-c',
            "SELECT public_port FROM org_settings WHERE id AND public_port BETWEEN 1 AND 65535 AND tls_mode IN ('cert', 'self_signed', 'acme')") 'reading the saved port'
        if ("$saved" -match '^\s*(\d+)\s*$') { $port = [int]$Matches[1] }
    }
    catch { Write-Step ("update-rollback: {0}" -f $_.Exception.Message) }
    $deadline = (Get-Date).AddMinutes(5)
    $up = $false
    while (-not $setupFailed -and -not $up -and (Get-Date) -lt $deadline) {
        $up = [bool](Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue)
        if (-not $up) { Start-Sleep -Seconds 3 }
    }
    if ($setupFailed) {
        Write-Step ("update-rollback: warning: the previous version is installed, but its setup step failed " +
            "(see $env:ProgramData\TownCompute-configure.log). The newer database is kept as $newerName")
    }
    elseif ($up) {
        try { Invoke-Sql "DROP DATABASE $newerName" 'deleting the newer database' }
        catch { Write-Step ("update-rollback: warning: {0}" -f $_.Exception.Message) }
        Write-Step 'update-rollback: done; the previous version is running'
    }
    else {
        Write-Step ("update-rollback: warning: the previous version is installed but does not answer on port " +
            "$port. The newer database is kept as $newerName")
    }
    exit 0
}
catch {
    Write-Step ("update-rollback: failed: {0}" -f $_.Exception.Message)
    # Put things back as they were and start the current version again. After an
    # installer that stopped halfway, program files can be missing: then the
    # newer installer has to run once more, and its data is in place for it.
    try {
        if ($swapped) {
            & $PrepScript -InstallDir $InstallDir -Root $Root
            Start-Service -Name $ServiceName
            (Get-Service -Name $ServiceName).WaitForStatus('Running', '00:01:00')
            if (-not $created) {
                Invoke-Sql "ALTER DATABASE $dbName RENAME TO $restoredName" 'taking the restored database out'
                $created = $true
            }
            Invoke-Sql "ALTER DATABASE $newerName RENAME TO $dbName" 'putting the newer database back'
        }
        if ($created) { Invoke-Sql "DROP DATABASE $restoredName" 'deleting the restored copy' }
        Write-Step ('update-rollback: the database is as it was before going back. If TownCompute does ' +
            'not start, run the installer of the newer version again')
    }
    catch { Write-Step ("update-rollback: could not undo: {0}" -f $_.Exception.Message) }
    Remove-Item -Path (Join-Path $Root 'run\stop.flag') -Force -ErrorAction SilentlyContinue
    Start-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    exit 1
}
finally {
    Remove-Item -Path (Join-Path $InstallDir 'update-prep-for-rollback.ps1') -Force -ErrorAction SilentlyContinue
    if ($null -eq $previousPassword) { Remove-Item Env:\PGPASSWORD -ErrorAction SilentlyContinue }
    else { $env:PGPASSWORD = $previousPassword }
}
