# Runs inside Windows Sandbox (mapped folders only):
#   C:\tc-out   read-only  built installer
#   C:\tc-test  read-only  this script
#   C:\tc-logs  read-write results and logs
#
# Busy-port test: before installing, two programs that are not TownCompute hold
# the default ports, 127.0.0.1:11435 (LUCID API) and 0.0.0.0:8090 (dashboard).
# The hub installer must move LUCID to 11436 and the dashboard to 8091, leave
# both dummy listeners running, and still come up with the engine ready. Then
# uninstall clean. Every fact goes to C:\tc-logs\busy-port-result.txt as
# name=value lines.

$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
$Result = 'C:\tc-logs\busy-port-result.txt'
$lines = New-Object System.Collections.Generic.List[string]
$dummyLucid = $null
$dummyDashboard = $null

function Record([string]$line) {
    $lines.Add($line)
    Set-Content -Path $Result -Value $lines -Encoding UTF8
    Write-Output $line
}

function Test-Port([int]$Port) {
    return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

function Wait-Port([int]$Port, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if (Test-Port $Port) { return $true }
        Start-Sleep -Seconds 3
    }
    return $false
}

function Get-HttpCode([string]$Url) {
    $code = & curl.exe -s -o NUL -w '%{http_code}' --max-time 15 $Url 2>$null
    return [string]$code
}

function Wait-HttpOk([string]$Url, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        $code = Get-HttpCode $Url
        if ($code -and $code -ne '000') { return $code }
        Start-Sleep -Seconds 3
    }
    return 'timeout'
}

function Run-Bounded([string]$FilePath, [string[]]$Arguments, [int]$TimeoutMs, [string]$Tag) {
    $p = Start-Process -FilePath $FilePath -ArgumentList $Arguments -PassThru -WindowStyle Hidden -ErrorAction Stop
    if (-not $p.WaitForExit($TimeoutMs)) {
        & taskkill.exe /PID $p.Id /T /F 2>$null | Out-Null
        Record "${Tag}_timeout=True"
        return $null
    }
    return $p
}

function Wait-ProgramFilesGone([int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Test-Path 'C:\Program Files\TownCompute') -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 2
    }
    return -not (Test-Path 'C:\Program Files\TownCompute')
}

function Get-HubEnvValue([string]$Key) {
    $path = 'C:\ProgramData\TownCompute\config\hub.env'
    if (-not (Test-Path $path)) { return '' }
    $line = Get-Content -Path $path | Where-Object { $_ -match "^$Key=(.*)$" } | Select-Object -First 1
    if (-not $line) { return '' }
    return ([string]($line -replace "^$Key=", '')).Trim()
}

function Get-DashboardPort([string]$BindAddr) {
    try { return ([Uri]('http://' + $BindAddr)).Port } catch { return 0 }
}

