# Build the TownCompute Windows installer for the new design.
#
#   powershell -ExecutionPolicy Bypass -File deploy\windows\build.ps1
#
# Stages the hub in C:\dev\tc-build\win3\stage, builds the Rust service and the
# dashboard, copies lucidd with its llama.cpp runtime and the cached PostgreSQL
# binaries, compiles the C# launcher/uninstaller, compiles a no-loader Inno
# Setup installer and wraps it in the single-file launcher. Writes SHA256SUMS.
#
# It downloads the pinned third-party release (LUCID + llama.cpp) named in
# deploy\third-party.lock and SearXNG with its CPython, all cached in
# C:\dev\tc-build\cache and checked by SHA-256 before use. For the licence texts
# it also fetches the pinned LUCID source once into target\lucid-source (or
# takes a checkout with -LucidSource) and any Rust crate cargo does not have
# yet. PostgreSQL is local. Nothing is signed here;
# the coordinator signs the final installer.
#
# Needs Visual Studio or its Build Tools (the C++ runtime DLLs come from their
# redist folder), and node, git and pnpm for the licence texts.
#
# Flags:
#   -Fresh         rebuild the staged hub from scratch (deletes the stage)
#   -SkipService   reuse the staged service exe
#   -SkipDashboard reuse the staged dashboard
#   -LucidSource   a clean checkout of the pinned LUCID source commit

