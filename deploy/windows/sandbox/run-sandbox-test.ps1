# Runs inside Windows Sandbox (mapped folders only):
#   C:\tc-out   read-only  built installer
#   C:\tc-test  read-only  this script
#   C:\tc-logs  read-write results and logs
#
# Installs the hub silently, checks the Postgres service, the boot task, ports
# 8090/11435, the dashboard, wizard step 1, machines reachability and the plain
# AI error, stops and starts the hub, then uninstalls twice (keep data, remove
# data). Every fact goes to C:\tc-logs\sandbox-result.txt as name=value lines.

$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
$Result = 'C:\tc-logs\sandbox-result.txt'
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

function Wait-Http([string]$Url, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        try {
            $response = Invoke-WebRequest -Uri $Url -UseBasicParsing -TimeoutSec 10
            if ($response.StatusCode -ge 200 -and $response.StatusCode -lt 500) { return $response }
        }
        catch {
            if ($_.Exception.Response -and [int]$_.Exception.Response.StatusCode -ge 200) {
                return $_.Exception.Response
            }
        }
        Start-Sleep -Seconds 5
    }
    return $null
}

function Wait-ProgramFilesGone([int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Test-Path 'C:\Program Files\TownCompute') -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 2
    }
    return -not (Test-Path 'C:\Program Files\TownCompute')
}

function Install-Hub([string]$Path) {
    $local = 'C:\TownCompute-Setup.exe'
    Copy-Item $Path $local -Force
    $install = Start-Process -FilePath $local -Wait -PassThru -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/LOG=C:\install.log'
    )
    return $install.ExitCode
}

function Record-Logs([string]$Tag) {
    if (Test-Path 'C:\install.log') { Copy-Item 'C:\install.log' "C:\tc-logs\install-$Tag.log" -Force }
    foreach ($name in 'TownCompute-configure.log', 'TownCompute-hubctl.log') {
        $path = Join-Path 'C:\ProgramData' $name
        if (Test-Path $path) { Copy-Item $path (Join-Path 'C:\tc-logs' "$Tag-$name") -Force }
    }
    $hubLogs = 'C:\ProgramData\TownCompute\logs'
    if (Test-Path $hubLogs) {
        New-Item -ItemType Directory -Force "C:\tc-logs\hub-logs-$Tag" | Out-Null
        Copy-Item (Join-Path $hubLogs '*') "C:\tc-logs\hub-logs-$Tag" -Recurse -Force -ErrorAction SilentlyContinue
    }
}

