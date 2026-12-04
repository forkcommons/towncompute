# Reboot gate for the unsigned test build: Windows Sandbox starts with Smart
# App Control on, which blocks the unsigned installer. Turn it off, reboot, and
# then run the normal sandbox test on the second boot.
#
# Phase 1 (no marker): set the CI policy off, write the marker, reboot.
# Phase 2 (marker exists): hand off to run-sandbox-test.ps1.

$marker = 'C:\tc-logs\reboot-phase1.txt'
$gateLog = 'C:\tc-logs\reboot-gate.txt'

if (-not (Test-Path $marker)) {
    try {
        Set-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' `
            -Name VerifiedAndReputablePolicyState -Value 0 -Type DWord -ErrorAction SilentlyContinue
        & "$env:SystemRoot\System32\CiTool.exe" -UpdatePolicy 2>&1 | Out-Null
        Set-Content -Path $gateLog -Value ('set SAC off at ' + (Get-Date -Format o)) -Encoding ASCII
    }
    catch {
        Set-Content -Path $gateLog -Value "error: $($_.Exception.Message)" -Encoding ASCII
    }
    Set-Content -Path $marker -Value 'sac-off-reboot' -Encoding ASCII
    Start-Process -FilePath 'shutdown.exe' -ArgumentList '/r', '/t', '5' -WindowStyle Hidden | Out-Null
    return
}

Add-Content -Path $gateLog -Value ('second boot, running the test at ' + (Get-Date -Format o)) -Encoding ASCII
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:\tc-test\run-sandbox-test.ps1'