param(
    [switch]$Fresh,
    [switch]$SkipService,
    [switch]$SkipDashboard,
    [string]$LucidSource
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
$Version = '0.2.0'
$InstallerName = "TownCompute-Setup-$Version-unsigned"

New-Item -ItemType Directory -Force $OutDir, $Work, $TargetDir | Out-Null
if ($Fresh -and (Test-Path $Stage)) { Remove-Item -Path $Stage -Recurse -Force }
New-Item -ItemType Directory -Force $Stage | Out-Null

# --- Inputs -----------------------------------------------------------------
$PostgresZip = Join-Path $CacheDir 'postgresql-17.6-1-windows-x64-binaries.zip'
$PostgresUrl = 'https://get.enterprisedb.com/postgresql/postgresql-17.6-1-windows-x64-binaries.zip'
$PostgresSha = 'd378882abd001a186735acd6f6ba716bca6ccd192e800412d4fd15ed25376b3e'

if (Test-Path $PostgresZip) {
    $actual = (Get-FileHash $PostgresZip -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $PostgresSha) {
        Write-Host "cached $PostgresZip has the wrong sha256; downloading it again"
        Remove-Item $PostgresZip -Force
    }
}
if (-not (Test-Path $PostgresZip)) {
    Write-Host "downloading $PostgresUrl"
    New-Item -ItemType Directory -Force $CacheDir | Out-Null
    $part = "$PostgresZip.part"
    if (Test-Path $part) { Remove-Item $part -Force }
    Invoke-WebRequest -Uri $PostgresUrl -OutFile $part -UseBasicParsing
    $actual = (Get-FileHash $part -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $PostgresSha) {
        Remove-Item $part -Force
        throw "SHA256 mismatch for PostgreSQL zip: $actual"
    }
    Move-Item -Path $part -Destination $PostgresZip -Force
}

# --- Pinned third-party release (LUCID + llama.cpp) ------------------------
# One release for every installer. Values come from deploy\third-party.lock.
$LockPath = Join-Path $RepoRoot 'deploy\third-party.lock'
if (-not (Test-Path $LockPath)) { throw "missing $LockPath" }
$LockText = Get-Content -Raw -LiteralPath $LockPath

function Get-LockScalar([string]$Key) {
    $pattern = '(?m)^\s*' + [regex]::Escape($Key) + '\s*=\s*"([^"]+)"'
    $m = [regex]::Match($LockText, $pattern)
    if (-not $m.Success) { throw "deploy\third-party.lock has no $Key" }
    return $m.Groups[1].Value
}

function Get-LockArchive([string]$System) {
    $blocks = [regex]::Matches($LockText, '(?ms)^\[\[archive\]\]\s*(.*?)(?=^\[\[|\z)')
    foreach ($block in $blocks) {
        $body = $block.Groups[1].Value
        $sys = [regex]::Match($body, '(?m)^\s*system\s*=\s*"([^"]+)"')
        if (-not $sys.Success -or $sys.Groups[1].Value -ne $System) { continue }
        $file = [regex]::Match($body, '(?m)^\s*file\s*=\s*"([^"]+)"')
        $sha = [regex]::Match($body, '(?m)^\s*sha256\s*=\s*"([^"]+)"')
        if (-not $file.Success -or -not $sha.Success) {
            throw "deploy\third-party.lock archive for $System is incomplete"
        }
        return [pscustomobject]@{ File = $file.Groups[1].Value; Sha256 = $sha.Groups[1].Value }
    }
    throw "deploy\third-party.lock has no archive for $System"
}

$DepsRepo = Get-LockScalar 'repo'
$DepsTag = Get-LockScalar 'tag'
$Deps = Get-LockArchive 'windows-x64'
if ($Deps.Sha256 -notmatch '^[0-9a-fA-F]{64}$') {
    throw ("deploy\third-party.lock sha256 for " + $Deps.File + " is '" + $Deps.Sha256 +
        "'; fill it from the release SHA256SUMS after the deps-* release exists")
}

$DepsZip = Join-Path $CacheDir $Deps.File
$WantSha = $Deps.Sha256.ToLower()
if (Test-Path $DepsZip) {
    $CachedSha = (Get-FileHash $DepsZip -Algorithm SHA256).Hash.ToLower()
    if ($CachedSha -ne $WantSha) {
        Write-Host "cached $DepsZip has the wrong sha256; downloading it again"
        Remove-Item $DepsZip -Force
    }
}
if (-not (Test-Path $DepsZip)) {
    $DepsUrl = "$DepsRepo/releases/download/$DepsTag/$($Deps.File)"
    Write-Host "downloading $DepsUrl"
    New-Item -ItemType Directory -Force $CacheDir | Out-Null
    $part = "$DepsZip.part"
    if (Test-Path $part) { Remove-Item $part -Force }
    Invoke-WebRequest -Uri $DepsUrl -OutFile $part -UseBasicParsing
    $GotSha = (Get-FileHash $part -Algorithm SHA256).Hash.ToLower()
    if ($GotSha -ne $WantSha) {
        Remove-Item $part -Force
        throw "SHA256 mismatch for $($Deps.File): got $GotSha, expected $WantSha"
    }
    Move-Item -Path $part -Destination $DepsZip -Force
}

$DepsDir = Join-Path $Work 'third-party'
if (Test-Path $DepsDir) { Remove-Item $DepsDir -Recurse -Force }
New-Item -ItemType Directory -Force $DepsDir | Out-Null
Expand-Archive -LiteralPath $DepsZip -DestinationPath $DepsDir -Force
$LuciddExe = Join-Path $DepsDir 'lucidd.exe'
$RuntimeDir = Join-Path $DepsDir 'runtime'
if (-not (Test-Path $LuciddExe)) { throw "lucidd.exe not found in $($Deps.File)" }
if (-not (Test-Path $RuntimeDir)) { throw "runtime folder not found in $($Deps.File)" }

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

# EnterpriseDB also puts Stack Builder into bin. Its wxWidgets DLLs and
# libcurl.dll are used by nothing else we ship (checked with dumpbin
# /dependents), so they go with it.
Get-ChildItem (Join-Path $Stage 'postgres\bin') -File |
    Where-Object { $_.Name -in 'stackbuilder.exe', 'libcurl.dll' -or $_.Name -like 'wx*.dll' } |
    Remove-Item -Force

# PL/Python is an optional PostgreSQL extension that needs an external Python
# installation; the hub never uses it. Remove its wrapper, control files and
# messages so the shipped folder has no Python-named files.
Get-ChildItem (Join-Path $Stage 'postgres') -Recurse -File |
    Where-Object { $_.Name -like '*plpython*' } | Remove-Item -Force
# Import libraries are for building extensions, not for running the server.
Get-ChildItem (Join-Path $Stage 'postgres\lib') -Recurse -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Extension -in '.lib', '.a', '.exp' } | Remove-Item -Force

# The EDB binaries need the Microsoft Visual C++ runtime, which a clean Windows
# machine may not have. The runtime is redistributable; ship it beside them,
# from Visual Studio's redist folder (not from this computer's System32).
$RuntimeDlls = @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll',
    'msvcp140_1.dll', 'msvcp140_2.dll', 'msvcp140_atomic_wait.dll',
    'msvcp140_codecvt_ids.dll', 'concrt140.dll')
