# hubctl.ps1 and hub-host.ps1 take only the join-code values that
# join-values.tsv marks "accept". No installed hub is used or changed.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\join-values-windows.ps1

$ErrorActionPreference = 'Stop'

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$scripts = Join-Path $root 'deploy\windows\scripts'
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('join-values-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$failures = 0

function Fail([string]$Label) {
    Write-Output "not ok - $Label"
    $script:failures++
}

function New-Code([string]$Json) {
    $bytes = [Text.Encoding]::UTF8.GetBytes($Json)
    return 'tcjoin1.' + [Convert]::ToBase64String($bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_')
}

try {
    # The functions only, from the file itself: no configuration is read and
    # no action runs.
    function Get-ScriptFunctions([string]$Path) {
        $ast = [System.Management.Automation.Language.Parser]::ParseFile($Path, [ref]$null, [ref]$null)
        return $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $true)
    }
    foreach ($fn in Get-ScriptFunctions (Join-Path $scripts 'hubctl.ps1')) {
        . ([scriptblock]::Create($fn.Extent.Text))
    }

    $n = 0
    foreach ($line in Get-Content -LiteralPath (Join-Path $here 'join-values.tsv')) {
        if ($line.StartsWith('#')) { continue }
        $n++
        $verdict, $field, $value = $line -split "`t", 3
        $v = @{ hub_url = 'http://10.0.0.5:8090'; bootstrap = '/ip4/10.0.0.5/tcp/4002/p2p/12D3KooWHUB'
            invitation = 'lucid://join/abc'; back_token = 'tok' }
        $v[$field] = $value
        $json = '{{"invitation":"{0}","bootstrap":["{1}"],"hub_url":"{2}","back_token":"{3}"}}' -f `
            $v.invitation, $v.bootstrap, $v.hub_url, $v.back_token
        try { [void](Read-JoinCode (New-Code $json)); $got = 'accept' }
        catch { $got = 'refuse' }
        if ($got -ne $verdict) { Fail "row $n`: $field '$value' should $verdict" }
    }
    Write-Output "$n rows read by Read-JoinCode"

    $two = '{"invitation":"lucid://join/abc","bootstrap":["/ip4/192.168.0.12/tcp/4002","/ip6/fd00::5/tcp/4002"],"hub_url":"http://192.168.0.12:8090","back_token":"tok"}'
    try {
        if (@((Read-JoinCode (New-Code $two)).bootstrap).Count -ne 2) { Fail 'two addresses are kept' }
    }
    catch { Fail "a code with two addresses is accepted: $($_.Exception.Message)" }

    # A hub always sends an address; an empty list would blank the saved ones.
    $none = '{"invitation":"lucid://join/abc","bootstrap":[],"hub_url":"http://10.0.0.5:8090","back_token":"tok"}'
    try { [void](Read-JoinCode (New-Code $none)); Fail 'a code with no address is refused' }
    catch { }

    # Set-HubEnvValue, for every caller.
    $script:EnvFile = Join-Path $tmp 'hub.env'
    foreach ($bad in @("a`nB=1", "a`rB=1", "a`0b", "a`tb")) {
        Set-Content -Path $script:EnvFile -Value 'KEEP=1' -Encoding ASCII
        try { Set-HubEnvValue 'TC_TEST_VALUE' $bad; $refused = $false }
        catch { $refused = $true }
        $now = (Get-Content -Path $script:EnvFile) -join '|'
        if (-not $refused -or $now -ne 'KEEP=1') { Fail "Set-HubEnvValue refuses control characters (file: $now)" }
    }
    Set-HubEnvValue 'TC_TEST_VALUE' 'https://10.0.0.5:8090'
    if (((Get-Content -Path $script:EnvFile) -join '|') -ne 'KEEP=1|TC_TEST_VALUE=https://10.0.0.5:8090') {
        Fail 'Set-HubEnvValue saves a plain value'
    }

    # The join itself, against a stand-in for LUCID.
    $TokenFile = Join-Path $tmp 'token'
    Set-Content -Path $TokenFile -Value 'token' -Encoding ASCII
    $env:TOWNCOMPUTE_INVITE_TRIES = '2'
    function Restart-LucidForJoin { return $true }
    # One of $script:states for each question, the last one from then on. The
    # hub is connected all the time, as the one computer the helper dials.
    function Get-LucidControl([string]$Path) {
        $now = $script:states[[Math]::Min($script:question++, $script:states.Count - 1)]
        return [pscustomobject]@{ state = 'connected'; enrollment = [pscustomobject]@{ state = $now } }
    }
    # Every look at the clock is ten seconds later.
    function Get-Date { $script:clock = $script:clock.AddSeconds(10); return $script:clock }
    $script:clock = [datetime]'2026-01-01'
    function Enable-LocalModels { return @() }
    function Start-Sleep { }
    function Write-Host($Text) { $script:said += [string]$Text }
    function Invoke-RestMethod($Uri, $Method, $ContentType, $Body, $TimeoutSec) { $script:back++; $script:sent = $Body }
    function Invoke-LucidControl([string]$Path, $Body) {
        switch ($Path) {
            '/invite/inspect' { return [pscustomobject]@{ valid = $true; mutual = $script:mutual } }
            '/enroll' { $script:enrolled = $Body; $script:enrolls++; return }
            '/invitations' {
                $script:asked++
                if ($script:asked -le $script:refusals) { throw 'This node is not serving models.' }
                return [pscustomobject]@{ invitation = 'lucid://join/mine' }
            }
        }
    }
    $plain = New-Code '{"invitation":"lucid://join/abc","bootstrap":["/ip4/10.0.0.5/tcp/4002"],"hub_url":"http://10.0.0.5:8090","back_token":"tok"}'
    foreach ($case in @(
            @{ name = 'both directions, no model'; mutual = $true; refusals = 99; asked = 0; back = 1; silent = $true }
            @{ name = 'older hub, model loads late'; mutual = $false; refusals = 1; asked = 2; back = 1; silent = $true }
            @{ name = 'older hub, no model'; mutual = $false; refusals = 99; asked = 2; back = 0; silent = $false })) {
        $script:states = @('authorized'); $script:question = 0; $script:sent = ''
        $script:said = @(); $script:back = 0; $script:asked = 0; $script:enrolled = $null
        $script:mutual = $case.mutual; $script:refusals = $case.refusals
        $ok = Invoke-OneJoin $plain
        $warned = [bool]($script:said -match "cannot use this computer's models yet")
        if (-not $ok) { Fail "$($case.name): joined ($($script:said -join ' '))" }
        if ($script:enrolled.accept_mutual -ne $true) { Fail "$($case.name): accepts trust in both directions" }
        if ($script:asked -ne $case.asked) { Fail "$($case.name): invitations asked for: $($script:asked)" }
        if ($script:back -ne $case.back) { Fail "$($case.name): hub asked back: $($script:back)" }
        if ($warned -eq $case.silent) { Fail "$($case.name): what is said: $($script:said -join ' ')" }
        if ($case.mutual -and ($script:sent | ConvertFrom-Json).joined -ne $true) { Fail "$($case.name): closes its code at the hub" }
    }

    # Joined only when the hub approves, not when it is merely connected. A join
    # that a restart dropped is sent once more.
    $script:mutual = $true
    foreach ($case in @(
            @{ states = @('pending'); joined = $false; enrolls = 1 }
            @{ states = @('pending', 'failed'); joined = $false; enrolls = 1 }
            @{ states = @('pending', 'idle', 'pending', 'authorized'); joined = $true; enrolls = 2 })) {
        $script:said = @(); $script:question = 0; $script:enrolls = 0; $script:states = $case.states
        $before = 'KEEP=1|LUCIDD_BOOTSTRAP_PEERS=/ip4/10.0.0.9/tcp/4002'
        Set-Content -Path $script:EnvFile -Value ($before -split '\|') -Encoding ASCII
        $ok = Invoke-Join $plain
        $label = $case.states -join ' '
        if ($ok -ne $case.joined) { Fail "$label`: joined is $ok" }
        if ($script:enrolls -ne $case.enrolls) { Fail "$label`: sent $($script:enrolls) time(s)" }
        $kept = (Get-Content -Path $script:EnvFile) -join '|'
        if (($kept -eq $before) -eq $case.joined) { Fail "$label`: settings afterwards: $kept" }
    }
    Remove-Item Env:TOWNCOMPUTE_INVITE_TRIES -ErrorAction SilentlyContinue

    # hub-host.ps1 gives the engine no value that is not a plain address.
    $wanted = Get-ScriptFunctions (Join-Path $scripts 'hub-host.ps1') |
        Where-Object { $_.Name -in @('Get-BootstrapArguments', 'Test-BootstrapAddress') }
    foreach ($fn in $wanted) {
        . ([scriptblock]::Create($fn.Extent.Text))
    }
    $SupervisorLog = Join-Path $tmp 'supervisor.log'
    $good = '/ip4/10.0.0.5/tcp/4002/p2p/12D3KooWHUB'
    $env:LUCIDD_BOOTSTRAP_PEERS = "$good,/ip4/10.0.0.6/tcp/4002`" --extra `"x, /dns4/hub.local/tcp/4002"
    $got = @(Get-BootstrapArguments) -join ' '
    $want = "--bootstrap-peer `"$good`" --bootstrap-peer `"/dns4/hub.local/tcp/4002`""
    if ($got -cne $want) { Fail "hub-host passes only plain addresses: $got" }

    # A line that a failed join took out of hub.env again is gone after the
    # restart too. (hub-host.ps1 keeps running and only reads the file anew.)
    $wanted = Get-ScriptFunctions (Join-Path $scripts 'hub-host.ps1') |
        Where-Object { $_.Name -in @('Import-EnvFile', 'Restart-Lucid') }
    foreach ($fn in $wanted) { . ([scriptblock]::Create($fn.Extent.Text)) }
    function Stop-Lucid { }
    function Start-Lucid { $script:startedWith = @(Get-BootstrapArguments) -join ' ' }
    $lucid = $null
    $RestartFlag = Join-Path $tmp 'restart.flag'
    $EnvFile = $script:EnvFile
    $env:LUCIDD_BOOTSTRAP_PEERS = $good
    Set-Content -Path $EnvFile -Value 'TOWNCOMPUTE_MODE=helper' -Encoding ASCII
    Restart-Lucid
    if ($script:startedWith) { Fail "a restart forgets an address that is no longer in hub.env: $($script:startedWith)" }
    Set-Content -Path $EnvFile -Value "LUCIDD_BOOTSTRAP_PEERS=$good" -Encoding ASCII
    Restart-Lucid
    if ($script:startedWith -cne "--bootstrap-peer `"$good`"") { Fail "a restart uses the saved address: $($script:startedWith)" }
    Remove-Item Env:LUCIDD_BOOTSTRAP_PEERS, Env:TOWNCOMPUTE_MODE -ErrorAction SilentlyContinue
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures -ne 0) {
    Write-Output "$failures check(s) failed"
    exit 1
}
Write-Output 'all join-value checks passed'
exit 0
