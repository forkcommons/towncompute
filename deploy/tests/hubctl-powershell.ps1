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
    Sync-HubFirewallRule 8090 0 $true
    Check 'a hub only this computer reaches gets no firewall rule' 0 @($global:netshCalls | Where-Object { $_ -match 'add rule' }).Count
    Check 'and the rules an earlier version added go' 2 @($global:netshCalls | Where-Object { $_ -match 'delete rule' }).Count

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

    # --- B2: the automatic offer waits for the engine's model import ---------
    # LUCID opens its API before it imports its model files, so -Auto must poll
    # /models and offer a model as soon as it appears.
    $emptyModels = [pscustomobject]@{
        pool   = [pscustomobject]@{ cluster_enabled = $false }
        models = @()
    }
    $importedModels = [pscustomobject]@{
        pool   = [pscustomobject]@{ cluster_enabled = $false }
        models = @(
            [pscustomobject]@{ name = 'granite4.2-3b'; on_device = $true; source = 'local'; available_locally = $true; fits_local = $true },
            [pscustomobject]@{ name = 'too-big'; on_device = $true; source = 'local'; available_locally = $true; fits_local = $false }
        )
    }
    function global:Get-LucidControl {
        [CmdletBinding()]
        param([string]$Path)
        if ($Path -eq '/models') {
            $global:modelPolls++
            $index = $global:modelPolls - 1
            if ($index -ge $global:pollResponses.Count) { $index = $global:pollResponses.Count - 1 }
            return $global:pollResponses[$index]
        }
        return $null
    }
    function global:Test-LucidApi { return $true }
    function global:Test-Joined { return $true }
    $env:TOWNCOMPUTE_OFFER_POLL_SECONDS = '0'
    $env:TOWNCOMPUTE_OFFER_WAIT_SECONDS = '20'
    $script:Mode = 'helper'

    $modelDir = Join-Path $tmp 'models'
    New-Item -ItemType Directory -Path $modelDir | Out-Null
    Set-Content -Path (Join-Path $modelDir 'granite4.2-3b.gguf') -Value ''
    Set-Content -Path (Join-Path $modelDir 'too-big.gguf') -Value ''
    $script:envValues = @{ TOWNCOMPUTE_MODEL_DIR = $modelDir }

    $global:pollResponses = @($emptyModels, $emptyModels, $importedModels)
    $global:modelPolls = 0
    $global:provided = @()
    # $auto would collide with the dot-sourced script's [switch]$Auto parameter.
    $autoResult = @(Invoke-OfferModels ([bool]$true) 6>&1)
    $autoOut = @($autoResult | Where-Object { $_ -is [string] })
    $autoMessages = @($autoResult | Where-Object { $_ -isnot [string] } | ForEach-Object { [string]$_ })
    Check 'the automatic offer polls until the model import finishes' 3 $global:modelPolls
    Check 'the model that appears after two empty polls is offered once' 'granite4.2-3b' ($global:provided -join ',')
    Check 'the offered model is listed in the summary' $true `
        ([bool]($autoOut -match 'This computer offers: granite4\.2-3b'))
    Check 'a model that is too large is reported once while polling' 1 `
        (@($autoMessages | Where-Object { $_ -match 'Not offered: too-big is larger than this computer can run\.' }).Count)
    Remove-Item Env:TOWNCOMPUTE_OFFER_POLL_SECONDS, Env:TOWNCOMPUTE_OFFER_WAIT_SECONDS -ErrorAction SilentlyContinue

    # A split model counts once and a vision projector is not a model.
    $splitDir = Join-Path $tmp 'split-models'
    New-Item -ItemType Directory -Path $splitDir | Out-Null
    foreach ($name in @('model-00001-of-00002.gguf', 'model-00002-of-00002.gguf', 'mmproj-model.gguf', 'single.gguf')) {
        Set-Content -Path (Join-Path $splitDir $name) -Value ''
    }
    $script:envValues = @{ TOWNCOMPUTE_MODEL_DIR = $splitDir }
    Check 'a split model counts once and a vision projector is not counted' 2 (Get-ModelFileCount)

    # --- B3: the time limit stops the wait and reports what was offered ------
    $oneModel = [pscustomobject]@{
        pool   = [pscustomobject]@{ cluster_enabled = $false }
        models = @(
            [pscustomobject]@{ name = 'granite4.2-3b'; on_device = $true; source = 'local'; available_locally = $true; fits_local = $true }
        )
    }
    $slowDir = Join-Path $tmp 'slow-models'
    New-Item -ItemType Directory -Path $slowDir | Out-Null
    foreach ($name in @('granite4.2-3b.gguf', 'second.gguf', 'third.gguf')) {
        Set-Content -Path (Join-Path $slowDir $name) -Value ''
    }
    $script:envValues = @{ TOWNCOMPUTE_MODEL_DIR = $slowDir }
    $env:TOWNCOMPUTE_OFFER_POLL_SECONDS = '0'
    $env:TOWNCOMPUTE_OFFER_WAIT_SECONDS = '2'
    $global:pollResponses = @($oneModel)
    $global:modelPolls = 0
    $global:provided = @()
    $timeout = @(Invoke-OfferModels $true 6>&1)
    $timeoutOut = @($timeout | Where-Object { $_ -is [string] })
    Check 'the offer check stops at the time limit and names what was offered' $true `
        ([bool]($timeoutOut -match 'Offer check stopped after 10 minutes; offered: granite4\.2-3b'))
    Check 'the model found before the time limit was offered' 'granite4.2-3b' ($global:provided -join ',')
    Remove-Item Env:TOWNCOMPUTE_OFFER_POLL_SECONDS, Env:TOWNCOMPUTE_OFFER_WAIT_SECONDS -ErrorAction SilentlyContinue
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

exit $failures
