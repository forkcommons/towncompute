#Requires -Version 5.1
<#
.SYNOPSIS
  Lists (and with -Apply, drops) old per-test databases left by test runs.

.DESCRIPTION
  Only names that match ^towncompute_test_<pid>_<n>$ or
  ^towncompute_test_extras_<pid>_<n>$ exactly are considered.
  A database is skipped when its <pid> is a running process on this machine or
  when it has active connections in pg_stat_activity. The default is a dry run;
  -Apply drops the remaining ones one at a time with a pause between drops.

.PARAMETER Apply
  Actually drop the databases. Without it, only prints what would be dropped.

.PARAMETER DatabaseUrl
  Admin connection URL. Defaults to TEST_DATABASE_URL, then DATABASE_URL, from
  the repo root .env.

.PARAMETER PsqlPath
  psql.exe path. Defaults to C:\dev\tc-build\pgtest\pkg\bin\psql.exe.

.PARAMETER PauseSeconds
  Seconds to wait after each drop. Defaults to 2.
#>
[CmdletBinding()]
param(
    [switch]$Apply,
    [string]$DatabaseUrl,
    [string]$PsqlPath = 'C:\dev\tc-build\pgtest\pkg\bin\psql.exe',
    [int]$PauseSeconds = 2
)

$ErrorActionPreference = 'Stop'

$namePattern = '^towncompute_test(?:_extras)?_([0-9]+)_[0-9]+$'
$exactNamePattern = '^towncompute_test(?:_extras)?_[0-9]+_[0-9]+$'

function Read-EnvValue {
    param([string]$Key, [string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    foreach ($line in Get-Content -LiteralPath $Path) {
        if ($line -match "^\s*$([regex]::Escape($Key))\s*=\s*(.+?)\s*$") {
            return $Matches[1].Trim('"', "'")
        }
    }
    return $null
}

if (-not $DatabaseUrl) {
    $repoRoot = Split-Path -Parent $PSScriptRoot
    $envFile = Join-Path $repoRoot '.env'
    $DatabaseUrl = Read-EnvValue -Key 'TEST_DATABASE_URL' -Path $envFile
    if (-not $DatabaseUrl) { $DatabaseUrl = Read-EnvValue -Key 'DATABASE_URL' -Path $envFile }
}
if (-not $DatabaseUrl) {
    throw 'No admin database URL: pass -DatabaseUrl or set TEST_DATABASE_URL/DATABASE_URL in .env.'
}
if (-not (Test-Path -LiteralPath $PsqlPath)) {
    throw "psql not found at $PsqlPath (pass -PsqlPath)."
}

if ($DatabaseUrl -notmatch '^(?<scheme>postgres(?:ql)?)://(?<user>[^:@/]+):(?<pass>[^@]*)@(?<host>[^:/]+):(?<port>[0-9]+)/') {
    throw 'Could not parse the database URL (expected postgres://user:pass@host:port/db).'
}
$dbUser = $Matches['user']
$dbPass = $Matches['pass']
$dbHost = $Matches['host']
$dbPort = $Matches['port']

$previousPassword = $env:PGPASSWORD
$env:PGPASSWORD = $dbPass

function Invoke-Psql {
    param([string]$Sql)
    $output = & $PsqlPath -X -h $dbHost -p $dbPort -U $dbUser -d postgres -tA -v ON_ERROR_STOP=1 -c $Sql 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "psql failed: $output"
    }
    return $output
}

function Quote-Identifier {
    param([string]$Name)
    # Build the quoted identifier only from the query result, escaping quotes.
    return '"' + $Name.Replace('"', '""') + '"'
}

try {
    # Every candidate comes straight from the catalog query.
    $candidates = @(Invoke-Psql -Sql "SELECT datname FROM pg_database WHERE datname ~ '$namePattern' ORDER BY datname")
    $candidates = @($candidates | Where-Object { $_ })

    $connected = @{}
    foreach ($row in @(Invoke-Psql -Sql 'SELECT DISTINCT datname FROM pg_stat_activity WHERE datname IS NOT NULL')) {
        if ($row) { $connected[$row] = $true }
    }

    $toDrop = New-Object System.Collections.Generic.List[string]
    $skipped = 0

    foreach ($name in $candidates) {
        # Re-check the exact pattern; never drop anything else.
        if ($name -notmatch $exactNamePattern) { continue }
        $null = $name -match $namePattern
        $pidNumber = [int]$Matches[1]

        if (Get-Process -Id $pidNumber -ErrorAction SilentlyContinue) {
            Write-Output "SKIP $name (pid $pidNumber is running)"
            $skipped++
            continue
        }
        if ($connected.ContainsKey($name)) {
            Write-Output "SKIP $name (active connections)"
            $skipped++
            continue
        }
        $toDrop.Add($name)
    }

    if (-not $Apply) {
        foreach ($name in $toDrop) {
            Write-Output "WOULD DROP $name"
        }
        Write-Output "Dry run: would drop $($toDrop.Count) database(s); $skipped skipped. Re-run with -Apply to drop them."
        return
    }

    $dropped = 0
    foreach ($name in $toDrop) {
        $quoted = Quote-Identifier -Name $name
        try {
            $null = Invoke-Psql -Sql "DROP DATABASE IF EXISTS $quoted"
            Write-Output "DROPPED $name"
            $dropped++
        } catch {
            Write-Output "FAILED $name ($($_.Exception.Message))"
        }
        Start-Sleep -Seconds $PauseSeconds
    }
    Write-Output "Dropped $dropped database(s); $skipped skipped."
} finally {
    $env:PGPASSWORD = $previousPassword
}