$PgBinDir = Join-Path $Stage 'postgres\bin'
$VsWhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path $VsWhere)) { throw 'vswhere.exe not found; install the Visual Studio C++ tools' }
$Crt = @(& $VsWhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
        -find 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\vcruntime140.dll' | Sort-Object)
if ($Crt.Count -eq 0) { throw 'the Visual C++ redist folder was not found; install the Visual Studio C++ tools' }
$CrtDir = Split-Path -Parent $Crt[-1]
foreach ($dll in $RuntimeDlls) {
    Copy-Item (Join-Path $CrtDir $dll) (Join-Path $PgBinDir $dll) -Force
}

# --- SearXNG with its own Python -------------------------------------------
# The hub runs a private SearXNG on 127.0.0.1 for the chat's web search. Public
# instances refuse automated queries, so the installer carries its own server
# and its own CPython. Both inputs are pinned by SHA-256 and cached beside the
# PostgreSQL and LUCID downloads, like every other third-party input.
$PythonTag = '20261208'
$PythonArchive = 'cpython-3.12.16+20261208-x86_64-pc-windows-msvc-install_only.tar.gz'
$PythonSha = 'a5cba4b190026e24b39c7c86393158f3efb13650ae082620470fdc8cdab7bd74'
$PythonUrl = "https://github.com/astral-sh/python-build-standalone/releases/download/$PythonTag/" +
    [Uri]::EscapeDataString($PythonArchive)
$SearxCommit = '41017942909eb759cf3f0ed820d7b8001582ef0a'
$SearxArchive = "searxng-$SearxCommit.tar.gz"
$SearxSha = '326f52e4cf86b60771c19d005a0e9b8ed921be3d62e472942259eb852edc86c3'
$SearxUrl = "https://github.com/searxng/searxng/archive/$SearxCommit.tar.gz"
# Settings template, Windows-only pwd patch and per-platform wheel locks live
# in deploy\searxng, shared with the Linux and macOS builds.
$SearxngAssets = Join-Path $RepoRoot 'deploy\searxng'

function Get-PinnedInput([string]$Url, [string]$Path, [string]$Sha) {
    $want = $Sha.ToLower()
    if (Test-Path $Path) {
        $have = (Get-FileHash $Path -Algorithm SHA256).Hash.ToLower()
        if ($have -eq $want) { return }
        Write-Host "cached $Path has the wrong sha256; downloading it again"
        Remove-Item $Path -Force
    }
    Write-Host "downloading $Url"
    New-Item -ItemType Directory -Force $CacheDir | Out-Null
    $part = "$Path.part"
    if (Test-Path $part) { Remove-Item $part -Force }
    Invoke-WebRequest -Uri $Url -OutFile $part -UseBasicParsing
    $got = (Get-FileHash $part -Algorithm SHA256).Hash.ToLower()
    if ($got -ne $want) {
        Remove-Item $part -Force
        throw "SHA256 mismatch for $(Split-Path -Leaf $Path): got $got, expected $want"
    }
    Move-Item -Path $part -Destination $Path -Force
}

$SearxStage = Join-Path $Stage 'searxng'
$SearxPython = Join-Path $SearxStage 'python'
$SearxSrc = Join-Path $SearxStage 'src'
$SearxSite = Join-Path $SearxStage 'site'
$SearxPythonExe = Join-Path $SearxPython 'python.exe'

$PythonTgz = Join-Path $CacheDir $PythonArchive
Get-PinnedInput $PythonUrl $PythonTgz $PythonSha
$SearxTgz = Join-Path $CacheDir $SearxArchive
Get-PinnedInput $SearxUrl $SearxTgz $SearxSha

if (-not (Test-Path $SearxPythonExe)) {
    $tmp = Join-Path $Work 'searx-python'
    if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
    Invoke-Tar $PythonTgz $tmp
    New-Item -ItemType Directory -Force $SearxStage | Out-Null
    Move-Item (Join-Path $tmp 'python') $SearxPython
    Remove-Item $tmp -Recurse -Force
}
if (-not (Test-Path (Join-Path $SearxSrc 'searx\webapp.py'))) {
    $tmp = Join-Path $Work 'searx-src'
    if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
    Invoke-Tar $SearxTgz $tmp
    $folder = Join-Path $tmp "searxng-$SearxCommit"
    if (-not (Test-Path $folder)) { throw "unexpected layout in $SearxArchive" }
    if (Test-Path $SearxSrc) { Remove-Item $SearxSrc -Recurse -Force }
    Move-Item $folder $SearxSrc
    Remove-Item $tmp -Recurse -Force
}

# The GitHub archive carries a symlink (utils\templates\etc\apache2 -> httpd)
# that Inno Setup cannot read on Windows ("Access is denied"). It is build
# tooling only and never used at run time, so drop links from the staged tree.
Get-ChildItem $SearxSrc -Recurse -Force -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint } |
    ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction Stop }
