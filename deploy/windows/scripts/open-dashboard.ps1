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

# /setup/status on one port, plain or HTTPS; '' when nothing sensible answers.
# Written on the stream itself: Invoke-RestMethod cannot take a certificate
# check written in PowerShell. The certificate is not judged here, the browser
# does that.
function Get-StatusAnswer([string]$Scheme, [int]$Port) {
    $client = New-Object Net.Sockets.TcpClient
    try {
        $client.Connect('localhost', $Port)
        $stream = $client.GetStream()
        $stream.ReadTimeout = 3000
        $stream.WriteTimeout = 3000
        if ($Scheme -eq 'https') {
            $stream = New-Object Net.Security.SslStream($stream, $false,
                [Net.Security.RemoteCertificateValidationCallback] { $true })
            $stream.AuthenticateAsClient('localhost', $null, [Security.Authentication.SslProtocols]::Tls12, $false)
        }
        $ask = [Text.Encoding]::ASCII.GetBytes(
            "GET /setup/status HTTP/1.1`r`nHost: localhost`r`nConnection: close`r`n`r`n")
        $stream.Write($ask, 0, $ask.Length)
        return (New-Object IO.StreamReader($stream)).ReadToEnd()
    }
    catch { return '' }
    finally { $client.Close() }
}

# The address of the running service, asked on this computer: any user may see
# which ports its process listens on. $null when the dashboard is not running.
function Find-RunningDashboard {
    $ids = @(Get-Process -Name $ServiceProcess -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
    if (-not $ids) { return $null }
    $ports = @(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
        Where-Object { $ids -contains $_.OwningProcess } |
        ForEach-Object { $_.LocalPort } | Sort-Object -Unique)
    foreach ($port in $ports) {
        foreach ($scheme in 'https', 'http') {
            # Only the dashboard answers this way.
            if ((Get-StatusAnswer $scheme $port) -match '"needs_setup"\s*:\s*(true|false)') {
                $path = if ($Matches[1] -eq 'true') { '/setup' } else { '/' }
                return "${scheme}://localhost:$port$path"
            }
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
