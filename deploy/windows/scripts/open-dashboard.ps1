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
    [string]$ServiceProcess = 'towncompute-service',
    # The hub's boot task runs as SYSTEM, in session 0.
    [int]$ServiceSession = 0,
    [string]$InstallDir = (Split-Path -Parent $PSScriptRoot)
)

$ErrorActionPreference = 'Stop'

$Hubctl = Join-Path $PSScriptRoot 'hubctl.ps1'
. (Join-Path $PSScriptRoot 'dashboard-status.ps1')
# The dashboard may listen on a port other than 8090 when that one was busy
# during install; hub.env holds the chosen one.
$fallback = 'http://localhost:8090/setup'
$envFile = Join-Path $Root 'config\hub.env'

# The address of the running service, asked on this computer: any user may see
# which ports its process listens on. $null when the dashboard is not running.
#
# Any user can start a program with the same name and have it opened as the
# sign-in page, so only the installed service counts: it runs in the boot
# task's session, and where Windows says where its program is (not to a user
# without administrator rights, for a SYSTEM process), that is the install
# folder.
function Find-RunningDashboard {
    # Any failure in here ends at the usual address, never at nothing.
    try {
        $folder = [IO.Path]::GetFullPath($InstallDir).TrimEnd('\') + '\'
        $ids = @(Get-Process -Name $ServiceProcess -ErrorAction SilentlyContinue |
            Where-Object {
                $_.SessionId -eq $ServiceSession -and
                (-not $_.Path -or $_.Path.StartsWith($folder, [StringComparison]::OrdinalIgnoreCase))
            } | ForEach-Object { "$($_.Id)" })
        if (-not $ids) { return $null }
        # netstat, not Get-NetTCPConnection: that one asks the management
        # service, which refuses some users. A listening line is told by its
        # far address, because the state word follows the Windows language.
        $netstat = Join-Path $env:SystemRoot 'System32\netstat.exe'
        $listening = @(foreach ($protocol in 'TCP', 'TCPv6') {
                foreach ($line in & $netstat -ano -p $protocol) {
                    $field = @("$line".Trim() -split '\s+')
                    if ($field.Count -ge 5 -and $field[0] -eq 'TCP' -and $field[2] -in @('0.0.0.0:0', '[::]:0') -and
                        $ids -contains $field[-1]) {
                        $field[1]
                    }
                }
            }) | Sort-Object -Unique
        foreach ($local in $listening) {
            $port = [int]($local -replace '^.*:', '')
            $name = Get-LocalName ($local -replace ':\d+$', '')
            foreach ($scheme in 'https', 'http') {
                # Only the dashboard answers this way.
                $needsSetup = Get-SetupNeeded $scheme $port $name
                if ($null -ne $needsSetup) {
                    $path = if ($needsSetup) { '/setup' } else { '/' }
                    return "${scheme}://${name}:$port$path"
                }
            }
        }
        return $null
    }
    catch { }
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
            $saved = $Matches[1]
            try { $fallback = "http://$(Get-LocalName (Get-BindHost $saved)):$(([Uri]('http://' + $saved)).Port)/setup" } catch { }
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
