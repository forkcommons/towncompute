# Build the TownCompute Windows installer for the new design.
#
#   powershell -ExecutionPolicy Bypass -File deploy\windows\build.ps1
#
# Stages the hub in C:\dev\tc-build\win3\stage, builds the Rust service and the
# dashboard, copies lucidd with its llama.cpp runtime and the cached PostgreSQL
# binaries, compiles the C# launcher/uninstaller, compiles a no-loader Inno
# Setup installer and wraps it in the single-file launcher. Writes SHA256SUMS.
#
# No downloads: every input is already on this machine. Nothing is signed here;
# the coordinator signs the final installer.
#
# Flags:
#   -Fresh         rebuild the staged hub from scratch (deletes the stage)
#   -SkipService   reuse the staged service exe
#   -SkipDashboard reuse the staged dashboard

param(
    [switch]$Fresh,
    [switch]$SkipService,
    [switch]$SkipDashboard
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$BuildRoot = if ($env:TC_BUILD) { $env:TC_BUILD } else { 'C:\dev\tc-build\win3' }
$CacheDir = 'C:\dev\tc-build\cache'
$Stage = Join-Path $BuildRoot 'stage'
$OutDir = Join-Path $BuildRoot 'out'
$Work = Join-Path $BuildRoot 'work'
$TargetDir = Join-Path $BuildRoot 'target'
$Version = '0.1.0'
$InstallerName = "TownCompute-Setup-$Version-unsigned"

New-Item -ItemType Directory -Force $OutDir, $Work, $TargetDir | Out-Null
if ($Fresh -and (Test-Path $Stage)) { Remove-Item -Path $Stage -Recurse -Force }
New-Item -ItemType Directory -Force $Stage | Out-Null

# --- Inputs (all local; no downloads) --------------------------------------
$PostgresZip = Join-Path $CacheDir 'postgresql-17.6-1-windows-x64-binaries.zip'
$PostgresSha = 'd378882abd001a186735acd6f6ba716bca6ccd192e800412d4fd15ed25376b3e'
$LuciddExe = 'C:\dev\phase-proof-wt\target\release\lucidd.exe'
$RuntimeDir = 'C:\dev\lucid-runtime'

foreach ($required in @($PostgresZip, $LuciddExe)) {
    if (-not (Test-Path $required)) { throw "missing required input $required" }
}
if (-not (Test-Path $RuntimeDir)) { throw "missing llama.cpp runtime folder $RuntimeDir" }
$actual = (Get-FileHash $PostgresZip -Algorithm SHA256).Hash.ToLower()
if ($actual -ne $PostgresSha) { throw "SHA256 mismatch for PostgreSQL zip: $actual" }

function Invoke-Tar([string]$Archive, [string]$Destination) {
    New-Item -ItemType Directory -Force $Destination | Out-Null
    & (Join-Path $env:SystemRoot 'System32\tar.exe') -xf $Archive -C $Destination
    if ($LASTEXITCODE -ne 0) { throw "tar failed for $Archive" }
}

# --- PostgreSQL -------------------------------------------------------------
if (-not (Test-Path (Join-Path $Stage 'postgres\bin\postgres.exe'))) {
    $tmp = Join-Path $Work 'postgres'
    if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
    Invoke-Tar $PostgresZip $tmp
    Move-Item (Join-Path $tmp 'pgsql') (Join-Path $Stage 'postgres')
    Remove-Item $tmp -Recurse -Force
}
# Ship the server tools, not the bundled GUI, docs, headers or Stack Builder.
foreach ($junk in 'pgAdmin 4', 'StackBuilder', 'doc', 'include') {
    $path = Join-Path $Stage "postgres\$junk"
    if (Test-Path $path) { Remove-Item $path -Recurse -Force }
}

# PL/Python is an optional PostgreSQL extension that needs an external Python
# installation; the hub never uses it. Remove its wrapper, control files and
# messages so the shipped folder has no Python-named files.
Get-ChildItem (Join-Path $Stage 'postgres') -Recurse -File |
    Where-Object { $_.Name -like '*plpython*' } | Remove-Item -Force
# Import libraries are for building extensions, not for running the server.
Get-ChildItem (Join-Path $Stage 'postgres\lib') -Recurse -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Extension -in '.lib', '.a', '.exp' } | Remove-Item -Force

