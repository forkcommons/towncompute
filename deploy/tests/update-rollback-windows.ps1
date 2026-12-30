# The update rollback script must plan correctly and change nothing in dry-run
# mode. Then it runs for real against a throw-away database cluster of its own:
# the backup takes the place of the newer database, and a failed step puts the
# newer database back. The service, task and port commands are stand-ins here,
# and the installer and the stop script are small fakes: nothing of an installed
# TownCompute is touched. The real part needs the PostgreSQL programs
# (TOWNCOMPUTE_PG_BIN_DIR, PGBIN, or on the PATH).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\update-rollback-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$scriptPath = Join-Path $root 'deploy\windows\scripts\update-rollback.ps1'
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('update-rollback-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$failures = 0

function Ok([string]$Label) {
    Write-Output "ok - $Label"
}

function Not-Ok([string]$Label, [string]$Why) {
    Write-Output "not ok - $Label`: $Why"
    $script:failures++
}

try {
    $installDir = Join-Path $tmp 'install'
    New-Item -ItemType Directory -Path (Join-Path $installDir 'scripts') -Force | Out-Null
    $installer = Join-Path $tmp 'TownCompute-0.1.3.exe'
    $backup = Join-Path $tmp 'towncompute-20261206-120000.dump'
    [System.IO.File]::WriteAllText($installer, 'pretend installer')
    [System.IO.File]::WriteAllText($backup, 'pretend dump')

    $log = Join-Path $tmp 'logs\update-rollback.log'

    $code = & $scriptPath -InstallDir $installDir -InstallerPath $installer -BackupFile $backup `
        -Root $tmp -DryRun -InstallerSha256 ('0' * 64) -PreviousVersion 0.1.15 6>&1 | Out-Null
    $exit = $LASTEXITCODE
    if ($exit -eq 0) { Ok 'dry run exits 0' } else { Not-Ok 'dry run exits 0' "exit=$exit" }

    $text = if (Test-Path $log) { Get-Content -LiteralPath $log -Raw } else { '' }
    if ($text -match 'dry run') { Ok 'dry run is logged' } else { Not-Ok 'dry run is logged' 'log has no dry run line' }
    if ($text -notmatch 'stopping TownCompute' -and $text -notmatch 'restoring') {
        Ok 'dry run stops and restores nothing'
    }
    else {
        Not-Ok 'dry run stops and restores nothing' 'a real step was logged'
    }

    $missing = Join-Path $tmp 'missing.exe'
    & $scriptPath -InstallDir $installDir -InstallerPath $missing -BackupFile $backup `
        -Root $tmp -DryRun -InstallerSha256 ('0' * 64) -PreviousVersion 0.1.15 6>&1 | Out-Null
    $exit = $LASTEXITCODE
    if ($exit -eq 2) { Ok 'a missing installer exits 2' } else { Not-Ok 'a missing installer exits 2' "exit=$exit" }

    # --- The real run -------------------------------------------------------
    $pgBin = @($env:TOWNCOMPUTE_PG_BIN_DIR, $env:PGBIN) |
        Where-Object { $_ -and (Test-Path (Join-Path $_ 'initdb.exe')) } | Select-Object -First 1
    if (-not $pgBin) {
        $onPath = Get-Command initdb.exe -ErrorAction SilentlyContinue
        if ($onPath) { $pgBin = Split-Path -Parent $onPath.Source }
    }
    if (-not $pgBin) {
        if ($env:CI) { Not-Ok 'the database swap' 'no PostgreSQL programs found' }
        else { Write-Output 'skip - the database swap: no PostgreSQL programs found' }
    }
    else {
        $env:PATH = "$pgBin;$env:PATH"
        $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
        $listener.Start(); $port = $listener.LocalEndpoint.Port; $listener.Stop()
        $cluster = Join-Path $tmp 'pg'

        function Invoke-Tool([string]$Exe, [string[]]$Arguments) {
            $previous = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            try {
                $said = @(& $Exe @Arguments 2>&1 | ForEach-Object { [string]$_ })
                if ($LASTEXITCODE -ne 0) { throw "$Exe failed: $($said -join ' ')" }
                return $said
            }
            finally { $ErrorActionPreference = $previous }
        }
        function Sql([string]$Database, [string]$Text) {
            return (Invoke-Tool 'psql.exe' @('-X', '-w', '-q', '-t', '-A', '-v', 'ON_ERROR_STOP=1', '-h', '127.0.0.1',
                    '-p', "$port", '-U', 'tc', '-d', $Database, '-c', $Text)) -join ','
        }

        # Stand-ins: the script finds these functions before the commands.
        # A file, because the functions run in the other script's scope.
        $callLog = Join-Path $tmp 'calls.log'
        function Get-Service {
            param($Name)
            $service = [pscustomobject]@{ Name = $Name; Status = 'Running' }
            $service | Add-Member -MemberType ScriptMethod -Name WaitForStatus -Value { } -PassThru
        }
        function Start-Service { param($Name) Add-Content -Path $callLog -Value "start-service $Name" }
        function Start-ScheduledTask { param($TaskName) Add-Content -Path $callLog -Value "start-task $TaskName" }
        function Get-NetTCPConnection { param($LocalPort, $State) [pscustomobject]@{ LocalPort = $LocalPort } }
        # The fake installers are not signed. The script is run from a copy of
        # its folder whose signature check says what this file holds.
        $answerFile = Join-Path $tmp 'answer.txt'
        Set-Content -Path $answerFile -Value 'OK' -Encoding ASCII
        $underTest = Join-Path $tmp 'under-test'
        New-Item -ItemType Directory -Path $underTest | Out-Null
        Copy-Item -LiteralPath $scriptPath -Destination $underTest
        Set-Content -Path (Join-Path $underTest 'check-signature.ps1') -Encoding ASCII -Value @(
            "`$answer = (Get-Content -LiteralPath '$answerFile' -Raw).Trim()"
            "if (`$answer -eq 'hang') { Start-Sleep -Seconds 120; `$answer = 'OK' }"
            '$answer')
        $versionFile = Join-Path $tmp 'version.txt'
        Set-Content -Path $versionFile -Value 'VERSION 0.1.15' -Encoding ASCII
        Set-Content -Path (Join-Path $underTest 'installer-version.ps1') -Encoding ASCII -Value @(
            "(Get-Content -LiteralPath '$versionFile' -Raw).Trim()")
        $underTest = Join-Path $underTest 'update-rollback.ps1'

        Set-Content -Path (Join-Path $installDir 'scripts\update-prep.ps1') -Encoding ASCII -Value @(
            'param([string]$InstallDir, [string]$Root)', 'exit 0')
        New-Item -ItemType Directory -Force (Join-Path $tmp 'config') | Out-Null
        Set-Content -Path (Join-Path $tmp 'config\hub.env') -Encoding ASCII -Value @(
            "DATABASE_URL=postgres://tc@127.0.0.1:$port/towncompute", 'BIND_ADDR=0.0.0.0:8090')

        Invoke-Tool 'initdb.exe' @('-D', $cluster, '-U', 'tc', '-A', 'trust', '-E', 'UTF8') | Out-Null
        # pg_ctl is not waited for with a pipe: the server would keep it open.
        Start-Process -FilePath (Join-Path $pgBin 'pg_ctl.exe') -WindowStyle Hidden -ArgumentList `
            "-D `"$cluster`" -o `"-p $port -h 127.0.0.1`" -l `"$tmp\pg.log`" start"
        try {
            $deadline = (Get-Date).AddSeconds(60)
            do {
                Start-Sleep -Seconds 1
                & (Join-Path $pgBin 'pg_isready.exe') -h 127.0.0.1 -p $port -q
            } while ($LASTEXITCODE -ne 0 -and (Get-Date) -lt $deadline)

            # The backup holds 'before'; the newer version then wrote 'after'.
            $dump = Join-Path $tmp 'before.dump'
            function Reset-Database {
                Sql 'postgres' 'DROP DATABASE IF EXISTS towncompute' | Out-Null
                Sql 'postgres' 'CREATE DATABASE towncompute' | Out-Null
                Sql 'towncompute' "CREATE TABLE marker (v text); INSERT INTO marker VALUES ('before')" | Out-Null
                Invoke-Tool 'pg_dump.exe' @('-w', '-Fc', '-f', $dump, '-h', '127.0.0.1', '-p', "$port",
                    '-U', 'tc', 'towncompute') | Out-Null
                Sql 'towncompute' "UPDATE marker SET v = 'after'" | Out-Null
            }
            function Databases {
                Sql 'postgres' "SELECT datname FROM pg_database WHERE datname LIKE 'towncompute%' ORDER BY 1"
            }
            function Invoke-Rollback([int]$InstallerCode, [string]$Backup, [string]$Sha256) {
                $fake = Join-Path $tmp "installer-$InstallerCode.cmd"
                Set-Content -Path $fake -Encoding ASCII -Value @('@echo off', "exit /b $InstallerCode")
                if (-not $Sha256) { $Sha256 = (Get-FileHash -LiteralPath $fake -Algorithm SHA256).Hash.ToLower() }
                & $underTest -InstallDir $installDir -InstallerPath $fake -BackupFile $Backup -Root $tmp `
                    -InstallerSha256 $Sha256 -PreviousVersion v0.1.15 -SignatureSeconds 8 | Out-Null
                return $LASTEXITCODE
            }
            function Check([string]$Label, $Expected, $Actual) {
                if ("$Expected" -ceq "$Actual") { Ok $Label }
                else { Not-Ok $Label "expected '$Expected', got '$Actual'" }
            }

            Reset-Database
            Check 'going back exits 0' 0 (Invoke-Rollback 0 $dump)
            Check 'the backup is in place' 'before' (Sql 'towncompute' 'SELECT v FROM marker')
            Check 'no other database stays' 'towncompute' (Databases)

            Reset-Database
            Check 'a failed installer exits 1' 1 (Invoke-Rollback 1 $dump)
            Check 'a failed installer puts the newer database back' 'after' (Sql 'towncompute' 'SELECT v FROM marker')
            Check 'a failed installer leaves no other database' 'towncompute' (Databases)
            Check 'the hub is started again' 'start-task TownComputeHub' (@(Get-Content -LiteralPath $callLog)[-1])

            # 9: the installer put the files in place, but its setup step failed.
            # The older version is installed, so the newer database must not
            # come back, and it is not deleted either.
            Reset-Database
            Check 'a failed setup step exits 0' 0 (Invoke-Rollback 9 $dump)
            Check 'a failed setup step keeps the backup in place' 'before' (Sql 'towncompute' 'SELECT v FROM marker')
            $names = Databases
            Check 'a failed setup step keeps the newer database' 'True' ($names -cmatch '\Atowncompute,towncompute_newer_[0-9]+\z')
            if ($names -cmatch '(towncompute_newer_[0-9]+)') { Sql 'postgres' "DROP DATABASE $($Matches[1])" | Out-Null }

            # The installer is checked right before it runs; a refused one is
            # not started and the hub comes back on the newer version.
            $unchecked = 'could not be checked'
            foreach ($case in @(
                    @{ label = 'a changed installer'; sha = ('0' * 64); answer = 'OK'; said = 'checksum' },
                    @{ label = 'an installer of another publisher'; sha = ''; answer = 'BAD signer'; said = 'publisher' },
                    @{ label = 'an unsigned installer'; sha = ''; answer = 'BAD status NotSigned'; said = 'publisher' },
                    @{ label = 'a signature Windows cannot work out'; sha = ''; answer = 'BAD status UnknownError'; said = $unchecked },
                    @{ label = 'a signature check that answers nothing'; sha = ''; answer = ''; said = $unchecked },
                    @{ label = 'a signature check that hangs'; sha = ''; answer = 'hang'; said = $unchecked },
                    @{ label = 'an installer of another version'; sha = ''; answer = 'OK'; version = 'VERSION 0.1.14'; said = 'not version' },
                    @{ label = 'an installer with no readable version'; sha = ''; answer = 'OK'; version = 'BAD no TownCompute payload'; said = 'not version' },
                    @{ label = 'a version check that cannot write'; sha = ''; answer = 'OK'; version = 'UNCHECKED the disk is full'; said = 'version could not be checked' })) {
                Set-Content -Path $versionFile -Encoding ASCII -Value $(if ($case.ContainsKey('version')) { $case.version } else { 'VERSION 0.1.15' })
                Reset-Database
                Set-Content -Path $callLog -Value 'nothing' -Encoding ASCII
                Set-Content -Path $answerFile -Value $case.answer -Encoding ASCII
                Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
                $clock = [Diagnostics.Stopwatch]::StartNew()
                # This one would exit 0 if it ran.
                Check "$($case.label) exits 1" 1 (Invoke-Rollback 0 $dump $case.sha)
                Check "$($case.label): no long wait" 'True' ($clock.Elapsed.TotalSeconds -lt 60)
                Check "$($case.label) leaves the newer database" 'after' (Sql 'towncompute' 'SELECT v FROM marker')
                Check "$($case.label): the hub is started again" 'start-task TownComputeHub' (@(Get-Content -LiteralPath $callLog)[-1])
                Check "$($case.label): the log says why" 'True' ((Get-Content -LiteralPath $log -Raw) -match $case.said)
            }
            Set-Content -Path $answerFile -Value 'OK' -Encoding ASCII
            Set-Content -Path $versionFile -Value 'VERSION 0.1.15' -Encoding ASCII

            # The real version check, on a released installer.
            if ($env:TC_RELEASED_INSTALLER) {
                $env:TOWNCOMPUTE_SIGNED_FILE = $env:TC_RELEASED_INSTALLER
                $versionScript = Join-Path (Split-Path -Parent $scriptPath) 'installer-version.ps1'
                Check 'the released installer holds its version' 'VERSION 0.1.15' (& $versionScript)
                # A second payload behind the signature, where the launcher would look.
                $padded = Join-Path $tmp 'padded.exe'
                Copy-Item -LiteralPath $env:TC_RELEASED_INSTALLER -Destination $padded
                $add = [IO.File]::Open($padded, 'Append')
                $bytes = [Text.Encoding]::ASCII.GetBytes('12345678TCSFX001')
                $add.Write($bytes, 0, $bytes.Length); $add.Close()
                $env:TOWNCOMPUTE_SIGNED_FILE = $padded
                Check 'bytes after the signature are refused' 'BAD bytes follow the signature' (& $versionScript)
                Remove-Item Env:TOWNCOMPUTE_SIGNED_FILE
            }

            # The real check, on files Windows can really judge.
            $checkScript = Join-Path (Split-Path -Parent $scriptPath) 'check-signature.ps1'
            Add-Type -TypeDefinition 'class P { static void Main() { } }' `
                -OutputType ConsoleApplication -OutputAssembly (Join-Path $tmp 'unsigned.exe')
            $env:TOWNCOMPUTE_SIGNED_FILE = Join-Path $tmp 'unsigned.exe'
            Check 'the check refuses an unsigned program' 'BAD status NotSigned' (& $checkScript)
            $env:TOWNCOMPUTE_SIGNED_FILE = $installer
            Check 'the check cannot judge a file that is no program' 'BAD status UnknownError' (& $checkScript)
            Remove-Item Env:TOWNCOMPUTE_SIGNED_FILE
            if ($env:TC_RELEASED_INSTALLER) {
                $env:TOWNCOMPUTE_SIGNED_FILE = $env:TC_RELEASED_INSTALLER
                Check 'the check accepts a released installer' 'OK' (& $checkScript)
                Remove-Item Env:TOWNCOMPUTE_SIGNED_FILE
            }

            Reset-Database
            $broken = Join-Path $tmp 'broken.dump'
            Set-Content -Path $broken -Value 'not a dump' -Encoding ASCII
            Check 'a broken backup exits 1' 1 (Invoke-Rollback 0 $broken)
            Check 'a broken backup changes nothing' 'after' (Sql 'towncompute' 'SELECT v FROM marker')
            Check 'a broken backup leaves no other database' 'towncompute' (Databases)
        }
        finally {
            $ErrorActionPreference = 'Continue'
            & (Join-Path $pgBin 'pg_ctl.exe') -D $cluster stop -m immediate | Out-Null
            $ErrorActionPreference = 'Stop'
        }
    }
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures -ne 0) {
    Write-Output "$failures test(s) failed"
    exit 1
}
Write-Output 'all update-rollback tests passed'
exit 0