try {
    Record "started=$(Get-Date -Format o)"

    # --- Code Integrity state (diagnostic; the installer is unsigned here) ---
    try {
        $ci = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -ErrorAction SilentlyContinue
        Record "ci_state_before=$($ci.VerifiedAndReputablePolicyState)"
        Set-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -Name VerifiedAndReputablePolicyState -Value 0 -Type DWord -ErrorAction SilentlyContinue
        & "$env:SystemRoot\System32\CiTool.exe" -UpdatePolicy 2>&1 | Out-Null
        $ci2 = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -ErrorAction SilentlyContinue
        Record "ci_state_after=$($ci2.VerifiedAndReputablePolicyState)"
    }
    catch { Record "ci_error=$($_.Exception.Message)" }

    # --- Install ------------------------------------------------------------
    $installer = Get-ChildItem 'C:\tc-out' -Filter 'TownCompute-Setup-*.exe' |
        Where-Object { $_.Name -notlike '*inner*' } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $installer) { throw 'no installer in C:\tc-out' }
    Record "installer=$($installer.Name) size=$($installer.Length) sha256=$((Get-FileHash $installer.FullName -Algorithm SHA256).Hash.ToLower())"
    $isAdmin = (New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    Record "sandbox_admin=$isAdmin"

    Record "install_exit=$(Install-Hub $installer.FullName)"
    Record-Logs 'install1'
    Record "install_error_log=$((Get-Content 'C:\tc-logs\install-install1.log' -ErrorAction SilentlyContinue | Select-String 'Error|failed|exception' | Select-Object -First 5) -join ' | ')"

    # --- Hub came up --------------------------------------------------------
    $status = Wait-Http "$Base/setup/status" 600
    Record "hub_setup_status=$(if ($status) { $status.StatusCode } else { 'timeout' })"
    if ($status) { Record "hub_setup_body=$($status.Content)" }
    $pgService = Get-Service -Name TownComputePostgres -ErrorAction SilentlyContinue
    Record "postgres_service=$(if ($pgService) { $pgService.Status } else { 'missing' })"
    $task = Get-ScheduledTask -TaskName TownComputeHub -ErrorAction SilentlyContinue
    Record "boot_task=$(if ($task) { $task.State } else { 'missing' })"
    Record "port_8090=$(Test-Port 8090) port_11435=$(Test-Port 11435) port_5545=$(Test-Port 5545)"
    $firewall = Get-NetFirewallRule -DisplayName 'TownCompute service' -ErrorAction SilentlyContinue
    Record "firewall_rule=$(if ($firewall) { "$($firewall.Enabled)/$($firewall.Profile)" } else { 'missing' })"
    $envFile = 'C:\ProgramData\TownCompute\config\hub.env'
    Record "hub_env_exists=$(Test-Path $envFile)"

    # --- Dashboard ----------------------------------------------------------
    $page = Invoke-WebRequest -Uri "$Base/" -UseBasicParsing -TimeoutSec 30
    Record "dashboard_status=$($page.StatusCode) bytes=$($page.Content.Length) has_root=$($page.Content -match 'id=.root.')"
    $setupPage = Invoke-WebRequest -Uri "$Base/setup" -UseBasicParsing -TimeoutSec 30
    Record "setup_page_status=$($setupPage.StatusCode)"

    # --- Wizard step 1 (org + admin) ---------------------------------------
    $session = $null
    $setup = Invoke-WebRequest -Uri "$Base/setup" -Method Post -ContentType 'application/json' `
        -Body (@{
            org_name = 'Sandbox Library'
            name     = 'Sandbox Admin'
            email    = 'admin@sandbox.test'
            password = 'sandbox-admin-password-1'
        } | ConvertTo-Json) -SessionVariable session -UseBasicParsing
    Record "wizard_step1_status=$($setup.StatusCode)"

    # --- Machines reachable -------------------------------------------------
    $machines = Invoke-RestMethod -Uri "$Base/admin/machines" -WebSession $session -TimeoutSec 60
    Record "machines_reachable=$($machines.reachable)"
    if ($machines.message) { Record "machines_message=$($machines.message)" }

    # --- Chat with no model: plain error, never a 500 ----------------------
    $chatBody = @{
        model    = 'phi4-mini:latest'
        messages = @(@{ role = 'user'; content = 'Hello from the Windows hub sandbox test.' })
    } | ConvertTo-Json -Depth 5
    $chatStatus = 'none'; $chatText = ''
    try {
        $chat = Invoke-WebRequest -Uri "$Base/v1/chat/completions" -Method Post -WebSession $session `
            -ContentType 'application/json' -Body $chatBody -UseBasicParsing -TimeoutSec 180
        $chatStatus = $chat.StatusCode; $chatText = $chat.Content
    }
    catch {
        $response = $_.Exception.Response
        if ($response) {
            $chatStatus = [int]$response.StatusCode
            # Windows PowerShell keeps the error body in ErrorDetails.
            if ($_.ErrorDetails -and $_.ErrorDetails.Message) {
                $chatText = $_.ErrorDetails.Message
            }
            else {
                try {
                    $reader = New-Object System.IO.StreamReader($response.GetResponseStream())
                    $chatText = $reader.ReadToEnd()
                }
                catch { $chatText = $_.Exception.Message }
            }
        }
        else { $chatText = $_.Exception.Message }
    }
    $chatFirst = [string]$chatText
    if ($chatFirst.Length -gt 160) { $chatFirst = $chatFirst.Substring(0, 160) }
    Record "chat_status=$chatStatus"
    Record "chat_body_first160=$($chatFirst -replace "`r?`n", ' ')"
    Record "chat_is_plain_error=$(($chatStatus -ne 500) -and ($chatText -notmatch 'null'))"
    Record-Logs 'running'

    # --- Stop and start -----------------------------------------------------
    $hubctl = 'C:\Program Files\TownCompute\scripts\hubctl.ps1'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $hubctl stop | Out-Null
    Start-Sleep 5
    Record "after_stop_8090=$(Test-Port 8090) after_stop_11435=$(Test-Port 11435) after_stop_5545=$(Test-Port 5545)"
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $hubctl start | Out-Null
    $back = Wait-Http "$Base/setup/status" 300
    Record "after_start_8090=$(Test-Port 8090) after_start_11435=$(Test-Port 11435) after_start_http=$(if ($back) { $back.StatusCode } else { 'timeout' })"

    # --- Uninstall, keep data ----------------------------------------------
    $uninstaller = 'C:\Program Files\TownCompute\unins000.exe'
    $sig = Get-AuthenticodeSignature $uninstaller
    Record "uninstaller_signature=$($sig.Status)"
    $uninstall = Start-Process -FilePath $uninstaller -Wait -PassThru -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
    )
    Record "uninstall_keep_exit=$($uninstall.ExitCode)"
    Record "uninstall_keep_program_files_gone=$(Wait-ProgramFilesGone 60)"
    Record "uninstall_keep_data_kept=$(Test-Path 'C:\ProgramData\TownCompute')"
    Record "uninstall_keep_service=$([bool](Get-Service -Name TownComputePostgres -ErrorAction SilentlyContinue))"
    Record "uninstall_keep_task=$([bool](Get-ScheduledTask -TaskName TownComputeHub -ErrorAction SilentlyContinue))"

    # --- Reinstall, then uninstall and remove data -------------------------
    Record "reinstall_exit=$(Install-Hub $installer.FullName)"
    Record-Logs 'install2'
    $again = Wait-Http "$Base/setup/status" 600
    Record "reinstall_hub_up=$(if ($again) { $again.StatusCode } else { 'timeout' })"
    $uninstall2 = Start-Process -FilePath 'C:\Program Files\TownCompute\unins000.exe' -Wait -PassThru -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/REMOVEDATA=1'
    )
    Record "uninstall_remove_exit=$($uninstall2.ExitCode)"
    Record "uninstall_remove_program_files_gone=$(Wait-ProgramFilesGone 60)"
    Record "uninstall_remove_data_gone=$(-not (Test-Path 'C:\ProgramData\TownCompute'))"
    Record "uninstall_remove_service=$([bool](Get-Service -Name TownComputePostgres -ErrorAction SilentlyContinue))"
    Record "uninstall_remove_task=$([bool](Get-ScheduledTask -TaskName TownComputeHub -ErrorAction SilentlyContinue))"

    Record 'RESULT=done'
}
catch {
    Record "ERROR=$($_.Exception.Message)"
    Record "ERROR_POSITION=$($_.InvocationInfo.PositionMessage)"
    Record 'RESULT=failed'
}

# Shut this sandbox down cleanly; results are already on the mapped folder.
Start-Process -FilePath 'shutdown.exe' -ArgumentList '/s', '/t', '5' -WindowStyle Hidden | Out-Null