# The EDB binaries need the Microsoft Visual C++ runtime, which a clean Windows
# machine may not have. The runtime is redistributable; ship it beside them.
$RuntimeDlls = @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll',
    'msvcp140_1.dll', 'msvcp140_2.dll', 'msvcp140_atomic_wait.dll',
    'msvcp140_codecvt_ids.dll', 'concrt140.dll')
$PgBinDir = Join-Path $Stage 'postgres\bin'
foreach ($dll in $RuntimeDlls) {
    $source = Join-Path $env:SystemRoot "System32\$dll"
    if (Test-Path $source) { Copy-Item $source (Join-Path $PgBinDir $dll) -Force }
}

# --- LUCID and its llama.cpp runtime ---------------------------------------
$LucidOut = Join-Path $Stage 'lucid'
New-Item -ItemType Directory -Force (Join-Path $LucidOut 'runtime') | Out-Null
Copy-Item $LuciddExe (Join-Path $LucidOut 'lucidd.exe') -Force
Copy-Item (Join-Path $RuntimeDir '*') (Join-Path $LucidOut 'runtime') -Recurse -Force

# --- Service ----------------------------------------------------------------
$ServiceOut = Join-Path $Stage 'service'
New-Item -ItemType Directory -Force $ServiceOut | Out-Null
if (-not $SkipService) {
    Write-Host 'building the service (release)'
    $cargo = (Get-Command cargo.exe -ErrorAction Stop).Source
    # Never Start-Process -Wait: cargo leaves helper processes that hold the
    # wait handle. A .NET process waits only for cargo itself and, unlike
    # Start-Process -PassThru here, reports its exit code.
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $cargo
    $psi.Arguments = 'build --release --manifest-path "' +
        (Join-Path $RepoRoot 'service\Cargo.toml') + '" --target-dir "' + $TargetDir + '"'
    $psi.UseShellExecute = $false
    $psi.WorkingDirectory = $RepoRoot
    $proc = [System.Diagnostics.Process]::Start($psi)
    $proc.WaitForExit()
    if ($proc.ExitCode -ne 0) { throw "cargo build failed with exit code $($proc.ExitCode)" }
    Copy-Item (Join-Path $TargetDir 'release\towncompute-service.exe') $ServiceOut -Force
}

# --- Dashboard --------------------------------------------------------------
if (-not $SkipDashboard) {
    Write-Host 'building the dashboard'
    # pnpm writes Vite's chunk-size warning to stderr. With
    # $ErrorActionPreference = 'Stop' Windows PowerShell treats any native
    # stderr as a terminating NativeCommandError even though pnpm exits 0, so
    # run the two pnpm commands with the preference lowered and check the exit
    # code ourselves.
    $strict = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & pnpm --dir (Join-Path $RepoRoot 'dashboard') install --frozen-lockfile
        $installCode = $LASTEXITCODE
        if ($installCode -eq 0) {
            & pnpm --dir (Join-Path $RepoRoot 'dashboard') build
            $buildCode = $LASTEXITCODE
        } else { $buildCode = -1 }
    }
    finally { $ErrorActionPreference = $strict }
    if ($installCode -ne 0) { throw 'pnpm install failed' }
    if ($buildCode -ne 0) { throw 'pnpm build failed' }
    $dist = Join-Path $RepoRoot 'dashboard\dist'
    $target = Join-Path $Stage 'dashboard'
    if (Test-Path $target) { Remove-Item $target -Recurse -Force }
    Copy-Item $dist $target -Recurse -Force
}

# --- Installer scripts ------------------------------------------------------
$ScriptsOut = Join-Path $Stage 'scripts'
if (Test-Path $ScriptsOut) { Remove-Item $ScriptsOut -Recurse -Force }
New-Item -ItemType Directory -Force $ScriptsOut | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'scripts\*') $ScriptsOut -Force

# --- Licenses ---------------------------------------------------------------
$LicOut = Join-Path $Stage 'licenses'
New-Item -ItemType Directory -Force $LicOut | Out-Null
Copy-Item (Join-Path $RepoRoot 'LICENSE') $LicOut -Force
Copy-Item (Join-Path $RepoRoot 'NOTICE') $LicOut -Force
Copy-Item (Join-Path $RuntimeDir 'LICENSE-LLVM-OpenMP') (Join-Path $LicOut 'LICENSE-LLVM-OpenMP.txt') -Force -ErrorAction SilentlyContinue
Copy-Item (Join-Path $PSScriptRoot 'licenses\*') $LicOut -Force

