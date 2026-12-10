# role-switch.ps1 checks the request itself. This runs it with -DryRun against a
# scratch folder (never this computer's ProgramData, never a scheduled task).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy/tests/role-switch-windows.ps1
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot '..\windows\scripts\role-switch.ps1'
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('tc-role-test-' + [guid]::NewGuid().ToString('N'))
$failures = 0
function Check([string]$Label, $Expected, $Actual) {
    if ($Expected -eq $Actual) { Write-Output "ok - $Label" }
    else { Write-Output "not ok - $Label (expected '$Expected', got '$Actual')"; $script:failures++ }
}
try {
    $root = Join-Path $scratch 'TownCompute'
    $install = Join-Path $scratch 'install'
    New-Item -ItemType Directory -Force (Join-Path $root 'config'), (Join-Path $root 'data\setup'), (Join-Path $install 'scripts') | Out-Null
    Set-Content (Join-Path $install 'scripts\hubctl.ps1') '# fake'
    Set-Content (Join-Path $install 'scripts\configure.ps1') '# fake'
    $envFile = Join-Path $root 'config\hub.env'
    $request = Join-Path $root 'data\setup\role-request.json'
    $result = Join-Path $root 'data\setup\role-result.json'
    $good = 'tcjoin1.eyJpbnZpdGF0aW9uIjoieCJ9-_Az09'

    function Run([string]$Mode, [string]$Body) {
        Set-Content $envFile "TOWNCOMPUTE_MODE=$Mode`nTOWNCOMPUTE_INSTALL_DIR=$install"
        Remove-Item $result -Force -ErrorAction SilentlyContinue
        Set-Content $request $Body
        return (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script -Root $root -DryRun 2>&1 | Out-String)
    }
    function State { if (Test-Path $result) { return ((Get-Content $result -Raw | ConvertFrom-Json).state) } else { return '' } }

    $out = Run 'hub' ('{"join_code":"' + $good + '"}')
    Check 'good code: dry run accepts' $true ($out -match 'the code is valid')
    Check 'good code: no failure result' '' (State)

    foreach ($case in @(
        @('wrong prefix', '{"join_code":"tcjoin2.abc"}'),
        @('shell characters', '{"join_code":"tcjoin1.abc;calc"}'),
        @('space', '{"join_code":"tcjoin1.abc def"}'),
        @('padding', '{"join_code":"tcjoin1.abc=="}'),
        @('empty body', '{"join_code":"tcjoin1."}'),
        @('no field', '{"other":"x"}'),
        @('not json', 'hello'),
        @('too long', ('{"join_code":"tcjoin1.' + ('A' * 4100) + '"}'))
    )) {
        [void](Run 'hub' $case[1])
        Check ($case[0] + ': refused') 'failed' (State)
    }

    [void](Run 'helper' ('{"join_code":"' + $good + '"}'))
    Check 'already a helper: refused' 'failed' (State)
}
finally {
    if (Test-Path $scratch) { Remove-Item -Recurse -Force $scratch }
}
if ($failures -gt 0) { Write-Output "$failures failed"; exit 1 }
Write-Output 'all passed'
