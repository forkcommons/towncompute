# Starts the TownCompute gateway stack, all hidden, and records PIDs:
#   Postgres 127.0.0.1:5544 (data dir C:\dev\towncompute-pg\data)
#   lucidd   127.0.0.1:11435 (phi4-mini:latest, llama-cpp worker)
#   LiteLLM  127.0.0.1:4100  (config litellm.yaml, Postgres-backed)
# Idempotent: anything already listening on its port is left alone.
#
# -Root defaults to C:\dev\towncompute-gateway, the beside-the-repo copy the
# first developer setup used. Point it at a directory that holds .env,
# litellm.yaml and lucid\identity.key to run from anywhere else.
param([string]$Root = 'C:\dev\towncompute-gateway')
$ErrorActionPreference = 'Stop'
$Run = Join-Path $Root 'run'
$Log = 'C:\dev\phase-logs\s2gw'
$PGBin = 'C:\Users\scott\scoop\apps\postgresql\current\bin'
$PGData = 'C:\dev\towncompute-pg\data'
$LucidExe = 'C:\dev\phase-proof-wt\target\release\lucidd.exe'
$LiteLLMExe = 'C:\Users\scott\.local\bin\litellm.exe'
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

# --- LiteLLM Prisma prerequisites ---
# 1) prisma-client-py must be generated against LiteLLM's schema.
# 2) LiteLLM 1.112.1 imports `prisma.builder`, which prisma-client-py 0.13+
#    renamed to `_builder`; add a one-line shim if it is missing.
$ToolDir = Join-Path $env:APPDATA 'uv\tools\litellm'
$SitePackages = Join-Path $ToolDir 'Lib\site-packages'
if (-not (Test-Path (Join-Path $SitePackages 'prisma\client.py'))) {
  Push-Location (Join-Path $SitePackages 'litellm_proxy_extras')
  $env:PATH = (Join-Path $ToolDir 'Scripts') + ';' + $env:PATH
  & (Join-Path $ToolDir 'Scripts\python.exe') -m prisma generate --schema schema.prisma
  Pop-Location
}
$shim = Join-Path $SitePackages 'prisma\builder.py'
if (-not (Test-Path $shim)) {
  Set-Content -Path $shim -Value @(
    '# Compatibility shim for LiteLLM 1.112.1, which imports `prisma.builder.dumps`.',
    '# prisma-client-py 0.13.0 renamed the public `builder` module to `_builder`.',
    'from prisma._builder import *  # noqa: F401,F403',
    'from prisma._builder import dumps  # noqa: F401'
  )
}

# --- LiteLLM ---
if (Test-Listening 4100) {
  Write-Output 'litellm: already listening on 127.0.0.1:4100'
} else {
  # LiteLLM prints a Unicode banner; a redirected file defaults to cp1252 and crashes without this
  $env:PYTHONIOENCODING = 'utf-8'
  $env:PYTHONUTF8 = '1'
  $p = Start-Process -FilePath $LiteLLMExe -ArgumentList @(
    '--config', (Join-Path $Root 'litellm.yaml'), '--host', '127.0.0.1', '--port', '4100'
  ) -WindowStyle Hidden -PassThru `
    -RedirectStandardOutput (Join-Path $Log 'litellm.out') `
    -RedirectStandardError (Join-Path $Log 'litellm.err')
  Set-Content -Path (Join-Path $Run 'litellm.pid') -Value $p.Id
  $deadline = (Get-Date).AddSeconds(180)
  while (-not (Test-Listening 4100) -and -not $p.HasExited -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
  if (-not (Test-Listening 4100)) { throw "litellm did not open 4100; see $Log\litellm.out" }
  # The uv launcher runs the proxy as a child python.exe that owns the listener;
  # record that PID so stop-gateway.ps1 stops the process actually serving.
  $listener = (Get-NetTCPConnection -LocalPort 4100 -State Listen).OwningProcess
  Set-Content -Path (Join-Path $Run 'litellm.pid') -Value $listener
  Write-Output ("litellm: started launcher PID " + $p.Id + ", listener PID " + $listener + " on 127.0.0.1:4100")
}