# --- C# launcher and uninstaller -------------------------------------------
$Csc = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path $Csc)) { throw "csc.exe not found at $Csc" }
$LauncherDir = Join-Path $PSScriptRoot 'launcher'
$LauncherExe = Join-Path $Work 'launcher.exe'
$UninstallerExe = Join-Path $Work 'tc-uninstall.exe'
& $Csc /nologo /target:winexe /platform:anycpu `
    "/win32manifest:$LauncherDir\launcher.manifest" `
    /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll `
    "/out:$LauncherExe" "$LauncherDir\launcher.cs"
if ($LASTEXITCODE -ne 0) { throw 'launcher compile failed' }
& $Csc /nologo /target:winexe /platform:anycpu `
    "/win32manifest:$LauncherDir\uninstaller.manifest" `
    /r:System.Windows.Forms.dll /r:System.Drawing.dll `
    "/out:$UninstallerExe" "$LauncherDir\uninstaller.cs"
if ($LASTEXITCODE -ne 0) { throw 'uninstaller compile failed' }

# --- Inner no-loader installer ---------------------------------------------
$Iscc = (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source
if (-not $Iscc) {
    $Iscc = Join-Path 'C:\dev\tc-build\inno6' 'ISCC.exe'
}
if (-not (Test-Path $Iscc)) { throw 'iscc.exe not found; install Inno Setup' }
$InnerBase = 'TownCompute-Setup-inner'
$InnerExe = Join-Path $OutDir "$InnerBase.exe"
Remove-Item $InnerExe -Force -ErrorAction SilentlyContinue
Get-ChildItem $OutDir -Filter "$InnerBase-*.bin" -ErrorAction SilentlyContinue | Remove-Item -Force
Write-Host 'compiling the inner installer'
& $Iscc "/DStagingDir=$Stage" "/DOutDir=$OutDir" "/DAppVersion=$Version" "/DOutputBase=$InnerBase" `
    (Join-Path $PSScriptRoot 'towncompute.iss')
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup compile failed' }
if (-not (Test-Path $InnerExe)) { throw "inner installer not found at $InnerExe" }

# --- Payload and single-file launcher --------------------------------------
$PayloadDir = Join-Path $Work 'payload'
if (Test-Path $PayloadDir) { Remove-Item $PayloadDir -Recurse -Force }
New-Item -ItemType Directory -Force $PayloadDir | Out-Null
Copy-Item $InnerExe $PayloadDir -Force
Get-ChildItem $OutDir -Filter "$InnerBase-*.bin" | Copy-Item -Destination $PayloadDir -Force
Copy-Item $UninstallerExe $PayloadDir -Force

$SevenZip = (Get-Command 7z.exe -ErrorAction SilentlyContinue).Source
if (-not $SevenZip) { throw '7z.exe not found; install 7-Zip' }
$PayloadZip = Join-Path $Work 'payload.zip'
Remove-Item $PayloadZip -Force -ErrorAction SilentlyContinue
& $SevenZip a -tzip -mx=0 $PayloadZip (Join-Path $PayloadDir '*') | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'payload archive failed' }

$Installer = Join-Path $OutDir "$InstallerName.exe"
Remove-Item $Installer -Force -ErrorAction SilentlyContinue
$tail = [BitConverter]::GetBytes([Int64](Get-Item $PayloadZip).Length) + [Text.Encoding]::ASCII.GetBytes('TCSFX001')
$outStream = [IO.File]::Create($Installer)
$launcherStream = [IO.File]::OpenRead($LauncherExe)
$payloadStream = [IO.File]::OpenRead($PayloadZip)
$launcherStream.CopyTo($outStream)
$payloadStream.CopyTo($outStream)
$outStream.Write($tail, 0, $tail.Length)
$outStream.Close(); $launcherStream.Close(); $payloadStream.Close()

# Checksums come from the file as built (the coordinator signs afterwards and
# publishes checksums for the signed file).
$hash = (Get-FileHash $Installer -Algorithm SHA256).Hash.ToLower()
Set-Content -Path (Join-Path $OutDir 'SHA256SUMS') -Value "$hash  $InstallerName.exe" -Encoding ASCII
Write-Host "installer: $Installer"
Write-Host "sha256:    $hash"
