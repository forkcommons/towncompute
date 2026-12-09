# Checks the supervisor's web-search rule:
#   - helper mode never starts the bundled SearXNG
#   - a busy SearXNG port is logged as "web search is off" and the hub still
#     starts (its dashboard service comes up)
#   - hub mode starts SearXNG before the dashboard service (source order)
#
# The fake listeners are compiled here: "lucidd.exe" listens on LUCIDD_PORT,
# "python.exe" on TOWNCOMPUTE_SEARXNG_PORT, and the service on BIND_ADDR.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\searxng-supervisor-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$hubHost = Join-Path $root 'deploy\windows\scripts\hub-host.ps1'
$hubText = Get-Content -LiteralPath $hubHost -Raw
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('searxng-supervisor-test-' + [guid]::NewGuid().ToString('N'))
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
    $Process.WaitForExit()
    return $true
}

function New-FakeRoot([string]$Name, [string]$Mode, [int]$LucidPort, [int]$ServicePort, [int]$PgPort, [int]$SearxngPort) {
    $dir = Join-Path $tmp $Name
    $rootDir = Join-Path $dir 'TownCompute'
    $install = Join-Path $dir 'install'
    $searxngPython = Join-Path $install 'searxng\python'
    foreach ($path in @((Join-Path $rootDir 'config'), (Join-Path $rootDir 'logs'), (Join-Path $rootDir 'run'),
            (Join-Path $rootDir 'searxng'), (Join-Path $install 'lucid'), (Join-Path $install 'service'),
            $searxngPython, (Join-Path $install 'searxng\src'), (Join-Path $install 'searxng\site'))) {
        New-Item -ItemType Directory -Path $path -Force | Out-Null
    }
    Copy-Item -LiteralPath $script:fakeExe -Destination (Join-Path $install 'lucid\lucidd.exe')
    Copy-Item -LiteralPath $script:fakeExe -Destination (Join-Path $install 'service\towncompute-service.exe')
    Copy-Item -LiteralPath $script:fakeExe -Destination (Join-Path $searxngPython 'python.exe')
    Set-Content -LiteralPath (Join-Path $rootDir 'searxng\settings.yml') -Value 'server: {}'
    $envLines = @(
        "TOWNCOMPUTE_MODE=$Mode",
        "TOWNCOMPUTE_INSTALL_DIR=$install",
        "LUCIDD_PORT=$LucidPort",
        "BIND_ADDR=127.0.0.1:$ServicePort",
        "PGPORT=$PgPort",
        "TOWNCOMPUTE_SEARXNG_PORT=$SearxngPort"
    )
    Set-Content -LiteralPath (Join-Path $rootDir 'config\hub.env') -Value ($envLines -join "`n")
    return [pscustomobject]@{
        Root = $rootDir; Run = (Join-Path $rootDir 'run')
        Log = (Join-Path $rootDir 'logs\supervisor.log'); SearxngPython = $searxngPython
    }
}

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
        if (exe.Contains("lucid"))
        {
            port = int.Parse(Environment.GetEnvironmentVariable("LUCIDD_PORT"));
            int.TryParse(Environment.GetEnvironmentVariable("TOWNCOMPUTE_TEST_LUCID_DELAY_MS"), out delay);
        }
        else if (exe.Contains("python"))
        {
            port = int.Parse(Environment.GetEnvironmentVariable("TOWNCOMPUTE_SEARXNG_PORT"));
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
    $helperSection = [regex]::Match($hubText, '(?s)Helper: LUCID only.*?Hub: Postgres').Value
    Check 'the helper path never mentions SearXNG' $false ([bool]($helperSection -match 'Searxng|SEARXNG'))
    $startIndex = $hubText.IndexOf('$searxng = Start-Searxng')
    $serviceIndex = $hubText.IndexOf('# Start the service now')
    Check 'hub mode starts SearXNG before the dashboard service' $true ($startIndex -ge 0 -and $startIndex -lt $serviceIndex)
    Check 'a busy SearXNG port is logged as web search off' $true `
        ([bool]($hubText -match 'not this install; web search is off'))

    $script:fakeExe = Join-Path $tmp 'fake-listener.exe'
    Add-Type -TypeDefinition $exeSource -OutputAssembly $fakeExe -OutputType ConsoleApplication
    Check 'the fake listener compiled' $true (Test-Path -LiteralPath $fakeExe)

    # --- Helper mode: SearXNG is never started -------------------------------
    $lucidPort = Get-FreePort
    $searchPort = Get-FreePort
    $helper = New-FakeRoot 'helper' 'helper' $lucidPort 1 1 $searchPort
    $helperSuper = Start-Supervisor $helper
    Check 'the helper starts lucidd' $true (Wait-Until { Test-Listening $lucidPort } 20)
    Start-Sleep -Seconds 3
    Check 'helper mode does not open the SearXNG port' $false (Test-Listening $searchPort)
    $left = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
            $_.ExecutablePath -and $_.ExecutablePath.StartsWith($helper.SearxngPython, [StringComparison]::OrdinalIgnoreCase)
        })
    Check 'helper mode starts no staged python.exe' 0 $left.Count
    New-Item -ItemType File -Path (Join-Path $helper.Run 'stop.flag') -Force | Out-Null
    Check 'the helper supervisor stops cleanly' $true (Wait-Exit $helperSuper 30)

    # --- Hub mode with the SearXNG port held by another program --------------
    $hubLucidPort = Get-FreePort
    $servicePort = Get-FreePort
    $pgPort = Get-FreePort
    $busySearchPort = Get-FreePort
    $hub = New-FakeRoot 'hub' 'hub' $hubLucidPort $servicePort $pgPort $busySearchPort

    $pg = Start-Process -FilePath $fakeExe -ArgumentList @("$pgPort", '0') -PassThru -WindowStyle Hidden
    $children += $pg
    # A foreign listener: its executable lives outside the install folder.
    $foreignDir = Join-Path $tmp 'foreign'
    New-Item -ItemType Directory -Path $foreignDir | Out-Null
    $foreignExe = Join-Path $foreignDir 'not-ours.exe'
    Copy-Item -LiteralPath $fakeExe -Destination $foreignExe
    $foreign = Start-Process -FilePath $foreignExe -ArgumentList @("$busySearchPort", '0') -PassThru -WindowStyle Hidden
    $children += $foreign
    Check 'the foreign listener holds the SearXNG port' $true (Wait-Until { Test-Listening $busySearchPort } 10)

    $hubSuper = Start-Supervisor $hub
    $serviceUp = Wait-Until { Test-Listening $servicePort } 25
    Check 'the hub still starts its dashboard service with the search port busy' $true $serviceUp
    Start-Sleep -Seconds 2
    $hubLog = if (Test-Path -LiteralPath $hub.Log) { Get-Content -LiteralPath $hub.Log -Raw } else { '' }
    Check 'the hub log says web search is off' $true ([bool]($hubLog -match 'web search is off'))
    $left = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
            $_.ExecutablePath -and $_.ExecutablePath.StartsWith($hub.SearxngPython, [StringComparison]::OrdinalIgnoreCase)
        })
    Check 'no SearXNG is started when another program holds its port' 0 $left.Count
    Check 'the hub supervisor is still running' $false $hubSuper.HasExited

    New-Item -ItemType File -Path (Join-Path $hub.Run 'stop.flag') -Force | Out-Null
    Check 'the hub supervisor stops cleanly' $true (Wait-Exit $hubSuper 30)
}
finally {
    foreach ($process in $supervisors) {
        if ($process -and -not $process.HasExited) {
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        }
    }
    foreach ($process in $children) {
        if ($process -and -not $process.HasExited) {
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        }
    }
    # Anything else this test started lives under its temp folder.
    foreach ($process in @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
            Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($tmp, [StringComparison]::OrdinalIgnoreCase) })) {
        Stop-Process -Id ([int]$process.ProcessId) -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

exit $failures
