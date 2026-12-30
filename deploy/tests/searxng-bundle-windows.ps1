# Checks the SearXNG bundle staged by build.ps1:
#   - the staged python.exe imports searx.webapp with no Python on PATH
#   - it starts on a free loopback port and answers /search?format=json with
#     HTTP 200 and a "results" key (results may be empty offline)
#   - stopping it by PID leaves no staged python.exe behind
#
# Uses the build staged under $env:TC_BUILD (default C:\dev\tc-build\win3). When
# that stage has no SearXNG bundle the test says so and exits 0, so it can run
# on a machine that has not built the installer.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\searxng-bundle-windows.ps1

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$BuildRoot = if ($env:TC_BUILD) { $env:TC_BUILD } else { 'C:\dev\tc-build\win3' }
$SearxngDir = Join-Path $BuildRoot 'stage\searxng'
$PythonExe = Join-Path $SearxngDir 'python\python.exe'
$SrcDir = Join-Path $SearxngDir 'src'
$SiteDir = Join-Path $SearxngDir 'site'
$Template = Join-Path $SearxngDir 'settings.template.yml'

$failures = 0
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('searxng-bundle-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$server = $null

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

function Wait-Until([scriptblock]$Condition, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return [bool](& $Condition)
}

# A staged python.exe started with only System32 on PATH: no other Python may
# satisfy the import.
function Start-StagedPython([string[]]$Arguments) {
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = $PythonExe
    $startInfo.Arguments = ($Arguments | ForEach-Object { '"{0}"' -f $_ }) -join ' '
    $startInfo.WorkingDirectory = $SrcDir
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.EnvironmentVariables['PATH'] = (Join-Path $env:SystemRoot 'System32')
    $startInfo.EnvironmentVariables['PYTHONPATH'] = $SiteDir
    $startInfo.EnvironmentVariables['SEARXNG_SETTINGS_PATH'] = (Join-Path $tmp 'settings.yml')
    $startInfo.EnvironmentVariables['PYTHONIOENCODING'] = 'utf-8'
    $process = New-Object System.Diagnostics.Process
    $process.StartInfo = $startInfo
    [void]$process.Start()
    return $process
}

try {
    if (-not (Test-Path $PythonExe) -or -not (Test-Path (Join-Path $SrcDir 'searx\webapp.py'))) {
        Write-Output "skip - no SearXNG bundle staged under $SearxngDir"
        # In CI a skip has to be seen, not read as a pass.
        if ($env:GITHUB_ACTIONS) {
            Write-Output "::warning title=SearXNG bundle test SKIPPED::no bundle is staged under $SearxngDir"
        }
        if ($env:GITHUB_STEP_SUMMARY) {
            Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding UTF8 `
                -Value 'SKIPPED: searxng-bundle-windows.ps1 (no SearXNG bundle is staged).'
        }
        exit 0
    }

    # Settings from the shipped template, with a free port and a fixed test
    # secret (the installer generates the real one).
    $port = Get-FreePort
    Check 'the settings template ships beside the source' $true (Test-Path $Template)
    $settings = Get-Content -Raw -LiteralPath $Template
    $settings = $settings.Replace('__SEARXNG_PORT__', [string]$port)
    $settings = $settings.Replace('__SEARXNG_SECRET__', '0123456789abcdef0123456789abcdef')
    Set-Content -LiteralPath (Join-Path $tmp 'settings.yml') -Value $settings -Encoding ASCII

    # 1. The import must work from the staged Python and wheels alone.
    $import = Start-StagedPython @('-c', "import searx.webapp; print('imported')")
    $importOut = $import.StandardOutput.ReadToEnd()
    $importErr = $import.StandardError.ReadToEnd()
    if (-not $import.WaitForExit(60000)) { Stop-Process -Id $import.Id -Force -ErrorAction SilentlyContinue }
    Check 'searx.webapp imports with no Python on PATH' 0 $import.ExitCode
    Check 'the import printed its marker' 'imported' ($importOut.Trim())
    if ($importErr -and $import.ExitCode -ne 0) { Write-Output $importErr }

    # 2. The server answers a JSON search.
    $server = Start-StagedPython @('-m', 'searx.webapp')
    $up = Wait-Until { [bool](Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue) } 90
    Check 'the staged SearXNG opens its loopback port' $true $up
    if ($up) {
        $status = 0
        $body = ''
        try {
            $response = Invoke-WebRequest -Uri ("http://127.0.0.1:{0}/search?q=test&format=json" -f $port) `
                -UseBasicParsing -TimeoutSec 60
            $status = [int]$response.StatusCode
            $body = [string]$response.Content
        }
        catch {
            if ($_.Exception.Response) { $status = [int]$_.Exception.Response.StatusCode }
            Write-Output ("search request failed: {0}" -f $_.Exception.Message)
        }
        Check 'GET /search?q=test&format=json returns HTTP 200' 200 $status
        $hasResults = $false
        try { $hasResults = ($body | ConvertFrom-Json).PSObject.Properties.Name -contains 'results' } catch { }
        Check 'the JSON answer has a results key' $true $hasResults
    }

    # 3. Stop by PID; no staged python.exe may stay behind.
    if ($server) {
        Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue
        $server.WaitForExit(30000) | Out-Null
    }
    $left = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
            $_.ExecutablePath -and
            $_.ExecutablePath.StartsWith((Join-Path $SearxngDir 'python'), [StringComparison]::OrdinalIgnoreCase)
        })
    Check 'no staged python.exe is left running' 0 $left.Count
}
finally {
    if ($server -and -not $server.HasExited) {
        Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures -ne 0) {
    Write-Output "$failures test(s) failed"
    exit 1
}
Write-Output 'all SearXNG bundle tests passed'
exit 0
