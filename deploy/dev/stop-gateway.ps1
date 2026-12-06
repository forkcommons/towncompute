# Stops the TownCompute gateway stack by PID file, after checking each PID's
# name and command line matches what this project started. Never touches any
# other Postgres/lucidd process.
param(
  [switch]$KeepPostgres,
  [string]$Root = 'C:\dev\towncompute-gateway'
)
$ErrorActionPreference = 'Stop'
$Run = Join-Path $Root 'run'
$PGBin = 'C:\Users\scott\scoop\apps\postgresql\current\bin'
$PGData = 'C:\dev\towncompute-pg\data'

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
      Where-Object { $_.Name -eq 'llama-server.exe' -and $_.CommandLine -match 'lucid-models' })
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
# postgres instance for C:\dev\towncompute-pg\data, then shut it down cleanly.
if ($KeepPostgres) { Write-Output 'postgres: left running (-KeepPostgres)'; return }
$pgPidFile = Join-Path $Run 'postgres.pid'
$postmaster = Join-Path $PGData 'postmaster.pid'
if ((Test-Path $pgPidFile) -and (Test-Path $postmaster)) {
  $procId = [int](Get-Content $pgPidFile | Select-Object -First 1)
  $recorded = [int](Get-Content $postmaster | Select-Object -First 1)
  $info = Get-ProcInfo $procId
  if ($info -and $info.Name -eq 'postgres.exe' -and $procId -eq $recorded) {
    & (Join-Path $PGBin 'pg_ctl.exe') -D $PGData -m fast stop | Out-Null
    Write-Output "postgres: stopped PID $procId (pg_ctl -m fast)"
  } else {
    Write-Output "postgres: PID $procId is not this cluster's postmaster; refusing to stop"
  }
  Remove-Item $pgPidFile -ErrorAction SilentlyContinue
} else {
  Write-Output 'postgres: no pid file or cluster already stopped'
}