foreach ($link in @(Get-ChildItem $SearxSrc -Recurse -Force -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint })) {
    [System.IO.Directory]::Delete($link.FullName, $false)
}

# Windows has no pwd module. Apply the shipped patch with an exact text match
# and stop the build if the upstream file has changed: a silently unpatched
# valkeydb.py cannot start on Windows.
function Invoke-ExactPatch([string]$Text, [string]$PatchText) {
    $hunks = @()
    $current = $null
    foreach ($line in ($PatchText -split "`r?`n")) {
        if ($line -match '^@@') {
            if ($null -ne $current) { $hunks += , $current }
            $current = @()
            continue
        }
        if ($null -eq $current -or $line.Length -eq 0) { continue }
        if ($line.Substring(0, 1) -in @(' ', '+', '-')) { $current += $line }
    }
    if ($null -ne $current) { $hunks += , $current }
    if ($hunks.Count -eq 0) { throw 'the SearXNG pwd patch has no hunks' }
    foreach ($hunk in $hunks) {
        $old = (@($hunk | Where-Object { $_.Substring(0, 1) -in @(' ', '-') }) |
                ForEach-Object { $_.Substring(1) }) -join "`n"
        $new = (@($hunk | Where-Object { $_.Substring(0, 1) -in @(' ', '+') }) |
                ForEach-Object { $_.Substring(1) }) -join "`n"
        $at = $Text.IndexOf($old, [StringComparison]::Ordinal)
        if ($at -lt 0) { throw 'the SearXNG pwd patch does not apply to searx\valkeydb.py' }
        $Text = $Text.Substring(0, $at) + $new + $Text.Substring($at + $old.Length)
    }
    return $Text
}

$valkeydb = Join-Path $SearxSrc 'searx\valkeydb.py'
$valkeyText = [System.IO.File]::ReadAllText($valkeydb)
if ($valkeyText -notmatch 'if pwd is not None') {
    $patchPath = Join-Path $SearxngAssets 'valkeydb-pwd.patch'
    $patched = Invoke-ExactPatch $valkeyText ([System.IO.File]::ReadAllText($patchPath))
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($valkeydb, $patched, $utf8NoBom)
}

# The GitHub source archive has no .git, so SearXNG cannot derive its version;
# without git on PATH it stops at import. Write the same frozen version module
# upstream's `python -m searx.version freeze` produces for this commit.
$frozen = @"
# SPDX-License-Identifier: AGPL-3.0-or-later
# pylint: disable=missing-module-docstring
# generated by the TownCompute build for the pinned commit

VERSION_STRING = "2026.12.6+4101794"
VERSION_TAG = "2026.12.6+4101794"
DOCKER_TAG = "2026.12.6-4101794"
GIT_URL = "https://github.com/searxng/searxng"
GIT_BRANCH = "master"
"@
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText((Join-Path $SearxSrc 'searx\version_frozen.py'), $frozen, $utf8NoBom)

