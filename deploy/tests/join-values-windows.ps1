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
    Remove-Item Env:LUCIDD_BOOTSTRAP_PEERS -ErrorAction SilentlyContinue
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
