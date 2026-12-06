# The update rollback script must plan correctly and change nothing in dry-run
# mode. No service is stopped, no installer is run and no database is restored.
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
        -Root $tmp -DryRun 6>&1 | Out-Null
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
        -Root $tmp -DryRun 6>&1 | Out-Null
    $exit = $LASTEXITCODE
    if ($exit -eq 2) { Ok 'a missing installer exits 2' } else { Not-Ok 'a missing installer exits 2' "exit=$exit" }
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
