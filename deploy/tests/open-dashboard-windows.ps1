# The dashboard shortcut for a Windows user who may not read the data folder
# (a second user without administrator rights). This account is denied the
# folder here, and a small stand-in program plays the dashboard service, so no
# installed TownCompute is used. Nothing opens a browser.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\tests\open-dashboard-windows.ps1

$ErrorActionPreference = 'Stop'

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = (Resolve-Path (Join-Path $here '..\..')).Path
$script = Join-Path $root 'deploy\windows\scripts\open-dashboard.ps1'
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('open-dashboard-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path "$tmp\data\config" | Out-Null
$name = 'tc-test-dashboard-' + $PID
$standIn = $null
$failures = 0
$session = (Get-Process -Id $PID).SessionId
$me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value

function Check([string]$Label, $Expected, $Actual) {
    if ("$Expected" -ceq "$Actual") { Write-Output "ok - $Label" }
    else {
        Write-Output "not ok - $Label`: expected '$Expected', got '$Actual'"
        $script:failures++
    }
}

try {
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $listener.Start(); $port = $listener.LocalEndpoint.Port; $listener.Stop()
    Copy-Item (Join-Path $PSHOME 'powershell.exe') "$tmp\$name.exe"
    Set-Content -Path "$tmp\serve.ps1" -Encoding ASCII -Value @'
param([int]$Port, [switch]$Tls, [string]$Address = '127.0.0.1')
if ($Tls) {
    # A certificate made in memory: nothing is added to a certificate store.
    $key = [Security.Cryptography.RSA]::Create(2048)
    $request = New-Object Security.Cryptography.X509Certificates.CertificateRequest('CN=localhost', $key,
        [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
    $made = $request.CreateSelfSigned([DateTimeOffset]::Now.AddDays(-1), [DateTimeOffset]::Now.AddDays(1))
    [byte[]]$pfx = $made.Export([Security.Cryptography.X509Certificates.X509ContentType]::Pfx, 'x')
    $cert = [Security.Cryptography.X509Certificates.X509Certificate2]::new($pfx, 'x')
}
$l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Parse($Address), $Port)
$l.Start()
while ($true) {
    $c = $l.AcceptTcpClient()
    try {
        $s = $c.GetStream(); $s.ReadTimeout = 2000
        if ($Tls) {
            $secure = New-Object Net.Security.SslStream($s, $false)
            $secure.AuthenticateAsServer($cert, $false, [Security.Authentication.SslProtocols]::Tls12, $false)
            $s = $secure
        }
        $buffer = New-Object byte[] 4096; $n = $s.Read($buffer, 0, $buffer.Length)
        if ($n -gt 0 -and $buffer[0] -eq [byte][char]'G') {
            $body = '{"needs_setup":false}'
            $reply = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 200 OK`r`nContent-Type: application/json`r`nContent-Length: $($body.Length)`r`nConnection: close`r`n`r`n$body")
            $s.Write($reply, 0, $reply.Length)
        }
    }
    catch { }
    $c.Close()
}
'@
    function Start-StandIn([string[]]$More) {
        $arguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$tmp\serve.ps1`"", '-Port', $port) + $More
        $process = Start-Process -FilePath "$tmp\$name.exe" -WindowStyle Hidden -PassThru -ArgumentList $arguments
        $deadline = (Get-Date).AddSeconds(30)
        while (-not (Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue)) {
            if ((Get-Date) -gt $deadline) { throw 'the stand-in did not start' }
            Start-Sleep -Milliseconds 200
        }
        return $process
    }
    $standIn = Start-StandIn @()

    Set-Content -Path "$tmp\data\config\hub.env" -Encoding ASCII -Value 'BIND_ADDR=0.0.0.0:8090'
    icacls "$tmp\data" /deny "*${me}:(OI)(CI)(RX)" | Out-Null
    $denied = $false
    try { Get-Content -LiteralPath "$tmp\data\config\hub.env" -ErrorAction Stop | Out-Null }
    catch { $denied = $true }
    Check 'this account cannot read the settings' $true $denied

    # hubctl.ps1 picks the page for an administrator's shortcut.
    $scripts = Split-Path -Parent $script
    $shared = Join-Path $scripts 'dashboard-status.ps1'
    if (Test-Path $shared) { . $shared }
    $ast = [System.Management.Automation.Language.Parser]::ParseFile(
        (Join-Path $scripts 'hubctl.ps1'), [ref]$null, [ref]$null)
    $fn = $ast.Find({ $args[0] -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
            $args[0].Name -eq 'Get-DashboardPath' }, $true)
    . ([scriptblock]::Create($fn.Extent.Text))

    $env:TOWNCOMPUTE_OPEN_DASHBOARD_PRINT_URL = "$tmp\url.txt"
    function Check-Shortcut([string]$Scheme) {
        Remove-Item -LiteralPath "$tmp\url.txt" -ErrorAction SilentlyContinue
        $previous = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script -Root "$tmp\data" -ServiceProcess $name `
            -ServiceSession $session -InstallDir $tmp *> "$tmp\out.txt"
        $exit = $LASTEXITCODE
        $ErrorActionPreference = $previous
        Check "the shortcut ends well ($Scheme)" 0 $exit
        if ($exit -ne 0) { Get-Content "$tmp\out.txt" | Select-Object -First 4 }
        $url = if (Test-Path "$tmp\url.txt") { (Get-Content "$tmp\url.txt" -Raw).Trim() } else { '' }
        Check "it opens the running dashboard ($Scheme)" "${Scheme}://localhost:$port/" $url
        Check "hubctl opens a set-up hub at its start page ($Scheme)" '/' (Get-DashboardPath $Scheme $port)
    }
    Check-Shortcut 'http'

    # A standard user can be refused the commands that ask Windows' management
    # service. The shortcut does not need them, and whatever else fails in the
    # search, the usual address still opens.
    function Check-Refused([string]$Label, [string]$Command, [string]$Expected) {
        Remove-Item -LiteralPath "$tmp\url.txt" -ErrorAction SilentlyContinue
        $previous = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -Command ("function $Command { throw 'Access denied' }; " +
            "& '$script' -Root '$tmp\data' -ServiceProcess '$name' -ServiceSession $session -InstallDir '$tmp'; exit `$LASTEXITCODE") *> "$tmp\out.txt"
        $ErrorActionPreference = $previous
        $url = if (Test-Path "$tmp\url.txt") { (Get-Content "$tmp\url.txt" -Raw).Trim() } else { '' }
        Check $Label $Expected $url
    }
    Check-Refused 'the dashboard is found without Get-NetTCPConnection' 'Get-NetTCPConnection' "http://localhost:$port/"
    Check-Refused 'a failed search still opens the usual address' 'Get-Process' 'http://localhost:8090/setup'

    # Another user can start a program with the same name, to be opened as the
    # sign-in page. It is not the installed service.
    function Check-Stranger([string]$Label, [int]$InSession, [string]$Folder) {
        Remove-Item -LiteralPath "$tmp\url.txt" -ErrorAction SilentlyContinue
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script -Root "$tmp\data" -ServiceProcess $name `
            -ServiceSession $InSession -InstallDir $Folder *> "$tmp\out.txt"
        $url = if (Test-Path "$tmp\url.txt") { (Get-Content "$tmp\url.txt" -Raw).Trim() } else { '' }
        Check $Label 'http://localhost:8090/setup' $url
    }
    Check-Stranger 'a program outside the install folder is not opened' $session "$tmp\installed"
    Check-Stranger "a program in another session than the service's is not opened" ($session + 1) $tmp

    Stop-Process -Id $standIn.Id -Force

    # A hub an administrator closed to one address does not answer on localhost.
    $standIn = Start-StandIn @('-Address', '127.0.0.2')
    Remove-Item -LiteralPath "$tmp\url.txt" -ErrorAction SilentlyContinue
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script -Root "$tmp\data" -ServiceProcess $name `
        -ServiceSession $session -InstallDir $tmp *> "$tmp\out.txt"
    $url = if (Test-Path "$tmp\url.txt") { (Get-Content "$tmp\url.txt" -Raw).Trim() } else { '' }
    Check 'a hub on one address is opened there' "http://127.0.0.2:$port/" $url
    Check 'hubctl asks a hub on one address there' '/' (Get-DashboardPath 'http' $port '127.0.0.2')
    Stop-Process -Id $standIn.Id -Force

    # IPv6 loopback only: localhost must still reach it.
    $standIn = Start-StandIn @('-Address', '::1')
    Remove-Item -LiteralPath "$tmp\url.txt" -ErrorAction SilentlyContinue
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script -Root "$tmp\data" -ServiceProcess $name `
        -ServiceSession $session -InstallDir $tmp *> "$tmp\out.txt"
    $url = if (Test-Path "$tmp\url.txt") { (Get-Content "$tmp\url.txt" -Raw).Trim() } else { '' }
    Check 'a hub on ::1 is found' "http://localhost:$port/" $url
    Check 'hubctl asks a hub on ::1' '/' (Get-DashboardPath 'http' $port 'localhost')
    Stop-Process -Id $standIn.Id -Force
    $standIn.WaitForExit(10000) | Out-Null
    $standIn = Start-StandIn @('-Tls')
    Check-Shortcut 'https'
}
finally {
    Remove-Item Env:TOWNCOMPUTE_OPEN_DASHBOARD_PRINT_URL -ErrorAction SilentlyContinue
    if ($standIn) { Stop-Process -Id $standIn.Id -Force -ErrorAction SilentlyContinue; $standIn.WaitForExit(10000) | Out-Null }
    icacls "$tmp\data" /remove:d "*$me" /T | Out-Null
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures -ne 0) {
    Write-Output "$failures check(s) failed"
    exit 1
}
Write-Output 'all open-dashboard checks passed'
exit 0
