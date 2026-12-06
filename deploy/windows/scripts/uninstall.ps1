# TownCompute uninstall helper. Runs elevated before the installer removes
# files. Removes the scheduled task, the Postgres service and the firewall
# rule. Hub data (%ProgramData%\TownCompute) is kept unless -RemoveData is
# given.

param(
    [Parameter(Mandatory = $true)][string]$InstallDir,
    [switch]$RemoveData,
    [string]$Root = (Join-Path $env:ProgramData 'TownCompute')
)

$ErrorActionPreference = 'Continue'

$ServiceName = 'TownComputePostgres'
$TaskName = 'TownComputeHub'
$FirewallRule = 'TownCompute service'
$HubPublicFirewallRule = 'TownCompute service (public network)'
$LucidFirewallRule = 'TownCompute LUCID'
$LucidPublicFirewallRule = 'TownCompute LUCID (public network)'

$failed = $false

$ctl = Join-Path $InstallDir 'scripts\hubctl.ps1'
if (Test-Path $ctl) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $ctl stop | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "hubctl stop exited with code $LASTEXITCODE"
        $failed = $true
    }
}

Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue

$pgCtl = Join-Path $InstallDir 'postgres\bin\pg_ctl.exe'
if (Test-Path $pgCtl) {
    & $pgCtl unregister -N $ServiceName 2>&1 | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "pg_ctl unregister exited with code $LASTEXITCODE"
        $failed = $true
    }
}

& netsh advfirewall firewall delete rule name="$FirewallRule" | Out-Null
& netsh advfirewall firewall delete rule name="$HubPublicFirewallRule" | Out-Null
& netsh advfirewall firewall delete rule name="$LucidFirewallRule" | Out-Null
& netsh advfirewall firewall delete rule name="$LucidPublicFirewallRule" | Out-Null

if ($RemoveData -and (Test-Path $Root)) {
    Remove-Item -Path $Root -Recurse -Force -ErrorAction SilentlyContinue
    if (Test-Path $Root) {
        Write-Warning "could not remove $Root"
        $failed = $true
    }
}

if ($failed) { exit 1 }
