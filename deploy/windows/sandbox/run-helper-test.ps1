# Runs inside Windows Sandbox (mapped folders only):
#   C:\tc-out   read-only  built installer
#   C:\tc-test  read-only  this script
#   C:\tc-logs  read-write results and logs
#
# Installs with /MODE=helper and checks the helper facts: no Postgres service,
# no dashboard service, LUCID running, the engine ready, a plain error for an
# invalid join code, and the LUCID peer-to-peer firewall rule. Then uninstalls
# and checks that the helper pieces are gone. Every fact goes to
# C:\tc-logs\helper-result.txt as name=value lines.

$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
$Result = 'C:\tc-logs\helper-result.txt'
$Base = 'http://127.0.0.1:8090'
$lines = New-Object System.Collections.Generic.List[string]

function Record([string]$line) {
    $lines.Add($line)
    Set-Content -Path $Result -Value $lines -Encoding UTF8
    Write-Output $line
}

function Test-Port([int]$Port) {
    return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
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

function Wait-Port([int]$Port, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if (Test-Port $Port) { return $true }
        Start-Sleep -Seconds 3
    }
    return $false
}

function Wait-ProgramFilesGone([int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Test-Path 'C:\Program Files\TownCompute') -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 2
    }
    return -not (Test-Path 'C:\Program Files\TownCompute')
}

function Get-LucidJson([string]$Path, [string]$Tag) {
    $outFile = "C:\tc-logs\lucid-helper-$Tag.json"
    Remove-Item $outFile -ErrorAction SilentlyContinue
    $tokenFile = 'C:\ProgramData\TownCompute\lucid\identity.key.control-token'
    $arguments = @('-s', '--max-time', '20', '-o', $outFile, '-w', '%{http_code}')
    if (Test-Path $tokenFile) {
        $token = ([string](Get-Content -Raw $tokenFile)).Trim()
        if ($token) { $arguments += @('-H', "Authorization: Bearer $token") }
    }
    $arguments += "http://127.0.0.1:11435/api/lucid$Path"
    $code = [string](& curl.exe @arguments 2>$null)
    $body = $null
    if (Test-Path $outFile) {
        try { $body = Get-Content -Raw $outFile | ConvertFrom-Json } catch { }
    }
    return @{ Code = $code; Body = $body }
}

