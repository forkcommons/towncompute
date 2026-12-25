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

# --- Put back the power and clock settings configure.ps1 changed -------------
# configure.ps1 saves the values it found in config\system-tuning.json. Restore
# them so this computer goes back to its own sleep and time settings.
$PowerSubSleep = '238c9fa8-0aad-41ed-83f4-97be242c8f20'
$PowerStandbyIdle = '29f6c1db-86da-48c5-9fdb-f2b67b1f44da'
$PowerHibernateIdle = '9d7815a6-7ee4-497e-8888-515a05f02364'
$TuningStateFile = Join-Path $Root 'config\system-tuning.json'
if (Test-Path $TuningStateFile) {
    try {
        $tuning = Get-Content -Raw -LiteralPath $TuningStateFile | ConvertFrom-Json
        if ($tuning.powerScheme -and $null -ne $tuning.standbySeconds) {
            & powercfg.exe /setacvalueindex SCHEME_CURRENT $PowerSubSleep $PowerStandbyIdle ([int]$tuning.standbySeconds) | Out-Null
            Write-Output 'TownCompute: AC standby timeout restored to its previous value.'
        }
        if ($tuning.powerScheme -and $null -ne $tuning.hibernateSeconds) {
            & powercfg.exe /setacvalueindex SCHEME_CURRENT $PowerSubSleep $PowerHibernateIdle ([int]$tuning.hibernateSeconds) | Out-Null
            Write-Output 'TownCompute: AC hibernate timeout restored to its previous value.'
        }
        if ($tuning.powerScheme) {
            & powercfg.exe /setactive SCHEME_CURRENT | Out-Null
        }
        $timeService = Get-Service -Name w32time -ErrorAction SilentlyContinue
        if ($timeService -and $tuning.w32timeStartType) {
            try {
                Set-Service -Name w32time -StartupType ([string]$tuning.w32timeStartType)
                Write-Output "TownCompute: Windows Time service startup type restored to $($tuning.w32timeStartType)."
            }
            catch { Write-Warning "could not restore the Windows Time service startup type: $($_.Exception.Message)" }
        }
        if ($timeService -and $tuning.w32timeRunning -eq $false -and $timeService.Status -eq 'Running') {
            try {
                Stop-Service -Name w32time -Force
                Write-Output 'TownCompute: Windows Time service stopped again (it was stopped before the install).'
            }
            catch { Write-Warning "could not stop the Windows Time service: $($_.Exception.Message)" }
        }
        Remove-Item -LiteralPath $TuningStateFile -Force -ErrorAction SilentlyContinue
    }
    catch {
        Write-Warning "could not restore the power and time settings: $($_.Exception.Message)"
    }
}

$ctl = Join-Path $InstallDir 'scripts\hubctl.ps1'
if (Test-Path $ctl) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $ctl stop | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "hubctl stop exited with code $LASTEXITCODE"
        $failed = $true
    }
}

# The bundled SearXNG runs out of <install>\searxng. Stop only processes whose
# executable lives under that folder, never by image name: other Python
# programs may be running.
$searxngDir = Join-Path $InstallDir 'searxng'
Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
    Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($searxngDir, [StringComparison]::OrdinalIgnoreCase) } |
    ForEach-Object { Stop-Process -Id ([int]$_.ProcessId) -Force -ErrorAction SilentlyContinue }
Remove-Item -LiteralPath (Join-Path $Root 'run\searxng.pid') -Force -ErrorAction SilentlyContinue

Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskName 'TownComputeHelperAgent' -Confirm:$false -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskName 'TownComputeHelperUpdate' -Confirm:$false -ErrorAction SilentlyContinue

$pgCtl = Join-Path $InstallDir 'postgres\bin\pg_ctl.exe'
# A helper has no database service, so there is nothing to unregister there.
if ((Test-Path $pgCtl) -and (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) {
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