try {
    Record "started=$(Get-Date -Format o)"
    try {
        Start-Process -FilePath 'powershell.exe' -WindowStyle Hidden -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', 'C:\tc-test\sandbox-watchdog.ps1',
            '-Minutes', '45', '-ResultFile', $Result
        ) | Out-Null
        Record 'watchdog=started'
    }
    catch { Record "watchdog_error=$($_.Exception.Message)" }

    # --- Code Integrity state (the installer is unsigned in the sandbox) ----
    try {
        $ci = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -ErrorAction SilentlyContinue
        Record "ci_state_before=$($ci.VerifiedAndReputablePolicyState)"
        Set-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -Name VerifiedAndReputablePolicyState -Value 0 -Type DWord -ErrorAction SilentlyContinue
        & "$env:SystemRoot\System32\CiTool.exe" -UpdatePolicy 2>&1 | Out-Null
        $ci2 = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -ErrorAction SilentlyContinue
        Record "ci_state_after=$($ci2.VerifiedAndReputablePolicyState)"
        # The registry value changes at once but enforcement takes a moment.
        Start-Sleep -Seconds 45
    }
    catch { Record "ci_error=$($_.Exception.Message)" }

    # --- Dummy listeners on the default ports -------------------------------
    # They belong to this PowerShell process, not to TownCompute, so the
    # installer must treat both ports as busy.
    try {
        $dummyLucid = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 11435)
        $dummyLucid.Start()
        $dummyDashboard = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Any, 8090)
        $dummyDashboard.Start()
        Record "dummy_lucid_started=$($dummyLucid.Server.IsBound)"
        Record "dummy_dashboard_started=$($dummyDashboard.Server.IsBound)"
        Start-Sleep -Seconds 1
    }
    catch {
        Record "dummy_start_error=$($_.Exception.Message)"
        throw
    }
    Record "dummy_11435_listening=$(Test-Port 11435) dummy_8090_listening=$(Test-Port 8090)"

    # --- Install the hub ----------------------------------------------------
    $installer = Get-ChildItem 'C:\tc-out' -Filter 'TownCompute-Setup-*.exe' |
        Where-Object { $_.Name -notlike '*inner*' } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $installer) { throw 'no installer in C:\tc-out' }
    Record "installer=$($installer.Name) size=$($installer.Length) sha256=$((Get-FileHash $installer.FullName -Algorithm SHA256).Hash.ToLower())"
    $local = 'C:\TownCompute-Setup.exe'
    Copy-Item $installer.FullName $local -Force
    $install = $null
    for ($attempt = 1; $attempt -le 8; $attempt++) {
        try {
            $install = Run-Bounded $local @(
                '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/MODE=hub', '/LOG=C:\install.log'
            ) 900000 "install_attempt$attempt"
            break
        }
        catch {
            if ($attempt -eq 8 -or $_.Exception.Message -notmatch 'Application Control') { throw }
            # Smart App Control can keep refusing for a short while after the
            # policy flip; each retry copies the file again under a new name.
            Start-Sleep -Seconds 30
            $local = "C:\TownCompute-Setup-$attempt.exe"
            Copy-Item $installer.FullName $local -Force
        }
    }
    Record "install_exit=$(if ($install) { $install.ExitCode } else { 'timeout' })"
    if (Test-Path 'C:\install.log') { Copy-Item 'C:\install.log' 'C:\tc-logs\install.log' -Force }
    foreach ($name in 'TownCompute-configure.log', 'TownCompute-hubctl.log') {
        $path = Join-Path 'C:\ProgramData' $name
        if (Test-Path $path) { Copy-Item $path (Join-Path 'C:\tc-logs' $name) -Force }
    }

    # --- Chosen ports -------------------------------------------------------
    $lucidPort = 0
    $dashboardPort = 0
    $p2pPort = 0
    $deadline = (Get-Date).AddSeconds(120)
    while ((Get-Date) -lt $deadline) {
        $lucidPort = 0
        [void][int]::TryParse((Get-HubEnvValue 'LUCIDD_PORT'), [ref]$lucidPort)
        $dashboardPort = Get-DashboardPort (Get-HubEnvValue 'BIND_ADDR')
        [void][int]::TryParse((Get-HubEnvValue 'LUCIDD_P2P_PORT'), [ref]$p2pPort)
        if ($lucidPort -and $dashboardPort) { break }
        Start-Sleep -Seconds 2
    }
    Record "lucid_port=$lucidPort"
    Record "dashboard_port=$dashboardPort"
    Record "lucid_p2p_port=$p2pPort"
    Record "lucid_moved_off_busy_port=$($lucidPort -eq 11436)"
    Record "dashboard_moved_off_busy_port=$($dashboardPort -eq 8091)"
    Get-Content 'C:\ProgramData\TownCompute\config\hub.env' -ErrorAction SilentlyContinue |
        Out-File 'C:\tc-logs\hub.env.txt' -Encoding UTF8

    # --- The hub answers on the new ports ----------------------------------
    $statusCode = if ($dashboardPort) {
        Wait-HttpOk "http://127.0.0.1:$dashboardPort/setup/status" 600
    }
    else { 'no-port' }
    Record "dashboard_setup_status=$statusCode"
    Record "lucid_listening=$(if ($lucidPort) { Test-Port $lucidPort } else { $false })"
    Record "dashboard_listening=$(if ($dashboardPort) { Test-Port $dashboardPort } else { $false })"
    Record "default_ports_kept_by_dummy_lucid=$(Test-Port 11435) default_ports_kept_by_dummy_dashboard=$(Test-Port 8090)"

    # LUCID's engine must be ready on the new API port.
    $tokenFile = 'C:\ProgramData\TownCompute\lucid\identity.key.control-token'
    $token = ''
    if (Test-Path $tokenFile) { $token = ([string](Get-Content -Raw $tokenFile)).Trim() }
    $runtimeStatus = ''
    if ($lucidPort -and $token) {
        $deadline = (Get-Date).AddSeconds(300)
        while ((Get-Date) -lt $deadline) {
            $body = (& curl.exe -s --max-time 20 -H "Authorization: Bearer $token" `
                    "http://127.0.0.1:$lucidPort/api/lucid/runtime" 2>$null) | Out-String
            if ($body -match '"runtime"[^}]*"status"[[:space:]]*:[[:space:]]*"([^"]*)"') {
                $runtimeStatus = $Matches[1]
                if ($runtimeStatus -eq 'ready') { break }
            }
            Start-Sleep -Seconds 5
        }
    }
    Record "lucid_runtime_status=$runtimeStatus"

    # --- The dummy listeners are still alive -------------------------------
    $dummyLucidBound = [bool]($dummyLucid -and $dummyLucid.Server.IsBound)
    $dummyDashboardBound = [bool]($dummyDashboard -and $dummyDashboard.Server.IsBound)
    Record "dummy_lucid_still_alive=$dummyLucidBound"
    Record "dummy_dashboard_still_alive=$dummyDashboardBound"
    Record "dummy_lucid_port_still_listening=$(Test-Port 11435)"
    Record "dummy_dashboard_port_still_listening=$(Test-Port 8090)"

    $allFacts = ($lucidPort -eq 11436) -and ($dashboardPort -eq 8091) -and
        ($statusCode -ne 'timeout' -and $statusCode -ne 'no-port') -and
        ($runtimeStatus -eq 'ready') -and $dummyLucidBound -and $dummyDashboardBound -and
        (Test-Port 11435) -and (Test-Port 8090)
    Record "busy_port_facts_ok=$allFacts"

    # --- Uninstall clean ----------------------------------------------------
    $uninstaller = 'C:\Program Files\TownCompute\unins000.exe'
    $uninstall = Run-Bounded $uninstaller @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/REMOVEDATA=1'
    ) 300000 'uninstall'
    Record "uninstall_exit=$(if ($uninstall) { $uninstall.ExitCode } else { 'timeout' })"
    Record "uninstall_program_files_gone=$(Wait-ProgramFilesGone 60)"
    Record "uninstall_data_gone=$(-not (Test-Path 'C:\ProgramData\TownCompute'))"
    Record "uninstall_dummy_still_alive=$(Test-Port 11435)"

    $cleanUninstall = ($uninstall -and -not (Test-Path 'C:\Program Files\TownCompute') -and
        -not (Test-Path 'C:\ProgramData\TownCompute'))
    if ($allFacts -and $cleanUninstall) { Record 'RESULT=done' }
    else { Record 'RESULT=failed' }
}
catch {
    Record "ERROR=$($_.Exception.Message)"
    Record "ERROR_POSITION=$($_.InvocationInfo.PositionMessage)"
    Record 'RESULT=failed'
}

try { if ($dummyLucid) { $dummyLucid.Stop() } } catch { }
try { if ($dummyDashboard) { $dummyDashboard.Stop() } } catch { }
Start-Process -FilePath 'shutdown.exe' -ArgumentList '/s', '/t', '5' -WindowStyle Hidden | Out-Null
