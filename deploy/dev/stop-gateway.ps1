# Stops the TownCompute gateway stack by PID file, after checking each PID's
# name and command line matches what this project started. Never touches any
# other Postgres/lucidd process.
#
# Give the same -Root and -PgData as for start-gateway.ps1. -PgBin names the
# folder that holds pg_ctl.exe when it is not on PATH or in a usual folder.
[CmdletBinding()]
param(
  [switch]$KeepPostgres,
  [string]$Root = (Join-Path $env:LOCALAPPDATA 'towncompute-dev'),
  [string]$PgBin,
  [string]$PgData
)
$ErrorActionPreference = 'Stop'
# A folder that ends in a backslash would break the quoting of the program
# arguments below. A drive root keeps one, followed by a dot.
function Remove-EndSlash([string]$Path) {
  $short = $Path.TrimEnd('\', '/')
  if ($short -match '^[A-Za-z]:$') { return "$short\." }
  return $short
}
$Root = Remove-EndSlash $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Root)
if (-not $PgData) { $PgData = Join-Path $Root 'pgdata' }
$PgData = Remove-EndSlash $PgData
$Run = Join-Path $Root 'run'

function Get-ProcInfo([int]$Id) {
  Get-CimInstance Win32_Process -Filter "ProcessId = $Id" -ErrorAction SilentlyContinue |
    Select-Object ProcessId, Name, CommandLine
}

# lucidd: verify identity, then Stop-Process by PID.
$name = 'lucidd'
$pidFile = Join-Path $Run "$name.pid"
if (-not (Test-Path $pidFile)) {
  Write-Output "${name}: no pid file"
} else {
  $procId = [int](Get-Content $pidFile | Select-Object -First 1)
  $info = Get-ProcInfo $procId
  if (-not $info) {
    Write-Output "${name}: PID $procId not running"
    Remove-Item $pidFile
  } elseif ($info.Name -ne 'lucidd.exe' -or $info.CommandLine -notmatch [regex]::Escape($Root)) {
    Write-Output "${name}: PID $procId is $($info.Name) / $($info.CommandLine); refusing to stop"
  } else {
    # lucidd's llama-cpp worker child inherits the 11435 listener; capture and
    # stop it too, or the port stays bound after lucidd exits.
    $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $procId" |
      Where-Object { $_.Name -eq 'llama-server.exe' })
    Stop-Process -Id $procId -Force
    foreach ($child in $children) {
      if (Get-Process -Id $child.ProcessId -ErrorAction SilentlyContinue) {
        Stop-Process -Id $child.ProcessId -Force
        Write-Output "${name}: stopped child llama-server PID $($child.ProcessId)"
      }
    }
    Remove-Item $pidFile
    Write-Output "${name}: stopped PID $procId ($($info.Name))"
  }
}

# Postgres: the postmaster PID comes from postmaster.pid; verify it is the
# postgres instance for $PgData, then shut it down cleanly.
if ($KeepPostgres) { Write-Output 'postgres: left running (-KeepPostgres)'; return }
$pgPidFile = Join-Path $Run 'postgres.pid'
$postmaster = Join-Path $PgData 'postmaster.pid'
if ((Test-Path $pgPidFile) -and (Test-Path $postmaster)) {
  $procId = [int](Get-Content $pgPidFile | Select-Object -First 1)
  $recorded = [int](Get-Content $postmaster | Select-Object -First 1)
  $info = Get-ProcInfo $procId
  # The server's own command line names its database. Both PID files can be left
  # over from a server that is gone, with the number now used by another one.
  $folder = ($PgData -replace '\\', '/').TrimEnd('/', '.')
  $ours = $info -and ($info.CommandLine -replace '\\', '/') -match
    ('-D\s*"?' + [regex]::Escape($folder) + '/?\.?("|\s|$)')
  if ($info -and $info.Name -eq 'postgres.exe' -and $procId -eq $recorded -and $ours) {
    if ($PgBin) {
      $pgCtl = Join-Path $PgBin 'pg_ctl.exe'
    } else {
      # The running server is this cluster's own, so pg_ctl sits beside it.
      $pgCtl = Join-Path (Split-Path (Get-Process -Id $procId).Path) 'pg_ctl.exe'
    }
    if (-not (Test-Path -LiteralPath $pgCtl)) {
      throw "pg_ctl.exe was not found at $pgCtl. Give the PostgreSQL bin folder with -PgBin."
    }
    & $pgCtl -D $PgData -m fast stop | Out-Null
    Write-Output "postgres: stopped PID $procId (pg_ctl -m fast)"
  } else {
    Write-Output "postgres: PID $procId is not this cluster's postmaster; refusing to stop"
  }
  Remove-Item $pgPidFile -ErrorAction SilentlyContinue
} else {
  Write-Output 'postgres: no pid file or cluster already stopped'
}