try {
    Record "started=$(Get-Date -Format o)"

    # Smart App Control cannot be switched off in the running session; the
    # policy only takes effect after a boot. If it is on here, turn it off,
    # leave a marker in the mapped log folder and reboot the sandbox once. The
    # LogonCommand runs this script again after the reboot. A host-side run
    # removes the marker before launching, so the gate is per sandbox start.
    $marker = 'C:\tc-logs\helper-reboot-marker.txt'
    $ciOn = $false
    try {
        $ci = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -ErrorAction SilentlyContinue
        if ($null -ne $ci) { $ciOn = ($ci.VerifiedAndReputablePolicyState -ne 0) }
    }
    catch { }
    if ($ciOn -and -not (Test-Path $marker)) {
        try {
            Set-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -Name VerifiedAndReputablePolicyState -Value 0 -Type DWord -ErrorAction SilentlyContinue
            & "$env:SystemRoot\System32\CiTool.exe" -UpdatePolicy 2>&1 | Out-Null
        }
        catch { }
        Set-Content -Path $marker -Value 'rebooted' -Encoding ASCII
        Record 'phase=rebooting_to_apply_ci_policy'
        Start-Process -FilePath 'shutdown.exe' -ArgumentList '/r', '/t', '5' -WindowStyle Hidden | Out-Null
        return
    }
    try {
        Start-Process -FilePath 'powershell.exe' -WindowStyle Hidden -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', 'C:\tc-test\sandbox-watchdog.ps1',
            '-Minutes', '30', '-ResultFile', $Result
        ) | Out-Null
        Record 'watchdog=started'
    }
    catch { Record "watchdog_error=$($_.Exception.Message)" }

    # --- Code Integrity state (diagnostic; the installer is unsigned here) ---
    try {
        $ci = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -ErrorAction SilentlyContinue
        Record "ci_state_before=$($ci.VerifiedAndReputablePolicyState)"
        Set-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -Name VerifiedAndReputablePolicyState -Value 0 -Type DWord -ErrorAction SilentlyContinue
        & "$env:SystemRoot\System32\CiTool.exe" -UpdatePolicy 2>&1 | Out-Null
        $ci2 = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -ErrorAction SilentlyContinue
        Record "ci_state_after=$($ci2.VerifiedAndReputablePolicyState)"
        # Give the policy refresh a moment to take effect before the installer.
        if ($ci.VerifiedAndReputablePolicyState -ne 0) { Start-Sleep -Seconds 20 }
    }
    catch { Record "ci_error=$($_.Exception.Message)" }

    # --- Install as a helper ------------------------------------------------
    $installer = Get-ChildItem 'C:\tc-out' -Filter 'TownCompute-Setup-*.exe' |
        Where-Object { $_.Name -notlike '*inner*' } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $installer) { throw 'no installer in C:\tc-out' }
    Record "installer=$($installer.Name) sha256=$((Get-FileHash $installer.FullName -Algorithm SHA256).Hash.ToLower())"
    $local = 'C:\TownCompute-Setup.exe'
    Copy-Item $installer.FullName $local -Force
    # Smart App Control can refuse a fresh unsigned file for a few seconds
    # after the policy is switched off; retry instead of failing the run.
    $install = $null
    for ($attempt = 1; $attempt -le 6; $attempt++) {
        try {
            $install = Run-Bounded $local @(
                '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/MODE=helper', '/LOG=C:\install.log'
            ) 900000 "install_attempt$attempt"
            break
        }
        catch {
            if ($attempt -eq 6 -or $_.Exception.Message -notmatch 'Application Control') { throw }
            Start-Sleep -Seconds 15
        }
    }
    Record "install_exit=$(if ($install) { $install.ExitCode } else { 'timeout' })"
    if (Test-Path 'C:\install.log') { Copy-Item 'C:\install.log' 'C:\tc-logs\install-helper.log' -Force }
    foreach ($name in 'TownCompute-configure.log', 'TownCompute-hubctl.log') {
        $path = Join-Path 'C:\ProgramData' $name
        if (Test-Path $path) { Copy-Item $path (Join-Path 'C:\tc-logs' "helper-$name") -Force }
    }

    $envFile = 'C:\ProgramData\TownCompute\config\hub.env'
    Record "hub_env_exists=$(Test-Path $envFile)"
    $mode = ''
    if (Test-Path $envFile) {
        $modeLine = Get-Content $envFile | Where-Object { $_ -match '^TOWNCOMPUTE_MODE=' } | Select-Object -First 1
        if ($modeLine) { $mode = ($modeLine -split '=', 2)[1].Trim() }
    }
    Record "mode=$mode"

    # Copy the hub logs now: a failed LUCID start leaves its reason there, and
    # the uninstall at the end would remove them.
    $hubLogDir = 'C:\ProgramData\TownCompute\logs'
    if (Test-Path $hubLogDir) {
        New-Item -ItemType Directory -Force 'C:\tc-logs\hub-logs-helper' | Out-Null
        Copy-Item (Join-Path $hubLogDir '*') 'C:\tc-logs\hub-logs-helper' -Recurse -Force -ErrorAction SilentlyContinue
    }
    $taskInfo = Get-ScheduledTaskInfo -TaskName TownComputeHub -ErrorAction SilentlyContinue
    Record "task_exit_code=$(if ($taskInfo) { $taskInfo.LastTaskResult } else { 'none' })"

    # --- Helper shape -------------------------------------------------------
    if (-not (Wait-Port 11435 90)) { Record 'lucid_wait=timeout' }
    $pgService = Get-Service -Name TownComputePostgres -ErrorAction SilentlyContinue
    $pgListening = Test-Port 5545
    Record "postgres_service=$(if ($pgService -or $pgListening) { 'present' } else { 'absent' })"
    $serviceProcess = Get-Process -Name 'towncompute-service' -ErrorAction SilentlyContinue
    $dashboardListening = Test-Port 8090
    Record "towncompute_service=$(if ($serviceProcess -or $dashboardListening) { 'present' } else { 'absent' })"
    $lucidListening = Test-Port 11435
    Record "lucid_running=$lucidListening"
    $task = Get-ScheduledTask -TaskName TownComputeHub -ErrorAction SilentlyContinue
    Record "boot_task=$(if ($task) { $task.State } else { 'missing' })"

    # Diagnostic only: if the supervisor did not bring LUCID up, run it by hand
    # (bounded) and keep its output, so a failure is explained instead of lost.
    if (-not (Test-Port 11435)) {
        $hostScript = 'C:\Program Files\TownCompute\scripts\hub-host.ps1'
        if (Test-Path $hostScript) {
            $hostArg = '"{0}"' -f $hostScript
            $manual = Start-Process -FilePath 'powershell.exe' -PassThru -WindowStyle Hidden `
                -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $hostArg) `
                -RedirectStandardOutput 'C:\tc-logs\hub-host-manual.out' `
                -RedirectStandardError 'C:\tc-logs\hub-host-manual.err' -ErrorAction SilentlyContinue
            Start-Sleep -Seconds 25
            Record "manual_lucid_running=$(Test-Port 11435)"
            if ($manual -and -not $manual.HasExited) {
                New-Item -ItemType File -Force 'C:\ProgramData\TownCompute\run\stop.flag' | Out-Null
                if (-not $manual.WaitForExit(30000)) {
                    & taskkill.exe /PID $manual.Id /T /F 2>$null | Out-Null
                }
            }
            Remove-Item 'C:\ProgramData\TownCompute\run\stop.flag' -Force -ErrorAction SilentlyContinue
            if (Test-Path $hubLogDir) {
                Copy-Item (Join-Path $hubLogDir '*') 'C:\tc-logs\hub-logs-helper' -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    }

    # --- Engine ready (the node.toml fix) -----------------------------------
    $runtime = Get-LucidJson '/runtime' 'runtime'
    $runtimeStatus = ''
    $runtimePath = ''
    $runtimeSha = ''
    if ($runtime.Body -and $runtime.Body.runtime) {
        $runtimeStatus = [string]$runtime.Body.runtime.status
        $runtimePath = [string]$runtime.Body.runtime.pinned_path
        $runtimeSha = [string]$runtime.Body.runtime.pinned_sha256
    }
    Record "lucid_runtime_http=$($runtime.Code) lucid_runtime_status=$runtimeStatus"
    Record "engine_ready=$($runtimeStatus -eq 'ready')"
    Record "engine_path=$runtimePath"
    Record "engine_sha256=$runtimeSha"

    # --- Status command -----------------------------------------------------
    $hubctl = 'C:\Program Files\TownCompute\scripts\hubctl.ps1'
    $statusText = ''
    $statusFile = 'C:\tc-logs\status-output.txt'
    Remove-Item $statusFile -ErrorAction SilentlyContinue
    if (Test-Path $hubctl) {
        $statusText = (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $hubctl status 2>&1 | Out-String)
        Set-Content -Path $statusFile -Value $statusText -Encoding UTF8
    }
    Record "status_has_mode=$([bool]($statusText -match "(?m)^mode:\s+helper"))"
    Record "status_has_engine=$([bool]($statusText -match "(?m)^engine:\s+ready"))"
    Record "status_has_circle=$([bool]($statusText -match "(?m)^circle:\s+(\d+ approved peers linked \(\d+ computers seen\)|\d+ peers)"))"

    # --- An invalid join code gives a plain error ---------------------------
    $joinText = ''
    $joinExit = 'none'
    if (Test-Path $hubctl) {
        $joinText = (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $hubctl join 'lucid://join/not-a-real-code' 2>&1 | Out-String).Trim()
        $joinExit = $LASTEXITCODE
    }
    Record "join_invalid_exit=$joinExit"
    Record "join_invalid_code_message=$($joinText -replace "`r?`n", ' ' | ForEach-Object { if ($_.Length -gt 300) { $_.Substring(0, 300) } else { $_ } })"

    # --- Peer-to-peer firewall rule ----------------------------------------
    $lucidRule = Get-NetFirewallRule -DisplayName 'TownCompute LUCID' -ErrorAction SilentlyContinue
    $p2pPorts = @()
    if ($lucidRule) { $p2pPorts = @(($lucidRule | Get-NetFirewallPortFilter).LocalPort) }
    Record "p2p_firewall_rule=$([bool]$lucidRule) enabled=$(if ($lucidRule) { $lucidRule.Enabled } else { 'missing' }) ports=$($p2pPorts -join ',')"
    Record "p2p_firewall_rule_ok=$([bool]($lucidRule -and $lucidRule.Enabled -eq 'True' -and ($p2pPorts -contains '4002')))"
    $serviceRule = Get-NetFirewallRule -DisplayName 'TownCompute service' -ErrorAction SilentlyContinue
    Record "dashboard_firewall_rule=$(if ($serviceRule) { 'present' } else { 'absent' })"

    # --- Uninstall ----------------------------------------------------------
    $uninstaller = 'C:\Program Files\TownCompute\unins000.exe'
    $uninstall = $null
    if (Test-Path $uninstaller) {
        $uninstall = Run-Bounded $uninstaller @(
            '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/REMOVEDATA=1'
        ) 300000 'uninstall'
    }
    Record "uninstall_exit=$(if ($uninstall) { $uninstall.ExitCode } elseif (-not (Test-Path $uninstaller)) { 'uninstaller-missing' } else { 'timeout' })"
    Record "uninstall_program_files_gone=$(Wait-ProgramFilesGone 60)"
    Record "uninstall_data_gone=$(-not (Test-Path 'C:\ProgramData\TownCompute'))"
    Record "uninstall_service=$([bool](Get-Service -Name TownComputePostgres -ErrorAction SilentlyContinue))"
    Record "uninstall_task=$([bool](Get-ScheduledTask -TaskName TownComputeHub -ErrorAction SilentlyContinue))"
    Record "uninstall_p2p_firewall_rule=$([bool](Get-NetFirewallRule -DisplayName 'TownCompute LUCID' -ErrorAction SilentlyContinue))"
    Record "uninstall_lucid_port_open=$(Test-Port 11435)"

    # Facts alone used to decide nothing: unless an exception fired the run said
    # RESULT=done. Assert the facts that define a working helper install.
    $checks = [ordered]@{
        install_exit_0             = [bool]($install -and $install.ExitCode -eq 0)
        mode_helper                = ($mode -eq 'helper')
        postgres_absent            = (-not $pgService -and -not $pgListening)
        service_absent             = (-not $serviceProcess -and -not $dashboardListening)
        lucid_listening            = $lucidListening
        engine_ready               = ($runtimeStatus -eq 'ready')
        status_helper              = [bool]($statusText -match '(?m)^mode:\s+helper')
        join_invalid_rejected      = ($joinExit -ne 0 -and $joinExit -ne 'none')
        p2p_rule_ok                = [bool]($lucidRule -and $lucidRule.Enabled -eq 'True' -and ($p2pPorts -contains '4002'))
        dashboard_rule_absent      = (-not $serviceRule)
        uninstall_exit_0           = [bool]($uninstall -and $uninstall.ExitCode -eq 0)
        uninstall_program_files_gone = (Wait-ProgramFilesGone 60)
        uninstall_data_gone        = (-not (Test-Path 'C:\ProgramData\TownCompute'))
        uninstall_service_gone     = (-not (Get-Service -Name TownComputePostgres -ErrorAction SilentlyContinue))
        uninstall_task_gone        = (-not (Get-ScheduledTask -TaskName TownComputeHub -ErrorAction SilentlyContinue))
        uninstall_p2p_rule_gone    = (-not (Get-NetFirewallRule -DisplayName 'TownCompute LUCID' -ErrorAction SilentlyContinue))
    }
    $failedChecks = @($checks.Keys | Where-Object { -not $checks[$_] })
    foreach ($name in $checks.Keys) { Record "assert_${name}=$($checks[$name])" }
    if ($failedChecks.Count -gt 0) {
        Record "failed_checks=$($failedChecks -join ',')"
        Record 'RESULT=failed'
    }
    else {
        Record 'RESULT=done'
    }
}
catch {
    Record "ERROR=$($_.Exception.Message)"
    Record "ERROR_POSITION=$($_.InvocationInfo.PositionMessage)"
    Record 'RESULT=failed'
}

Start-Process -FilePath 'shutdown.exe' -ArgumentList '/s', '/t', '5' -WindowStyle Hidden | Out-Null
