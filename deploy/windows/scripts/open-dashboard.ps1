# Open the TownCompute dashboard in the default browser.
#
# The address depends on what the setup wizard saved: plain HTTP on the hub
# port before setup finishes, HTTPS on the saved port afterwards. hubctl.ps1
# owns that decision; this script only launches the result.
#
# Set TOWNCOMPUTE_OPEN_DASHBOARD_PRINT_URL=1 to print the URL instead of
# opening a browser (used by the Windows Sandbox test).

param(
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute')
)

$ErrorActionPreference = 'Stop'

$Hubctl = Join-Path $PSScriptRoot 'hubctl.ps1'
# The dashboard may listen on a port other than 8090 when that one was busy
# during install; hub.env holds the chosen one.
$fallback = 'http://localhost:8090/setup'
$envFile = Join-Path $Root 'config\hub.env'
if (Test-Path $envFile) {
    foreach ($line in Get-Content -Path $envFile) {
        if ($line -match '^BIND_ADDR=(.+)$') {
            try { $fallback = "http://localhost:$(([Uri]('http://' + $Matches[1])).Port)/setup" } catch { }
        }
    }
}

$url = $fallback
try {
    if (Test-Path $Hubctl) {
        $answer = & $Hubctl -Action url -Root $Root | Select-Object -Last 1
        if ($answer) { $url = [string]$answer }
    }
}
catch {
    $url = $fallback
}

if ($env:TOWNCOMPUTE_OPEN_DASHBOARD_PRINT_URL) {
    # A path receives the URL in a file; any other non-empty value prints it.
    $target = $env:TOWNCOMPUTE_OPEN_DASHBOARD_PRINT_URL
    if ($target -ne '1') {
        try { Set-Content -Path $target -Value $url -Encoding ASCII } catch { }
    }
    Write-Output $url
    exit 0
}

Start-Process $url
