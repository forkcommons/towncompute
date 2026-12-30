# Starts the TownCompute developer stack, all hidden, and records PIDs:
#   Postgres 127.0.0.1:5544
#   lucidd   127.0.0.1:11435 (llama-cpp worker), peer port 4002
# -PgPort, -LucidPort and -P2pPort choose other ports, for example when an
# installed TownCompute already uses these.
# Idempotent: anything already listening on its port is left alone.
#
# Tools are looked for on PATH and in the usual install folders. Name one
# yourself when it is somewhere else:
#   -PgBin        folder that holds pg_ctl.exe
#   -Lucidd       path to lucidd.exe
#   -LlamaServer  path to llama-server.exe
#
# -Root holds the database (pgdata), models, logs, PID files and LUCID's
# identity key. It defaults to %LOCALAPPDATA%\towncompute-dev.
[CmdletBinding()]
param(
  [string]$Root = (Join-Path $env:LOCALAPPDATA 'towncompute-dev'),
  [string]$PgBin,
  [string]$PgData,
  [string]$Lucidd,
  [string]$LlamaServer,
  [string]$ModelDir,
  [int]$PgPort = 5544,
  [int]$LucidPort = 11435,
  [int]$P2pPort = 4002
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
if (-not $ModelDir) { $ModelDir = Join-Path $Root 'models' }
$PgData = Remove-EndSlash $PgData
$ModelDir = Remove-EndSlash $ModelDir
$Run = Join-Path $Root 'run'
$Log = Join-Path $Root 'logs'

function Test-Listening([int]$Port) {
  return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

# The path the caller gave, else the program on PATH, else the newest match of
# the usual install folders. Stops with a plain message when there is none.
function Find-Tool([string]$Exe, [string]$Given, [string[]]$Usual, [string]$Hint) {
  if ($Given) {
    if (-not (Test-Path -LiteralPath $Given -PathType Leaf)) { throw "$Exe is not at $Given. $Hint" }
    return (Resolve-Path -LiteralPath $Given).Path
  }
  $onPath = Get-Command $Exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($onPath) { return $onPath.Source }
  $found = Get-Item -Path $Usual -ErrorAction SilentlyContinue |
    Sort-Object { [regex]::Replace($_.FullName, '\d+', { $args[0].Value.PadLeft(6, '0') }) } -Descending |
    Select-Object -First 1
  if ($found) { return $found.FullName }
  throw "$Exe was not found on PATH or in the usual folders. $Hint"
}

# Look for everything before anything is started.
$needPostgres = -not (Test-Listening $PgPort)
$needLucidd = -not (Test-Listening $LucidPort)
if ($needPostgres) {
  $given = if ($PgBin) { Join-Path $PgBin 'pg_ctl.exe' }
  $pgCtl = Find-Tool 'pg_ctl.exe' $given @(
    "$env:ProgramFiles\PostgreSQL\*\bin\pg_ctl.exe",
    "$env:USERPROFILE\scoop\apps\postgresql\current\bin\pg_ctl.exe"
  ) 'Install PostgreSQL, or give its bin folder with -PgBin.'
  if (-not (Test-Path -LiteralPath (Join-Path $PgData 'PG_VERSION'))) {
    throw "There is no database in $PgData. Make it once with: & `"$(Join-Path (Split-Path $pgCtl) 'initdb.exe')`" -D `"$PgData`" -U postgres --auth=scram-sha-256 -W"
  }
}
if ($needLucidd) {
  $LucidExe = Find-Tool 'lucidd.exe' $Lucidd @(
    "$env:ProgramFiles\TownCompute\lucid\lucidd.exe"
  ) 'Install or build LUCID, or give the file with -Lucidd.'
  $llama = Find-Tool 'llama-server.exe' $LlamaServer @(
    (Join-Path (Split-Path $LucidExe) 'runtime\llama-server.exe'),
    "$env:ProgramFiles\TownCompute\lucid\runtime\llama-server.exe"
  ) 'Install llama.cpp, or give the file with -LlamaServer.'
}

New-Item -ItemType Directory -Force $Run, $Log, $ModelDir, (Join-Path $Root 'lucid') | Out-Null

# --- Postgres ---
if (-not $needPostgres) {
  Write-Output "postgres: already listening on 127.0.0.1:$PgPort"
} else {
  $p = Start-Process -FilePath $pgCtl `
    -ArgumentList '-D', "`"$PgData`"", '-l', "`"$(Join-Path $Log 'pg.log')`"", '-o', "`"-p $PgPort`"", 'start' `
    -WindowStyle Hidden -PassThru
  $p.WaitForExit()
  if ($p.ExitCode -ne 0) { throw "pg_ctl start failed (exit $($p.ExitCode)); see $Log\pg.log" }
  $deadline = (Get-Date).AddSeconds(60)
  while (-not (Test-Listening $PgPort) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
  # Recorded only when this script started the server: the stop script stops
  # what is recorded here.
  $postmaster = Join-Path $PgData 'postmaster.pid'
  if (Test-Path -LiteralPath $postmaster) {
    Set-Content -Path (Join-Path $Run 'postgres.pid') -Value (Get-Content -LiteralPath $postmaster)[0]
  }
  if (-not (Test-Listening $PgPort)) {
    throw "postgres did not open port $PgPort; see $(Join-Path $Log 'pg.log')"
  }
  Write-Output "postgres: started on 127.0.0.1:$PgPort"
}

# --- lucidd (standalone, localhost only, no peer listeners beyond loopback) ---
if (-not $needLucidd) {
  Write-Output "lucidd: already listening on 127.0.0.1:$LucidPort"
} else {
  $env:LUCIDD_PORT = "$LucidPort"
  $p = Start-Process -FilePath $LucidExe -ArgumentList @(
    '--mode', 'worker', '--worker', 'llama-cpp',
    '--identity-path', "`"$(Join-Path $Root 'lucid\identity.key')`"",
    '--llama-server-binary', "`"$llama`"",
    '--model-dir', "`"$ModelDir`"",
    '--listen-address', "/ip4/127.0.0.1/tcp/$P2pPort",
    '--no-default-bootstrap'
  ) -WindowStyle Hidden -PassThru `
    -RedirectStandardOutput (Join-Path $Log 'lucidd.out') `
    -RedirectStandardError (Join-Path $Log 'lucidd.err')
  Set-Content -Path (Join-Path $Run 'lucidd.pid') -Value $p.Id
  $deadline = (Get-Date).AddSeconds(120)
  while (-not (Test-Listening $LucidPort) -and -not $p.HasExited -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
  if (-not (Test-Listening $LucidPort)) { throw "lucidd did not open $LucidPort; see $Log\lucidd.err" }
  Write-Output ("lucidd: started PID " + $p.Id + " on 127.0.0.1:$LucidPort")
}
