# Bounded-run guard for run-sandbox-test.ps1.
# Sleeps, then checks the result file. If the main script never wrote a RESULT
# line, record why the sandbox is being closed and shut it down anyway, so a
# stuck run can never keep the sandbox (or the worker waiting on it) forever.

param(
    [int]$Minutes = 45,
    [string]$ResultFile = 'C:\tc-logs\sandbox-result.txt'
)

$Result = $ResultFile
Start-Sleep -Seconds ($Minutes * 60)

$text = if (Test-Path $Result) { [string](Get-Content -Path $Result -Raw -ErrorAction SilentlyContinue) } else { '' }
if ($text -notmatch 'RESULT=') {
    Add-Content -Path $Result -Value "watchdog_timeout=True minutes=$Minutes" -Encoding UTF8
    Add-Content -Path $Result -Value 'RESULT=timeout' -Encoding UTF8
    Start-Process -FilePath 'shutdown.exe' -ArgumentList '/s', '/t', '5' -WindowStyle Hidden | Out-Null
}
