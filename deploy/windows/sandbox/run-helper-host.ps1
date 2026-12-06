# Host-side helper-mode Sandbox run: start the sandbox, wait (bounded) for the
# result file, then close the sandbox processes this script started (by PID).
param(
    [string]$Wsb = 'C:\dev\towncompute-helper\deploy\windows\sandbox\towncompute-helper-test.wsb',
    [string]$Result = 'C:\dev\phase-logs\helper\sandbox\helper-result.txt',
    [int]$MaxMinutes = 35
)

$ErrorActionPreference = 'Continue'
$resultDir = Split-Path -Parent $Result
New-Item -ItemType Directory -Force $resultDir | Out-Null

if (Test-Path $Result) {
    Move-Item $Result (Join-Path $resultDir 'helper-result-previous.txt') -Force
}
# A stale Smart App Control reboot marker would skip the one reboot the guest
# needs to apply the policy change.
$marker = Join-Path $resultDir 'helper-reboot-marker.txt'
if (Test-Path $marker) { Remove-Item $marker -Force }

$wsb = Start-Process -FilePath 'C:\Windows\System32\WindowsSandbox.exe' `
    -ArgumentList ('"{0}"' -f $Wsb) -PassThru
Write-Output "sandbox_pid=$($wsb.Id)"

$deadline = (Get-Date).AddMinutes($MaxMinutes)
$done = $false
while ((Get-Date) -lt $deadline) {
    if (Test-Path $Result) {
        $text = [string](Get-Content -Path $Result -Raw -ErrorAction SilentlyContinue)
        # Case-sensitive and at the start of a line: a fact such as
        # "task_exit_code=1" must not look like the final RESULT line.
        if ($text -cmatch '(?m)^RESULT=') { $done = $true; break }
    }
    Start-Sleep -Seconds 15
}

if ($done) { Write-Output 'host_wait=result_seen' }
else { Write-Output "host_wait=timeout_or_closed_after_${MaxMinutes}m" }

# Close only the sandbox this run started, by the PID Start-Process returned.
# Never match by process name: that would also close sandboxes the user started.
if ($wsb -and -not $wsb.HasExited) {
    & taskkill.exe /PID $wsb.Id /T /F 2>$null | Out-Null
    Write-Output "closed_pid=$($wsb.Id)"
}
else {
    Write-Output 'closed_pid=none'
}
