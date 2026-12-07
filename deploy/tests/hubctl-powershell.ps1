# Checks for hubctl.ps1 that need no installed hub:
#   - start waits on the HTTPS port the wizard saved, not only BIND_ADDR (OPS-1)
#   - the Start/Stop shortcuts request elevation (OPS-9)
#   - a corrupt pid file is ignored instead of throwing (OPS-10)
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
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

exit $failures
