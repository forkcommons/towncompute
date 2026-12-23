# Checks that the boot supervisor keeps waiting while lucidd verifies its
# models instead of giving up at a fixed timeout (reboot test, Dec 6 2026):
#   - no "LUCID did not open ..." throw remains in either start path
#   - the startup wait is 20 minutes by default and injectable for this test
#   - hub mode starts the service while LUCID is still verifying
#   - helper mode waits for a slow LUCID and does not exit
#   - TOWNCOMPUTE_ENGINE=own starts the service program as the engine, and
#     taking the line out plus a restart request brings LUCID back
#   - a stop flag still ends the supervisor with exit 0
#
# The fake lucidd is a compiled listener that opens its control port after a
# delay (TOWNCOMPUTE_TEST_LUCID_DELAY_MS), so the production 20-minute wait is
# exercised in scaled-down seconds.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\hub-host-supervisor.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$hubHost = Join-Path $root 'deploy\windows\scripts\hub-host.ps1'
$hubText = Get-Content -LiteralPath $hubHost -Raw
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('hub-host-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$failures = 0
$supervisors = @()
$children = @()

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

function Get-FreePort {
    $listener = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
    $listener.Stop()
    return $port
}

function Test-Listening([int]$Port) {
    return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

function Wait-Until([scriptblock]$Condition, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 200
    }
    return [bool](& $Condition)
}

function Wait-Exit($Process, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while (-not $Process.HasExited -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 200
    }
    if (-not $Process.HasExited) { return $false }
    # Windows PowerShell fills ExitCode only after the process object waits.
    $Process.WaitForExit()
    return $true
}

function New-FakeRoot([string]$Name, [string]$Mode, [int]$LucidPort, [int]$ServicePort, [int]$PgPort) {
    $dir = Join-Path $tmp $Name
    $rootDir = Join-Path $dir 'TownCompute'
    $install = Join-Path $dir 'install'
    foreach ($path in @((Join-Path $rootDir 'config'), (Join-Path $rootDir 'logs'), (Join-Path $rootDir 'run'),
            (Join-Path $install 'lucid'), (Join-Path $install 'service'))) {
        New-Item -ItemType Directory -Path $path -Force | Out-Null
    }
    Copy-Item -LiteralPath $script:fakeExe -Destination (Join-Path $install 'lucid\lucidd.exe')
    Copy-Item -LiteralPath $script:fakeExe -Destination (Join-Path $install 'service\towncompute-service.exe')
    $envLines = @(
        "TOWNCOMPUTE_MODE=$Mode",
        "TOWNCOMPUTE_INSTALL_DIR=$install",
        "LUCIDD_PORT=$LucidPort",
        "BIND_ADDR=127.0.0.1:$ServicePort",
        "PGPORT=$PgPort"
    )
    Set-Content -LiteralPath (Join-Path $rootDir 'config\hub.env') -Value ($envLines -join "`n")
    return [pscustomobject]@{ Root = $rootDir; Run = (Join-Path $rootDir 'run'); Log = (Join-Path $rootDir 'logs\supervisor.log') }
}

# A .NET Process (not Start-Process -PassThru) so ExitCode is readable after
# the supervisor exits in Windows PowerShell.
function Start-Supervisor($Layout) {
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = 'powershell.exe'
    $startInfo.Arguments = '-NoProfile -ExecutionPolicy Bypass -File "{0}" -Root "{1}"' -f $hubHost, $Layout.Root
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $process = New-Object System.Diagnostics.Process
    $process.StartInfo = $startInfo
    [void]$process.Start()
    $script:supervisors += $process
    return $process
}

$exeSource = @'
using System;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Threading;

public static class FakeListener
{
    public static void Main(string[] args)
    {
        string exe = Path.GetFileNameWithoutExtension(Environment.GetCommandLineArgs()[0]).ToLowerInvariant();
        int port;
        int delay = 0;
        if (exe.Contains("lucid") || (args.Length > 0 && args[0] == "engine"))
        {
            port = int.Parse(Environment.GetEnvironmentVariable("LUCIDD_PORT"));
            int.TryParse(Environment.GetEnvironmentVariable("TOWNCOMPUTE_TEST_LUCID_DELAY_MS"), out delay);
        }
        else if (args.Length >= 2)
        {
            port = int.Parse(args[0]);
            int.TryParse(args[1], out delay);
        }
        else
        {
            string bind = Environment.GetEnvironmentVariable("BIND_ADDR");
            port = int.Parse(bind.Substring(bind.LastIndexOf(':') + 1));
        }
        Thread.Sleep(delay);
        var listener = new TcpListener(IPAddress.Loopback, port);
        listener.Start();
        while (true) { Thread.Sleep(1000); }
    }
}
'@

try {
    # --- Source checks -------------------------------------------------------
    Check 'the startup no longer throws on a LUCID timeout' $false ([bool]($hubText -match 'LUCID did not open'))
    Check 'the startup wait cap is 20 minutes' $true ([bool]($hubText -match '\$LucidStartWaitSeconds = 1200'))
    Check 'the startup wait is injectable for this test' $true ([bool]($hubText -match 'TOWNCOMPUTE_TEST_LUCID_START_WAIT_SECONDS'))
    Check 'the slow-start rule applies to the helper path' $true ([bool]($hubText -match '(?s)Helper: LUCID only.*Wait-LucidStart'))
    Check 'the slow-start rule applies to the hub path' $true ([bool]($hubText -match '(?s)Wait for LUCID at startup without a fixed give-up.*Wait-LucidStart'))
    Check 'the alive-but-not-listening rule honours the start grace' $true ([bool]($hubText -match 'lucidStartGraceUntil'))

    $script:fakeExe = Join-Path $tmp 'fake-listener.exe'
    Add-Type -TypeDefinition $exeSource -OutputAssembly $fakeExe -OutputType ConsoleApplication
    Check 'the fake lucidd compiled' $true (Test-Path -LiteralPath $fakeExe)

    $saved = @{}
    foreach ($name in @('TOWNCOMPUTE_TEST_LUCID_START_WAIT_SECONDS', 'TOWNCOMPUTE_TEST_LUCID_DELAY_MS')) {
        $saved[$name] = [Environment]::GetEnvironmentVariable($name)
    }
    $env:TOWNCOMPUTE_TEST_LUCID_START_WAIT_SECONDS = '30'
    $env:TOWNCOMPUTE_TEST_LUCID_DELAY_MS = '6000'

    # --- Hub: the service must come up while LUCID verifies ------------------
    $lucidPort = Get-FreePort
    $servicePort = Get-FreePort
    $pgPort = Get-FreePort
    $hub = New-FakeRoot 'hub' 'hub' $lucidPort $servicePort $pgPort

    # Stand-in for Postgres: a listener on PGPORT.
    $pg = Start-Process -FilePath $fakeExe -ArgumentList @("$pgPort", '0') -PassThru -WindowStyle Hidden
    $children += $pg
    Check 'the fake Postgres is listening' $true (Wait-Until { Test-Listening $pgPort } 10)

    $super = Start-Supervisor $hub
    $serviceUp = Wait-Until { Test-Listening $servicePort } 20
    $lucidUpAtServiceTime = Test-Listening $lucidPort
    Check 'the hub service starts while LUCID is still verifying' $true $serviceUp
    Check 'LUCID has not opened its port yet when the service starts' $false $lucidUpAtServiceTime
    Check 'the supervisor waits for the slow LUCID' $true (Wait-Until { Test-Listening $lucidPort } 20)
    Check 'the hub supervisor is still running after the wait' $false $super.HasExited
    $hubLog = if (Test-Path -LiteralPath $hub.Log) { Get-Content -LiteralPath $hub.Log -Raw } else { '' }
    Check 'the hub log says it is waiting for LUCID' $true ([bool]($hubLog -match 'waiting for LUCID to verify models'))

    New-Item -ItemType File -Path (Join-Path $hub.Run 'stop.flag') -Force | Out-Null
    Check 'the hub supervisor stops cleanly' $true (Wait-Exit $super 30)
    $super.Refresh()
    Check 'the hub supervisor exits 0' 0 $super.ExitCode

    # --- Helper: waits for LUCID and keeps supervising -----------------------
    $helperLucidPort = Get-FreePort
    $helper = New-FakeRoot 'helper' 'helper' $helperLucidPort 1 1
    $helperSuper = Start-Supervisor $helper
    $helperUp = Wait-Until { Test-Listening $helperLucidPort } 20
    Check 'the helper supervisor waits for the slow LUCID' $true $helperUp
    Check 'the helper supervisor is still running after the wait' $false $helperSuper.HasExited
    $helperLog = if (Test-Path -LiteralPath $helper.Log) { Get-Content -LiteralPath $helper.Log -Raw } else { '' }
    Check 'the helper log says it is waiting for LUCID' $true ([bool]($helperLog -match 'waiting for LUCID to verify models'))

    New-Item -ItemType File -Path (Join-Path $helper.Run 'stop.flag') -Force | Out-Null
    Check 'the helper supervisor stops cleanly' $true (Wait-Exit $helperSuper 30)
    $helperSuper.Refresh()
    Check 'the helper supervisor exits 0' 0 $helperSuper.ExitCode

    # --- TownCompute's own engine, and back to LUCID ------------------------
    $env:TOWNCOMPUTE_TEST_LUCID_DELAY_MS = '0'
    $ownPort = Get-FreePort
    $ownServicePort = Get-FreePort
    $own = New-FakeRoot 'own engine' 'hub' $ownPort $ownServicePort $pgPort
    $ownEnv = Join-Path $own.Root 'config\hub.env'
    Add-Content -LiteralPath $ownEnv -Value "`nTOWNCOMPUTE_ENGINE=own"
    function Get-Running([string]$Exe, [string]$Pattern) {
        return @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
                $_.ExecutablePath -and
                $_.ExecutablePath.StartsWith((Join-Path $tmp 'own engine'), [StringComparison]::OrdinalIgnoreCase) -and
                $_.Name -eq $Exe -and $_.CommandLine -match $Pattern
            })
    }
    $ownSuper = Start-Supervisor $own
    Check 'the own engine opens the engine port' $true (Wait-Until { Test-Listening $ownPort } 20)
    Check 'the dashboard service runs beside it' $true (Wait-Until { Test-Listening $ownServicePort } 20)
    $engines = @(Get-Running 'towncompute-service.exe' ' engine --mode worker .*--node-config ')
    Check 'one own engine runs, with the LUCID options' 1 $engines.Count
    Check 'LUCID does not run' 0 @(Get-Running 'lucidd.exe' '').Count
    $dashboard = @(Get-Running 'towncompute-service.exe' '' | Where-Object { $_.ProcessId -ne $engines[0].ProcessId })
    Check 'the dashboard service is a different process' 1 $dashboard.Count

    (Get-Content -LiteralPath $ownEnv) | Where-Object { $_ -notmatch '^TOWNCOMPUTE_ENGINE=' } |
        Set-Content -LiteralPath $ownEnv
    New-Item -ItemType File -Path (Join-Path $own.Run 'restart.flag') -Force | Out-Null
    Check 'without the line, a restart starts LUCID' $true (Wait-Until { @(Get-Running 'lucidd.exe' '').Count -eq 1 } 30)
    Check 'the own engine is gone' 0 @(Get-Running 'towncompute-service.exe' ' engine ').Count
    $still = @(Get-Running 'towncompute-service.exe' '')
    Check 'the dashboard service was not touched' "$($dashboard[0].ProcessId)" "$($still.ProcessId)"

    New-Item -ItemType File -Path (Join-Path $own.Run 'stop.flag') -Force | Out-Null
    Check 'this supervisor stops cleanly' $true (Wait-Exit $ownSuper 30)
    Check 'nothing of it is left running' 0 @(Get-Running 'lucidd.exe' '').Count

    # --- An engine folder that another user prepared is refused -------------
    $badPort = Get-FreePort
    $bad = New-FakeRoot 'own engine, bad folder' 'hub' $badPort (Get-FreePort) $pgPort
    Add-Content -LiteralPath (Join-Path $bad.Root 'config\hub.env') -Value "`nTOWNCOMPUTE_ENGINE=own"
    $planted = Join-Path $bad.Root 'engine\state.json'
    New-Item -ItemType File -Path $planted -Force | Out-Null
    & icacls.exe $planted /setowner '*S-1-5-32-545' | Out-Null
    $badSuper = Start-Supervisor $bad
    Check 'the log names the planted file' $true (Wait-Until {
            (Test-Path -LiteralPath $bad.Log) -and
            (Get-Content -LiteralPath $bad.Log -Raw) -match 'was not started: .*state\.json was made by S-1-5-32-545'
        } 20)
    Check 'the engine does not run with it' $false (Test-Listening $badPort)
    New-Item -ItemType File -Path (Join-Path $bad.Run 'stop.flag') -Force | Out-Null
    Check 'that supervisor stops cleanly too' $true (Wait-Exit $badSuper 30)
}
finally {
    foreach ($process in $supervisors) {
        if ($process -and -not $process.HasExited) {
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        }
    }
    # Only processes this test started, identified by the fake exe's path.
    foreach ($process in @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
            Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($tmp, [StringComparison]::OrdinalIgnoreCase) })) {
        Stop-Process -Id ([int]$process.ProcessId) -Force -ErrorAction SilentlyContinue
    }
    foreach ($name in $saved.Keys) {
        [Environment]::SetEnvironmentVariable($name, $saved[$name])
    }
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

exit $failures