# Install the Python packages from the pinned wheel list. On a first build the
# lock file may not exist yet: resolve requirements.txt with wheels only, then
# pin every downloaded wheel and its SHA-256 in the lock so later builds install
# with --require-hashes and never resolve again.
$SearxLock = Join-Path $SearxngAssets 'requirements-windows-x64.lock'
$SearxRequirements = Join-Path $SearxSrc 'requirements.txt'
if (-not (Test-Path $SearxLock)) {
    Write-Host 'pinning the SearXNG Python packages'
    $wheelDir = Join-Path $Work 'searx-wheels'
    if (Test-Path $wheelDir) { Remove-Item $wheelDir -Recurse -Force }
    New-Item -ItemType Directory -Force $wheelDir | Out-Null
    $strict = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $SearxPythonExe -m pip download --only-binary=:all: --no-cache-dir `
            --disable-pip-version-check -d $wheelDir -r $SearxRequirements
        $downloadCode = $LASTEXITCODE
    }
    finally { $ErrorActionPreference = $strict }
    if ($downloadCode -ne 0) { throw 'pip download for SearXNG failed' }
    $lockLines = @(Get-ChildItem -LiteralPath $wheelDir -Filter '*.whl' | Sort-Object Name | ForEach-Object {
            $parts = $_.BaseName -split '-'
            $hash = (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower()
            "$($parts[0])==$($parts[1]) --hash=sha256:$hash"
        })
    if ($lockLines.Count -eq 0) { throw 'pip downloaded no wheels for SearXNG' }
    New-Item -ItemType Directory -Force (Split-Path -Parent $SearxLock) | Out-Null
    Set-Content -LiteralPath $SearxLock -Value $lockLines -Encoding ASCII
}
$lockSha = (Get-FileHash $SearxLock -Algorithm SHA256).Hash.ToLower()
$lockStamp = Join-Path $SearxSite '.lock-sha256'
$siteCurrent = (Test-Path $lockStamp) -and
    ((([string](Get-Content -LiteralPath $lockStamp -Raw)).Trim()) -eq $lockSha)
if (-not $siteCurrent) {
    Write-Host 'installing the SearXNG Python packages'
    $strict = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $SearxPythonExe -m pip install --target $SearxSite --require-hashes `
            --only-binary=:all: --no-cache-dir --disable-pip-version-check `
            -r $SearxLock
        $installCode = $LASTEXITCODE
    }
    finally { $ErrorActionPreference = $strict }
    if ($installCode -ne 0) { throw 'pip install for SearXNG failed' }
    Set-Content -LiteralPath $lockStamp -Value $lockSha -Encoding ASCII
}
# The hub only ever runs the staged Python; nothing here relies on a system
# Python. Ship the settings template the installer fills in.
Copy-Item (Join-Path $SearxngAssets 'settings.template.yml') $SearxStage -Force

# --- LUCID and its llama.cpp runtime ---------------------------------------
$LucidOut = Join-Path $Stage 'lucid'
New-Item -ItemType Directory -Force (Join-Path $LucidOut 'runtime') | Out-Null
Copy-Item $LuciddExe (Join-Path $LucidOut 'lucidd.exe') -Force
Copy-Item (Join-Path $RuntimeDir '*') (Join-Path $LucidOut 'runtime') -Recurse -Force
# The official CUDA build ships beside the Vulkan one. Older archives have no
# runtime-cuda folder; then the install keeps the Vulkan runtime as before.
$CudaRuntimeDir = Join-Path $DepsDir 'runtime-cuda'
if (Test-Path $CudaRuntimeDir) {
    New-Item -ItemType Directory -Force (Join-Path $LucidOut 'runtime-cuda') | Out-Null
    Copy-Item (Join-Path $CudaRuntimeDir '*') (Join-Path $LucidOut 'runtime-cuda') -Recurse -Force
}
# LUCID starts llama-server with an empty environment and only System32 on the
# PATH, so the Visual C++ runtime beside PostgreSQL is not found there. Without
# it a clean Windows machine refuses to start the AI (0xc0000135).
foreach ($runtimeName in @('runtime', 'runtime-cuda')) {
    $target = Join-Path $LucidOut $runtimeName
    if (-not (Test-Path $target)) { continue }
    foreach ($dll in $RuntimeDlls) {
        $source = Join-Path $PgBinDir $dll
        if (Test-Path $source) { Copy-Item $source (Join-Path $target $dll) -Force }
    }
    foreach ($dll in 'vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll') {
        if (-not (Test-Path (Join-Path $target $dll))) { throw "$dll is missing from lucid\$runtimeName" }
    }
}
# Provenance for the installed build (LUCID commit, llama.cpp release).
Copy-Item (Join-Path $DepsDir 'SOURCE.txt') (Join-Path $LucidOut 'SOURCE.txt') -Force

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
    $psi.Arguments = 'build --release --locked --manifest-path "' +
        (Join-Path $RepoRoot 'service\Cargo.toml') + '" --target-dir "' + $TargetDir + '"'
    $psi.UseShellExecute = $false
    $psi.WorkingDirectory = $RepoRoot
    $proc = [System.Diagnostics.Process]::Start($psi)
    $proc.WaitForExit()
    if ($proc.ExitCode -ne 0) { throw "cargo build failed with exit code $($proc.ExitCode)" }
    Copy-Item (Join-Path $TargetDir 'release\towncompute-service.exe') $ServiceOut -Force
}
# The helper's update task starts the service program directly, without the
# PATH that hub-host.ps1 sets: its Visual C++ runtime has to lie beside it.
foreach ($programDir in @($ServiceOut, $LucidOut)) {
    foreach ($dll in 'vcruntime140.dll', 'vcruntime140_1.dll') {
        Copy-Item (Join-Path $CrtDir $dll) (Join-Path $programDir $dll) -Force
    }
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
# The starter-model list ships beside the scripts so a helper can download a
# model without the hub's service (hubctl.ps1 models|get-model|offer).
Copy-Item (Join-Path $RepoRoot 'deploy\models.lock') (Join-Path $ScriptsOut 'models.lock') -Force

# --- Licenses ---------------------------------------------------------------
$LicOut = Join-Path $Stage 'licenses'
New-Item -ItemType Directory -Force $LicOut | Out-Null
Copy-Item (Join-Path $RepoRoot 'LICENSE') $LicOut -Force
Copy-Item (Join-Path $RepoRoot 'NOTICE') $LicOut -Force
# The LLVM OpenMP DLL ships with each llama.cpp runtime, so its licence must too.
Copy-Item (Join-Path $RuntimeDir 'LICENSE-LLVM-OpenMP') (Join-Path $LicOut 'LICENSE-LLVM-OpenMP.txt') -Force
if (Test-Path $CudaRuntimeDir) {
    Copy-Item (Join-Path $CudaRuntimeDir 'LICENSE-LLVM-OpenMP') (Join-Path $LicOut 'LICENSE-LLVM-OpenMP-CUDA.txt') -Force
}
Copy-Item (Join-Path $DepsDir 'LICENSES\*') $LicOut -Force
# The CUDA runtime ships proprietary NVIDIA files, so their notice must travel
# with the DLLs. Copy it explicitly and fail rather than ship runtime-cuda
# without its license.
if (Test-Path $CudaRuntimeDir) {
    $CudaNotice = Join-Path $DepsDir 'LICENSES\NVIDIA-CUDA-NOTICE.txt'
    if (-not (Test-Path $CudaNotice)) {
        throw "runtime-cuda ships but $CudaNotice is missing from $($Deps.File)"
    }
    Copy-Item $CudaNotice (Join-Path $LicOut 'NVIDIA-CUDA-NOTICE.txt') -Force
}
Copy-Item (Join-Path $PSScriptRoot 'licenses\*') $LicOut -Force
# SearXNG is AGPL-3.0-or-later and its bundled Python is under the PSF license;
# both texts travel with the install.
Copy-Item (Join-Path $SearxSrc 'LICENSE') (Join-Path $LicOut 'SEARXNG.txt') -Force
$PythonLicense = Join-Path $SearxPython 'LICENSE.txt'
if (-not (Test-Path $PythonLicense)) { throw "the staged Python has no LICENSE.txt" }
Copy-Item $PythonLicense (Join-Path $LicOut 'PYTHON.txt') -Force
# The change we make to SearXNG on Windows travels with it.
Copy-Item (Join-Path $SearxngAssets 'valkeydb-pwd.patch') $LicOut -Force
# The texts of the code compiled into the service, LUCID and the dashboard.
# cargo writes its progress to stderr, so lower the preference as for pnpm.
$strict = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
try {
    $lucidArgs = @()
    if ($LucidSource) { $lucidArgs = @('--lucid-source', $LucidSource) }
    & node (Join-Path $RepoRoot 'scripts\third-party-licenses.mjs') --system windows-x64 `
        --out (Join-Path $LicOut 'THIRD_PARTY_LICENSES.txt') @lucidArgs
    $licenseCode = $LASTEXITCODE
}
finally { $ErrorActionPreference = $strict }
if ($licenseCode -ne 0) { throw 'third-party licence texts failed' }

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

# Updates refuse an installer whose version they cannot read. A change of the
# launcher or the payload that breaks that must fail here, not for our users.
$env:TOWNCOMPUTE_SIGNED_FILE = $Installer
$said = "$(& (Join-Path $PSScriptRoot 'scripts\installer-version.ps1'))"
Remove-Item Env:\TOWNCOMPUTE_SIGNED_FILE
if ($said -cne "VERSION $Version") { throw "the installer's version check says '$said', not $Version" }

# Checksums come from the file as built (the coordinator signs afterwards and
# publishes checksums for the signed file).
$hash = (Get-FileHash $Installer -Algorithm SHA256).Hash.ToLower()
Set-Content -Path (Join-Path $OutDir 'SHA256SUMS') -Value "$hash  $InstallerName.exe" -Encoding ASCII
Write-Host "installer: $Installer"
Write-Host "sha256:    $hash"
