# Checks for hubctl.ps1 that need no installed hub:
#   - start waits on the HTTPS port the wizard saved, not only BIND_ADDR (OPS-1)
#   - the Start/Stop shortcuts request elevation (OPS-9)
#   - a corrupt pid file is ignored instead of throwing (OPS-10)
#   - firewall rules that already match are not deleted and re-added
#   - only models on this computer that fit are offered
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\hubctl-powershell.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$hubctl = Join-Path $root 'deploy\windows\scripts\hubctl.ps1'
$text = Get-Content -LiteralPath $hubctl -Raw
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('hubctl-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$failures = 0

function Check([string]$Label, $Expected, $Actual) {
    if ("$Expected" -eq "$Actual") {
        Write-Output "ok - $Label"
    }
    else {
        Write-Output "not ok - $Label"
        Write-Output "  expected: $Expected"
        Write-Output "  actual:   $Actual"
        $script:failures++
    }
}

try {
    # Load the functions without running an action against a real install.
    $env:TOWNCOMPUTE_HUBCTL_LIB = '1'
    . $hubctl -Root $tmp
    Remove-Item Env:TOWNCOMPUTE_HUBCTL_LIB -ErrorAction SilentlyContinue

    Check 'HTTPS saved port wins over BIND_ADDR' 8443 (Select-WaitPort 8090 8443)
    Check 'BIND_ADDR is used when HTTPS is off' 8090 (Select-WaitPort 8090 0)
    Check 'an out-of-range saved port is ignored' 8090 (Select-WaitPort 8090 70000)

    # A blank or truncated pid file must not throw under -ErrorAction Stop.
    $script:RunDir = $tmp
    $script:InstallDir = $tmp
    foreach ($content in @('', 'not-a-pid', "`n")) {
        Set-Content -Path (Join-Path $tmp 'service.pid') -Value $content
        try {
            Stop-FromPidFile 'service' $tmp
            $threw = $false
        }
        catch {
            $threw = $true
        }
        Check "a corrupt pid file is ignored ('$content')" $false $threw
        Check "a corrupt pid file is removed ('$content')" $false (Test-Path (Join-Path $tmp 'service.pid'))
    }

    # The Start/Stop shortcuts run unelevated, so the script must ask for
    # elevation itself.
    Check 'hubctl re-launches elevated for start and stop' `
        $true ([bool]($text -match "Action -in @\('start', 'stop', 'update-prep'\)" -and $text -match 'Verb RunAs'))
    Check 'the start wait reads the saved HTTPS port' `
        $true ([bool]($text -match '(?s)Get-SavedHttpsPort.*Select-WaitPort'))
    Check 'the start re-opens the firewall for the saved HTTPS port' `
        $true ([bool]($text -match '(?s)Select-WaitPort.*Sync-HubFirewallRule'))

    # Automatic HTTPS saves tls_mode = 'acme'. Both hubctl filters (the saved
    # port and the dashboard url) and hub-host's service port must accept it,
    # or the shortcut falls back to http (OPS-25).
    $acmeFilter = "-in @\('cert', 'self_signed', 'acme'\)"
    Check 'the saved-port filter accepts automatic HTTPS' 2 `
        ([regex]::Matches($text, $acmeFilter)).Count
    # Dot-sourcing hubctl.ps1 overwrites $root with its own -Root parameter.
    $hubHost = Join-Path $here '..\..\deploy\windows\scripts\hub-host.ps1'
    $hubHostText = Get-Content -LiteralPath $hubHost -Raw
    Check 'hub-host accepts automatic HTTPS for the service port' 1 `
        ([regex]::Matches($hubHostText, $acmeFilter)).Count

    # --- A: firewall rules that already match are left alone -----------------
    function global:netsh {
        $global:netshCalls += @($args -join ' ')
        $global:LASTEXITCODE = 0
    }
    function global:Get-NetFirewallRule {
        [CmdletBinding()]
        param([string]$DisplayName)
        return @($global:stubRules[$DisplayName])
    }
    function global:Get-NetFirewallPortFilter {
        [CmdletBinding()]
        param($AssociatedNetFirewallRule)
        return $AssociatedNetFirewallRule.PortFilter
    }
    function global:Get-NetFirewallAddressFilter {
        [CmdletBinding()]
        param($AssociatedNetFirewallRule)
        return $AssociatedNetFirewallRule.AddressFilter
    }
    function global:Get-NetFirewallApplicationFilter {
        [CmdletBinding()]
        param($AssociatedNetFirewallRule)
        return $AssociatedNetFirewallRule.ApplicationFilter
    }
    function global:New-StubRule([string]$Name, [string]$Ports, [string]$Profile, [string]$Remote, [string]$Program) {
        return [pscustomobject]@{
            DisplayName      = $Name
            Direction        = 'Inbound'
            Action           = 'Allow'
            Profile          = $Profile
            PortFilter       = [pscustomobject]@{ Protocol = 'TCP'; LocalPort = $Ports }
            AddressFilter    = [pscustomobject]@{ RemoteAddress = $Remote }
            ApplicationFilter = [pscustomobject]@{ Program = $Program }
        }
    }

    $script:Mode = 'hub'
    $script:InstallDir = $tmp
    $serviceExe = Join-Path $tmp 'service\towncompute-service.exe'
    $svcName = 'TownCompute service'
    $pubName = 'TownCompute service (public network)'
    $matchingService = New-StubRule $svcName '443, 8090' 'Domain, Private' '' ''
    $matchingPublic = New-StubRule $pubName '8090,443' 'Public' 'LocalSubnet' $serviceExe

    $global:stubRules = @{
        $svcName = @($matchingService)
        $pubName = @($matchingPublic)
    }
    $global:netshCalls = @()
    Sync-HubFirewallRule 8090 0
    Check 'a firewall rule that already matches is not deleted and re-added' 0 $global:netshCalls.Count

    $global:stubRules = @{
        $svcName = @((New-StubRule $svcName '9999' 'private,domain' '' ''))
        $pubName = @((New-StubRule $pubName '9999' 'public' 'LocalSubnet' $serviceExe))
    }
    $global:netshCalls = @()
    Sync-HubFirewallRule 8090 0
    $adds = @($global:netshCalls | Where-Object { $_ -match 'add rule' })
    $deletes = @($global:netshCalls | Where-Object { $_ -match 'delete rule' })
    Check 'a rule with different ports is rebuilt (delete and add)' 2 $adds.Count
    Check 'the old rules are deleted before they are re-added' 2 $deletes.Count

    $global:stubRules = @{
        $svcName = @($matchingService, $matchingService)
        $pubName = @($matchingPublic, $matchingPublic)
    }
    $global:netshCalls = @()
    Sync-HubFirewallRule 8090 0
    $adds = @($global:netshCalls | Where-Object { $_ -match 'add rule' })
    Check 'two copies of a rule are rebuilt as one (delete and add)' 2 $adds.Count

    $global:stubRules = @{}
    $global:netshCalls = @()
    Sync-HubFirewallRule 8090 0
    $adds = @($global:netshCalls | Where-Object { $_ -match 'add rule' })
    Check 'a missing rule is added' 2 $adds.Count

    # --- B: offer only models on this computer that fit ----------------------
    function global:Get-LucidControl {
        [CmdletBinding()]
        param([string]$Path)
        if ($Path -eq '/models') { return $global:lucidModels }
        return $null
    }
    function global:Invoke-LucidControl([string]$Path, $Body) {
        if ($Path -eq '/provide') { $global:provided += [string]$Body.model_name }
    }

    $global:lucidModels = [pscustomobject]@{
        pool   = [pscustomobject]@{ cluster_enabled = $false }
        models = @(
            [pscustomobject]@{ name = 'here-model'; on_device = $true; source = 'local'; available_locally = $true; fits_local = $true },
            [pscustomobject]@{ name = 'network-model'; on_device = $false; source = 'network'; available_locally = $true; fits_local = $true },
            [pscustomobject]@{ name = 'toobig-model'; on_device = $true; source = 'local'; available_locally = $true; fits_local = $false },
            [pscustomobject]@{ name = 'other-computer-file'; on_device = $false; source = 'local'; available_locally = $true; fits_local = $true }
        )
    }
    $global:provided = @()
    $all = @(Enable-LocalModels 6>&1)
    $offered = @($all | Where-Object { $_ -is [string] })
    $messages = @($all | Where-Object { $_ -isnot [string] } | ForEach-Object { [string]$_ })
    Check 'only the model on this computer that fits is offered' 'here-model' ($offered -join ',')
    Check 'the offered model was sent to LUCID once' 'here-model' ($global:provided -join ',')
    Check 'a model that lives on another computer is not offered' $false ($offered -contains 'network-model')
    Check 'a model not on this computer is not offered' $false ($offered -contains 'other-computer-file')
    Check 'a model too big for this computer is reported once' 1 `
        (@($messages | Where-Object { $_ -match 'Not offered: toobig-model is larger than this computer can run\.' }).Count)

    $global:lucidModels = [pscustomobject]@{
        pool   = [pscustomobject]@{ cluster_enabled = $true }
        models = @(
            [pscustomobject]@{ name = 'pool-model'; on_device = $true; source = 'local'; available_locally = $true; fits_local = $false; fits_pool = $true }
        )
    }
    $global:provided = @()
    $offered = @(Enable-LocalModels)
    Check 'a model that fits the cluster pool is offered' 'pool-model' ($offered -join ',')
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

exit $failures
