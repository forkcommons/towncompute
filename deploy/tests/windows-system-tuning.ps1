# Checks that configure.ps1 plans the stay-awake and clock-sync changes, and
# that the uninstaller knows how to put them back. Runs configure.ps1 with
# -DryRun, which exits before touching anything: no real power or time setting
# on this computer is changed.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\windows-system-tuning.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$configure = Join-Path $root 'deploy\windows\scripts\configure.ps1'
$uninstall = Join-Path $root 'deploy\windows\scripts\uninstall.ps1'
$failures = 0

function Check([string]$Label, $Expected, $Actual) {
    if ("$Expected" -eq "$Actual") {
        Write-Output "ok - $Label"
    }
    else {
        Write-Output "not ok - $Label"
        Write-Output "  expected: $Expected"
        Write-Output "  actual:   $Actual"
        $script:failures++
    }
}

function Has([string]$Text, [string]$Needle) {
    if ($Text -like "*$Needle*") { return 'present' }
    return 'missing'
}

# --- Both changed scripts parse ---------------------------------------------
foreach ($file in @($configure, $uninstall)) {
    $tokens = $null
    $errors = $null
    [System.Management.Automation.Language.Parser]::ParseFile($file, [ref]$tokens, [ref]$errors) | Out-Null
    Check "parses: $(Split-Path -Leaf $file)" 0 $errors.Count
}

# --- Dry run plans the changes and exits before anything else ---------------
$installDir = Join-Path $root 'deploy\windows'
$output = (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $configure `
        -InstallDir $installDir -DryRun 2>&1) -join "`n"

Check 'dry-run plans the AC standby timeout' 'present' `
    (Has $output 'powercfg /change standby-timeout-ac 0')
Check 'dry-run plans the AC hibernate timeout' 'present' `
    (Has $output 'powercfg /change hibernate-timeout-ac 0')
Check 'dry-run plans the Windows Time service' 'present' `
    (Has $output 'w32time')
Check 'dry-run leaves the time server alone' 'present' `
    (Has $output 'time server as it is')
Check 'dry-run never touches battery (DC) sleep' 'missing' `
    (Has $output 'standby-timeout-dc')
Check 'dry-run exits before the hardware check' 'missing' `
    (Has $output 'hardware')

# --- The uninstaller restores the saved values ------------------------------
$uninstallText = Get-Content -LiteralPath $uninstall -Raw
Check 'the uninstaller reads the saved power settings' 'present' `
    (Has $uninstallText 'config\system-tuning.json')
Check 'the uninstaller restores the AC standby timeout' 'present' `
    (Has $uninstallText 'setacvalueindex')
Check 'the uninstaller restores the Windows Time service' 'present' `
    (Has $uninstallText 'StartupType')

exit $failures
