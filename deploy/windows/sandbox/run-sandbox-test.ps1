# Runs inside Windows Sandbox (mapped folders only):
#   C:\tc-out   read-only  built installer
#   C:\tc-test  read-only  this script
#   C:\tc-logs  read-write results and logs
#
# Installs the hub silently, checks the Postgres service, the boot task, ports
# 8090/11435, the dashboard, wizard steps 1-7, machines reachability and the
# plain AI error, the member invite/notice/report routes, then stops and starts
# the hub and checks that the HTTPS port the wizard saved is the one that
# answers, that the firewall rule covers it and that the quick-start sheet
# prints it. Finally uninstalls twice (keep data, remove data). Every fact goes
# to C:\tc-logs\sandbox-result.txt as name=value lines.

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

function Test-HttpsPort([int]$Port) {
    $code = Get-HttpCode "https://127.0.0.1:$Port/" -Insecure
    return ($code -and $code -ne '000')
}

# HTTP status through curl: works for plain HTTP and for a self-signed HTTPS
# certificate (with -Insecure), and never throws on 4xx/5xx.
function Get-HttpCode([string]$Url, [switch]$Insecure) {
    $arguments = @('-s', '-o', 'NUL', '-w', '%{http_code}', '--max-time', '15')
    if ($Insecure) { $arguments += '-k' }
    $arguments += $Url
    $code = & curl.exe @arguments 2>$null
    return [string]$code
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

# One API call that returns the status and the body instead of throwing.
function Invoke-Api([string]$Method, [string]$Url, $Body, $WebSession) {
    try {
        $params = @{ Uri = $Url; Method = $Method; UseBasicParsing = $true; TimeoutSec = 180 }
        if ($null -ne $Body) {
            $params.ContentType = 'application/json'
            $params.Headers = @{ Origin = ([Uri]$Url).GetLeftPart([UriPartial]::Authority) }
            $params.Body = if ($Body -is [string]) { $Body } else { $Body | ConvertTo-Json -Depth 6 }
        }
        if ($WebSession) { $params.WebSession = $WebSession }
        $r = Invoke-WebRequest @params
        return @{ Status = [int]$r.StatusCode; Content = $r.Content }
    }
    catch {
        $response = $_.Exception.Response
        $text = ''
        if ($_.ErrorDetails -and $_.ErrorDetails.Message) { $text = $_.ErrorDetails.Message }
        elseif ($response) {
            try {
                $reader = New-Object System.IO.StreamReader($response.GetResponseStream())
                $text = $reader.ReadToEnd()
            }
            catch { $text = $_.Exception.Message }
        }
        else { $text = $_.Exception.Message }
        $status = if ($response) { [int]$response.StatusCode } else { 'none' }
        return @{ Status = $status; Content = $text }
    }
}

# Start a process and never wait longer than TimeoutMs. On timeout the whole
# process tree is killed and "<Tag>_timeout=True" is recorded. Returns the
# Process object, or $null when it timed out.
function Run-Bounded([string]$FilePath, [string[]]$Arguments, [int]$TimeoutMs, [string]$Tag) {
    $p = Start-Process -FilePath $FilePath -ArgumentList $Arguments -PassThru -WindowStyle Hidden -ErrorAction Stop
    if (-not $p.WaitForExit($TimeoutMs)) {
        & taskkill.exe /PID $p.Id /T /F 2>$null | Out-Null
        Record "${Tag}_timeout=True"
        return $null
    }
    return $p
}

# Run the Start-menu launcher with the print-url test mode (never a real
# browser), bounded so a stuck child can never hold the whole run. The launcher
# writes the URL it would open into the phase log folder.
function Get-LauncherUrl([string]$Launcher, [string]$Tag) {
    $urlFile = "C:\tc-logs\shortcut-url-$Tag.txt"
    Remove-Item $urlFile -ErrorAction SilentlyContinue
    if (-not (Test-Path $Launcher)) {
        Record "shortcut_${Tag}_launcher_missing=True"
        return ''
    }
    $env:TOWNCOMPUTE_OPEN_DASHBOARD_PRINT_URL = $urlFile
    try {
        # No output redirection: the URL comes from the file, and a redirected
        # pipe held open by a child is one more way to block the run.
        $p = Start-Process -FilePath 'cmd.exe' -ArgumentList @('/c', ('"{0}"' -f $Launcher)) `
            -PassThru -WindowStyle Hidden -ErrorAction Stop
        if (-not $p.WaitForExit(90000)) {
            & taskkill.exe /PID $p.Id /T /F 2>$null | Out-Null
            Record "shortcut_${Tag}_timeout=True"
        }
    }
    catch {
        Record "shortcut_${Tag}_error=$($_.Exception.Message)"
    }
    finally {
        Remove-Item Env:TOWNCOMPUTE_OPEN_DASHBOARD_PRINT_URL -ErrorAction SilentlyContinue
    }
    if (Test-Path $urlFile) {
        return [string]((Get-Content $urlFile | Select-Object -Last 1)).Trim()
    }
    Record "shortcut_${Tag}_no_url_file=True"
    return ''
}

function Install-Hub([string]$Path) {
    $local = 'C:\TownCompute-Setup.exe'
    Copy-Item $Path $local -Force
    # Smart App Control can refuse a fresh unsigned file for a few seconds
    # after the policy is switched off; retry instead of failing the run.
    $install = $null
    for ($attempt = 1; $attempt -le 6; $attempt++) {
        try {
            $install = Run-Bounded $local @(
                '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/LOG=C:\install.log'
            ) 900000 "install_attempt$attempt"
            break
        }
        catch {
            if ($attempt -eq 6 -or $_.Exception.Message -notmatch 'Application Control') { throw }
            Start-Sleep -Seconds 15
        }
    }
    if (-not $install) { return 'timeout' }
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

# The same rule the dashboard's quickStartUrl uses.
function Get-SheetUrl([string]$HostName, $Port, [string]$TlsMode) {
    $https = $TlsMode -eq 'cert' -or $TlsMode -eq 'self_signed'
    $scheme = if ($https) { 'https' } else { 'http' }
    $shown = if ($null -ne $Port) { [int]$Port } elseif ($https) { 443 } else { 8090 }
    $hide = ($https -and $shown -eq 443) -or ((-not $https) -and $shown -eq 80)
    if ($hide) { return "${scheme}://$HostName" }
    return "${scheme}://${HostName}:$shown"
}

try {
    Record "started=$(Get-Date -Format o)"
    # Last-resort guard: if this script itself is ever stuck somewhere, the
    # watchdog writes RESULT=timeout and shuts the sandbox down at 45 minutes.
    try {
        Start-Process -FilePath 'powershell.exe' -WindowStyle Hidden -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', 'C:\tc-test\sandbox-watchdog.ps1', '-Minutes', '45'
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

    # --- Pinned third-party build: LUCID and llama.cpp provenance -----------
    # The installed lucid folder carries SOURCE.txt from the pinned release.
    $lucidDir = 'C:\Program Files\TownCompute\lucid'
    $sourcePath = Join-Path $lucidDir 'SOURCE.txt'
    $sourceText = ''
    if (Test-Path $sourcePath) { $sourceText = Get-Content -Raw $sourcePath }
    $sourceCommit = ''
    $sourceRelease = ''
    if ($sourceText -match '(?m)^\s*commit:\s*(\S+)') { $sourceCommit = $Matches[1] }
    if ($sourceText -match '(?m)^\s*release:\s*(\S+)') { $sourceRelease = $Matches[1] }
    Record "source_file_exists=$(Test-Path $sourcePath)"
    Record "lucidd_source_commit=$sourceCommit"
    Record "source_llama_release=$sourceRelease"

    # The installed lucidd.exe must be byte-identical to the archive copy
    # mapped read-only at C:\tc-deps.
    $installedLucid = Join-Path $lucidDir 'lucidd.exe'
    $installedSha = ''
    if (Test-Path $installedLucid) {
        $installedSha = (Get-FileHash $installedLucid -Algorithm SHA256).Hash.ToLower()
    }
    $archiveLucid = 'C:\tc-deps\lucidd.exe'
    $archiveSha = ''
    if (Test-Path $archiveLucid) {
        $archiveSha = (Get-FileHash $archiveLucid -Algorithm SHA256).Hash.ToLower()
    }
    Record "lucidd_sha256=$installedSha"
    Record "lucidd_sha256_archive=$archiveSha"
    Record "lucidd_sha256_matches=$([bool]($installedSha -and $installedSha -eq $archiveSha))"

    # LUCID must start and answer its control API; the runtime tag must be the
    # pinned llama.cpp build (b12651). The control API needs the bearer token
    # the hub generated for this machine.
    $lucidToken = ''
    $tokenFile = 'C:\ProgramData\TownCompute\lucid\identity.key.control-token'
    if (Test-Path $tokenFile) { $lucidToken = ([string](Get-Content -Raw $tokenFile)).Trim() }
    Record "lucid_token_present=$([bool]$lucidToken)"
    function Get-LucidJson([string]$Path, [string]$Tag) {
        $outFile = "C:\tc-logs\lucid-$Tag.json"
        Remove-Item $outFile -ErrorAction SilentlyContinue
        $arguments = @('-s', '--max-time', '20', '-o', $outFile, '-w', '%{http_code}')
        if ($lucidToken) { $arguments += @('-H', "Authorization: Bearer $lucidToken") }
        $arguments += "http://127.0.0.1:11435/api/lucid$Path"
        $code = [string](& curl.exe @arguments 2>$null)
        $body = $null
        if (Test-Path $outFile) {
            try { $body = Get-Content -Raw $outFile | ConvertFrom-Json } catch { }
        }
        return @{ Code = $code; Body = $body }
    }
    $lucidStatus = Get-LucidJson '/status' 'status'
    Record "lucid_status_http=$($lucidStatus.Code) state=$(if ($lucidStatus.Body) { $lucidStatus.Body.state } else { '' }) active_path=$(if ($lucidStatus.Body) { $lucidStatus.Body.active_path } else { '' })"
    $lucidRuntime = Get-LucidJson '/runtime' 'runtime'
    $runtimeStatus = ''
    $runtimeTag = ''
    $runtimePath = ''
    $runtimeSha = ''
    if ($lucidRuntime.Body -and $lucidRuntime.Body.runtime) {
        $runtimeStatus = [string]$lucidRuntime.Body.runtime.status
        $runtimeTag = [string]$lucidRuntime.Body.runtime.downloadable_tag
        $runtimePath = [string]$lucidRuntime.Body.runtime.pinned_path
        $runtimeSha = [string]$lucidRuntime.Body.runtime.pinned_sha256
    }
    # Windows has no downloadable pinned asset, so downloadable_tag is null
    # here; the pinned llama.cpp release comes from the shipped SOURCE.txt and
    # /runtime proves the binary LUCID will run (status + SHA-256).
    Record "llama_runtime=$sourceRelease"
    Record "llama_runtime_source=SOURCE.txt"
    Record "llama_runtime_http=$($lucidRuntime.Code) llama_runtime_status=$runtimeStatus"
    Record "llama_runtime_downloadable_tag=$runtimeTag"
    Record "llama_runtime_pinned_path=$runtimePath"
    Record "llama_runtime_pinned_sha256=$runtimeSha"
    $archiveLlamaServer = 'C:\tc-deps\runtime\llama-server.exe'
    $archiveLlamaSha = ''
    if (Test-Path $archiveLlamaServer) {
        $archiveLlamaSha = (Get-FileHash $archiveLlamaServer -Algorithm SHA256).Hash.ToLower()
    }
    Record "llama_runtime_sha256_matches_archive=$([bool]($runtimeSha -and $runtimeSha -eq $archiveLlamaSha))"

    # --- Dashboard ----------------------------------------------------------
    $page = Invoke-WebRequest -Uri "$Base/" -UseBasicParsing -TimeoutSec 30
    Record "dashboard_status=$($page.StatusCode) bytes=$($page.Content.Length) has_root=$($page.Content -match 'id=.root.')"
    $setupPage = Invoke-WebRequest -Uri "$Base/setup" -UseBasicParsing -TimeoutSec 30
    Record "setup_page_status=$($setupPage.StatusCode)"

    # --- Start-menu shortcut launcher, before HTTPS ------------------------
    # The test env var makes the launcher write its URL to a file instead of
    # opening a browser, so the sandbox can check where the shortcut would go.
    $shortcutCmd = 'C:\Program Files\TownCompute\scripts\open-dashboard.cmd'
    Record 'phase=shortcut_before'
    Record "shortcut_launcher_exists=$(Test-Path $shortcutCmd)"
    $shortcutUrl = Get-LauncherUrl $shortcutCmd 'before'
    Record "shortcut_url_before_https=$shortcutUrl"
    Record "shortcut_status_before_https=$(Get-HttpCode $shortcutUrl -Insecure)"

    # --- Wizard step 1 (org + admin) ----------------------------------------
    # Bounded like every other API call: a stalled POST must not stop the run.
    $session = New-Object Microsoft.PowerShell.Commands.WebRequestSession
    $setup = Invoke-Api 'Post' "$Base/setup" @{
        org_name = 'Sandbox Library'
        name     = 'Sandbox Admin'
        email    = 'admin@sandbox.test'
        password = 'sandbox-admin-password-1'
    } $session
    Record "wizard_step1_status=$($setup.Status)"

    # --- Machines reachable (run 3 check) ----------------------------------
    $machines = Invoke-Api 'Get' "$Base/admin/machines" $null $session
    $machinesBody = $null
    try { $machinesBody = $machines.Content | ConvertFrom-Json } catch { }
    Record "machines_status=$($machines.Status)"
    Record "machines_reachable=$(if ($machinesBody) { $machinesBody.reachable } else { '' })"
    if ($machinesBody -and $machinesBody.message) { Record "machines_message=$($machinesBody.message)" }

    # --- Wizard step 2: the address members type ---------------------------
    # 443 is the port the wizard shows once HTTPS is on and the one HTTPS
    # should use; the service must listen there after the restart.
    $computerName = $env:COMPUTERNAME
    $step2 = Invoke-Api 'Put' "$Base/admin/setup" `
        @{ step = 3; public_host = $computerName; public_port = 443 } $session
    $step2Body = $null
    try { $step2Body = $step2.Content | ConvertFrom-Json } catch { }
    Record "wizard_step2_status=$($step2.Status)"
    Record "wizard_step2_public_host=$(if ($step2Body) { $step2Body.public_host } else { '' }) public_port=$(if ($step2Body) { $step2Body.public_port } else { '' }) step=$(if ($step2Body) { $step2Body.step } else { '' })"

    # --- Wizard step 3: make a test certificate ----------------------------
    $step3 = Invoke-Api 'Put' "$Base/admin/setup/tls" @{ mode = 'self_signed' } $session
    $step3Body = $null
    try { $step3Body = $step3.Content | ConvertFrom-Json } catch { }
    Record "wizard_step3_status=$($step3.Status) tls_mode=$(if ($step3Body) { $step3Body.tls_mode } else { '' }) restart_required=$(if ($step3Body) { $step3Body.restart_required } else { '' })"
    Record "wizard_step3_message=$(if ($step3Body) { $step3Body.message } else { $step3.Content })"
    Record "wizard_step3_cert_path=$(if ($step3Body -and $step3Body.certificate) { $step3Body.certificate.cert_path } else { '' })"
    $step3Step = Invoke-Api 'Put' "$Base/admin/setup" @{ step = 4 } $session
    Record "wizard_step3_saved_step=$($step3Step.Status)"

    # --- Wizard step 4: AI model (none expected) ---------------------------
    $step4 = Invoke-Api 'Get' "$Base/admin/models" $null $session
    $step4Body = $null
    try { $step4Body = $step4.Content | ConvertFrom-Json } catch { }
    $modelCount = if ($step4Body -and $step4Body.models) { @($step4Body.models).Count } else { 0 }
    Record "wizard_step4_status=$($step4.Status) reachable=$(if ($step4Body) { $step4Body.reachable } else { '' }) models=$modelCount member_model=$(if ($step4Body) { $step4Body.member_model } else { '' })"
    $step4Text = [string]$step4.Content
    if ($step4Text.Length -gt 200) { $step4Text = $step4Text.Substring(0, 200) }
    Record "wizard_step4_body_first200=$($step4Text -replace "`r?`n", ' ')"
    $step4Step = Invoke-Api 'Put' "$Base/admin/setup" @{ step = 5 } $session
    Record "wizard_step4_saved_step=$($step4Step.Status)"

    # --- Wizard step 5: test chat (no model: plain error) ------------------
    $step5 = Invoke-Api 'Post' "$Base/admin/setup/test-chat" @{ question = 'Hello from the setup wizard.' } $session
    $step5Text = [string]$step5.Content
    if ($step5Text.Length -gt 200) { $step5Text = $step5Text.Substring(0, 200) }
    Record "wizard_step5_status=$($step5.Status) body_first200=$($step5Text -replace "`r?`n", ' ')"
    Record "wizard_step5_is_plain_error=$(($step5.Status -ne 500) -and ($step5.Status -ne 'none') -and ($step5Text -notmatch 'null'))"

    # --- Wizard step 6: skip members and email -----------------------------
    $step6 = Invoke-Api 'Put' "$Base/admin/setup" @{ step = 7 } $session
    Record "wizard_step6_skip_status=$($step6.Status)"

    # --- Wizard step 7: quick-start sheet data -----------------------------
    $step7 = Invoke-Api 'Get' "$Base/admin/setup" $null $session
    $step7Body = $null
    try { $step7Body = $step7.Content | ConvertFrom-Json } catch { }
    Record "wizard_step7_status=$($step7.Status) step=$(if ($step7Body) { $step7Body.step } else { '' }) tls_mode=$(if ($step7Body) { $step7Body.tls_mode } else { '' })"
    Record "wizard_step7_host=$(if ($step7Body) { $step7Body.public_host } else { '' }) port=$(if ($step7Body) { $step7Body.public_port } else { '' })"
    $sheet = ''
    $sheetHost = ''
    $sheetPort = 0
    if ($step7Body) {
        $sheet = Get-SheetUrl $step7Body.public_host $step7Body.public_port $step7Body.tls_mode
        $sheetUri = [Uri]$sheet
        $sheetHost = $sheetUri.Host
        $sheetPort = if ($sheetUri.IsDefaultPort) { if ($sheetUri.Scheme -eq 'https') { 443 } else { 80 } } else { $sheetUri.Port }
    }
    Record "sheet_url=$sheet"
    Record "sheet_host=$sheetHost sheet_port=$sheetPort"
    $finish = Invoke-Api 'Put' "$Base/admin/setup" @{ completed = $true; contact = 'Sandbox Admin <admin@sandbox.test>' } $session
    Record "wizard_finish_status=$($finish.Status)"

    # --- Member invite -> accept -> notice -> report (migrations 0017/0018) --
    $invite = Invoke-Api 'Post' "$Base/admin/members/invite" `
        @{ email = 'member@sandbox.test'; display_name = 'Sandbox Member' } $session
    $inviteBody = $null
    try { $inviteBody = $invite.Content | ConvertFrom-Json } catch { }
    Record "invite_status=$($invite.Status) token_present=$([bool]($inviteBody -and $inviteBody.token))"
    # One accept call carries the session the notice and report calls need.
    $memberSession = New-Object Microsoft.PowerShell.Commands.WebRequestSession
    $acceptStatus = 'no-token'
    if ($inviteBody -and $inviteBody.token) {
        $accept = Invoke-Api 'Post' "$Base/auth/accept-member-invite" `
            @{ token = $inviteBody.token; name = 'Sandbox Member'; password = 'sandbox-member-password-1' } $memberSession
        $acceptStatus = $accept.Status
    }
    Record "member_accept_status=$acceptStatus"
    $notice = Invoke-Api 'Get' "$Base/me/notice" $null $memberSession
    $noticeBody = $null
    try { $noticeBody = $notice.Content | ConvertFrom-Json } catch { }
    Record "notice_status=$($notice.Status) version=$(if ($noticeBody) { $noticeBody.version } else { '' })"
    $noticeAccept = 'none'
    if ($noticeBody -and $null -ne $noticeBody.version) {
        $noticeAccept = (Invoke-Api 'Post' "$Base/me/accept-notice" @{ version = $noticeBody.version } $memberSession).Status
    }
    Record "notice_accept_status=$noticeAccept"
    $feedback = Invoke-Api 'Post' "$Base/feedback" `
        @{ page = '/setup'; message = 'Sandbox test report from the Windows installer run.' } $memberSession
    Record "feedback_status=$($feedback.Status)"

    # --- Chat with no model: plain error, never a 500 ----------------------
    $chatBody = @{
        model    = 'phi4-mini:latest'
        messages = @(@{ role = 'user'; content = 'Hello from the Windows hub sandbox test.' })
    } | ConvertTo-Json -Depth 5
    $chat = Invoke-Api 'Post' "$Base/v1/chat/completions" $chatBody $session
    $chatText = [string]$chat.Content
    $chatFirst = $chatText
    if ($chatFirst.Length -gt 160) { $chatFirst = $chatFirst.Substring(0, 160) }
    Record "chat_status=$($chat.Status)"
    Record "chat_body_first160=$($chatFirst -replace "`r?`n", ' ')"
    Record "chat_is_plain_error=$(($chat.Status -ne 500) -and ($chatText -notmatch 'null'))"
    Record-Logs 'running'

    # --- Stop and start: which port answers HTTPS --------------------------
    $hubctl = 'C:\Program Files\TownCompute\scripts\hubctl.ps1'
    # The script path contains spaces; Start-Process joins -ArgumentList with
    # spaces, so it must be quoted here or -File receives "C:\Program".
    $hubctlArg = '"{0}"' -f $hubctl
    $stopProc = Run-Bounded 'powershell.exe' @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $hubctlArg, 'stop') 180000 'hubctl_stop'
    Record "hubctl_stop_exit=$(if ($stopProc) { $stopProc.ExitCode } else { 'timeout' })"
    Start-Sleep 5
    Record "after_stop_8090=$(Test-Port 8090) after_stop_443=$(Test-Port 443) after_stop_11435=$(Test-Port 11435) after_stop_5545=$(Test-Port 5545)"
    # hubctl start waits up to 600 s itself; cap it just above that.
    $startProc = Run-Bounded 'powershell.exe' @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $hubctlArg, 'start') 660000 'hubctl_start'
    Record "hubctl_start_exit=$(if ($startProc) { $startProc.ExitCode } else { 'timeout' })"
    $httpsCode = 'timeout'
    $deadline = (Get-Date).AddSeconds(300)
    while ((Get-Date) -lt $deadline) {
        $code = Get-HttpCode 'https://127.0.0.1:443/setup/status' -Insecure
        if ($code -and $code -ne '000') { $httpsCode = $code; break }
        Start-Sleep -Seconds 5
    }
    Record "after_start_8090=$(Test-Port 8090) after_start_443=$(Test-Port 443) after_start_11435=$(Test-Port 11435)"
    Record "after_start_https_443=$httpsCode"
    Record "after_start_https_443_dashboard=$(Get-HttpCode 'https://127.0.0.1:443/' -Insecure)"
    Record "after_start_https_8090=$(Get-HttpCode 'https://127.0.0.1:8090/' -Insecure)"
    Record "after_start_http_8090=$(Get-HttpCode 'http://127.0.0.1:8090/')"
    Record "port_443_listening=$(Test-Port 443)"

    # --- Start-menu shortcut launcher, after HTTPS -------------------------
    $shortcutUrlAfter = Get-LauncherUrl $shortcutCmd 'after'
    Record "shortcut_url_after_https=$shortcutUrlAfter"
    Record "shortcut_status_after_https=$(Get-HttpCode $shortcutUrlAfter -Insecure)"

    # --- Firewall rule ports and the sheet --------------------------------
    $rule = Get-NetFirewallRule -DisplayName 'TownCompute service' -ErrorAction SilentlyContinue
    $ports = @()
    if ($rule) { $ports = @(($rule | Get-NetFirewallPortFilter).LocalPort) }
    Record "firewall_ports=$($ports -join ',')"
    Record "firewall_has_443=$($ports -contains '443') firewall_has_8090=$($ports -contains '8090')"
    $httpsServing = ($httpsCode -and $httpsCode -ne '000' -and $httpsCode -ne 'timeout')
    $sheetPortText = [string]$sheetPort
    Record "https_port_matches_sheet=$($httpsServing -and ($sheetPort -eq 443))"
    Record "firewall_matches_https_port=$($ports -contains $sheetPortText)"
    Record "sheet_host_matches_public_host=$([bool]($sheetHost -and $step7Body -and ($sheetHost -eq $step7Body.public_host)))"
    Record "RESULT_so_far=checked_through_https_port"

    # --- Uninstall, keep data ----------------------------------------------
    $uninstaller = 'C:\Program Files\TownCompute\unins000.exe'
    $sig = Get-AuthenticodeSignature $uninstaller
    Record "uninstaller_signature=$($sig.Status)"
    $uninstall = Run-Bounded $uninstaller @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
    ) 300000 'uninstall_keep'
    Record "uninstall_keep_exit=$(if ($uninstall) { $uninstall.ExitCode } else { 'timeout' })"
    Record "uninstall_keep_program_files_gone=$(Wait-ProgramFilesGone 60)"
    Record "uninstall_keep_data_kept=$(Test-Path 'C:\ProgramData\TownCompute')"
    Record "uninstall_keep_service=$([bool](Get-Service -Name TownComputePostgres -ErrorAction SilentlyContinue))"
    Record "uninstall_keep_task=$([bool](Get-ScheduledTask -TaskName TownComputeHub -ErrorAction SilentlyContinue))"

    # --- Reinstall, then uninstall and remove data -------------------------
    # The saved HTTPS settings survive, so the hub now listens on 443.
    Record "reinstall_exit=$(Install-Hub $installer.FullName)"
    Record-Logs 'install2'
    $again = 'timeout'
    $deadline = (Get-Date).AddSeconds(600)
    while ((Get-Date) -lt $deadline) {
        $code = Get-HttpCode 'https://127.0.0.1:443/setup/status' -Insecure
        if ($code -and $code -ne '000') { $again = $code; break }
        Start-Sleep -Seconds 5
    }
    Record "reinstall_hub_up_https_443=$again"
    $uninstall2 = Run-Bounded 'C:\Program Files\TownCompute\unins000.exe' @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/REMOVEDATA=1'
    ) 300000 'uninstall_remove'
    Record "uninstall_remove_exit=$(if ($uninstall2) { $uninstall2.ExitCode } else { 'timeout' })"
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
