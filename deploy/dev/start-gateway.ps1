# Starts the TownCompute gateway stack, all hidden, and records PIDs:
#   Postgres 127.0.0.1:5544 (data dir C:\dev\towncompute-pg\data)
#   lucidd   127.0.0.1:11435 (phi4-mini:latest, llama-cpp worker)
# Idempotent: anything already listening on its port is left alone.
#
# -Root defaults to C:\dev\towncompute-gateway, the beside-the-repo copy the
# first developer setup used. Point it at a directory that holds .env and
# lucid\identity.key to run from anywhere else.
param([string]$Root = 'C:\dev\towncompute-gateway')
$ErrorActionPreference = 'Stop'
$Run = Join-Path $Root 'run'
$Log = 'C:\dev\phase-logs\s2gw'
$PGBin = 'C:\Users\scott\scoop\apps\postgresql\current\bin'
$PGData = 'C:\dev\towncompute-pg\data'
$LucidExe = 'C:\dev\phase-proof-wt\target\release\lucidd.exe'
New-Item -ItemType Directory -Force $Run, $Log | Out-Null

Get-Content (Join-Path $Root '.env') | ForEach-Object {
  if ($_ -match '^([A-Z0-9_]+)=(.*)$') { Set-Item -Path ('env:' + $Matches[1]) -Value $Matches[2] }
}

function Test-Listening([int]$Port) {
  return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

# --- Postgres ---
if (Test-Listening 5544) {
  Write-Output 'postgres: already listening on 127.0.0.1:5544'
} else {
  $p = Start-Process -FilePath (Join-Path $PGBin 'pg_ctl.exe') `
    -ArgumentList '-D', $PGData, '-l', (Join-Path $Log 'pg.log'), 'start' `
    -WindowStyle Hidden -PassThru
  $p.WaitForExit()
  if ($p.ExitCode -ne 0) { throw "pg_ctl start failed (exit $($p.ExitCode)); see $Log\pg.log" }
  $deadline = (Get-Date).AddSeconds(60)
  while (-not (Test-Listening 5544) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
  Write-Output 'postgres: started on 127.0.0.1:5544'
}
Set-Content -Path (Join-Path $Run 'postgres.pid') -Value (Get-Content (Join-Path $PGData 'postmaster.pid'))[0]

# --- lucidd (standalone, localhost only, no peer listeners beyond loopback) ---
if (Test-Listening 11435) {
  Write-Output 'lucidd: already listening on 127.0.0.1:11435'
} else {
  $env:LUCIDD_PORT = '11435'
  $p = Start-Process -FilePath $LucidExe -ArgumentList @(
    '--mode', 'worker', '--worker', 'llama-cpp',
    '--identity-path', (Join-Path $Root 'lucid\identity.key'),
    '--llama-server-binary', 'C:\dev\lucid-runtime\llama-server.exe',
    '--model-dir', 'C:\dev\lucid-models',
    '--listen-address', '/ip4/127.0.0.1/tcp/4002',
    '--no-default-bootstrap'
  ) -WindowStyle Hidden -PassThru `
    -RedirectStandardOutput (Join-Path $Log 'lucidd.out') `
    -RedirectStandardError (Join-Path $Log 'lucidd.err')
  Set-Content -Path (Join-Path $Run 'lucidd.pid') -Value $p.Id
  $deadline = (Get-Date).AddSeconds(120)
  while (-not (Test-Listening 11435) -and -not $p.HasExited -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
  if (-not (Test-Listening 11435)) { throw "lucidd did not open 11435; see $Log\lucidd.err" }
  Write-Output ("lucidd: started PID " + $p.Id + " on 127.0.0.1:11435")
}
