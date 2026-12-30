# Open the TownCompute dashboard in the default browser.
#
# The address depends on what the setup wizard saved: plain HTTP on the hub
# port before setup finishes, HTTPS on the saved port afterwards. hubctl.ps1
# owns that decision; this script only launches the result.
#
# Set TOWNCOMPUTE_OPEN_DASHBOARD_PRINT_URL=1 to print the URL instead of
# opening a browser (used by the Windows Sandbox test).

# Only SYSTEM and administrators may read the data folder. For anyone else the
# address comes from the running dashboard service itself.

param(
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute'),
    # The test names its stand-in here.
    [string]$ServiceProcess = 'towncompute-service'
)

$ErrorActionPreference = 'Stop'

$Hubctl = Join-Path $PSScriptRoot 'hubctl.ps1'
# The dashboard may listen on a port other than 8090 when that one was busy
# during install; hub.env holds the chosen one.
$fallback = 'http://localhost:8090/setup'
$envFile = Join-Path $Root 'config\hub.env'

# The address of the running service, asked on this computer: any user may see
# which ports its process listens on. $null when the dashboard is not running.
function Find-RunningDashboard {
    $ids = @(Get-Process -Name $ServiceProcess -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
    if (-not $ids) { return $null }
    $ports = @(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
        Where-Object { $ids -contains $_.OwningProcess } |
        ForEach-Object { $_.LocalPort } | Sort-Object -Unique)

    # The certificate is not judged here, the browser does that.
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    [Net.ServicePointManager]::ServerCertificateValidationCallback = { $true }
    foreach ($port in $ports) {
        foreach ($scheme in 'https', 'http') {
            try {
                $status = Invoke-RestMethod -Uri "${scheme}://localhost:$port/setup/status" -TimeoutSec 5 -UseBasicParsing
                # Only the dashboard answers this way.
                if ($status.PSObject.Properties.Name -contains 'needs_setup') {
                    $path = if ($status.needs_setup) { '/setup' } else { '/' }
                    return "${scheme}://localhost:$port$path"
                }
            }
            catch { }
        }
    }
    return $null
}

$settings = $null
$mayRead = $true
try { $settings = @(Get-Content -LiteralPath $envFile -ErrorAction Stop) }
catch [System.UnauthorizedAccessException] { $mayRead = $false }
catch { }

$url = $fallback
if ($mayRead) {
    foreach ($line in $settings) {
        if ($line -match '^BIND_ADDR=(.+)$') {
            try { $fallback = "http://localhost:$(([Uri]('http://' + $Matches[1])).Port)/setup" } catch { }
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
}
else {
    $running = Find-RunningDashboard
    if ($running) { $url = $running }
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
