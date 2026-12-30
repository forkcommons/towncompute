# deploy\dev\start-gateway.ps1 says "started" only when PostgreSQL listens, and
# stop-gateway.ps1 stops only the server of the database it was given. Needs the
# PostgreSQL programs (PGBIN, or an installed PostgreSQL or TownCompute); uses
# its own databases and ports in a temporary folder.
$ErrorActionPreference = 'Stop'
$repo = Split-Path (Split-Path $PSScriptRoot)
$dirs = @($env:PGBIN, "$env:ProgramFiles\TownCompute\postgres\bin") +
    @(Get-Item "$env:ProgramFiles\PostgreSQL\*\bin" -ErrorAction SilentlyContinue | ForEach-Object FullName)
$bin = $dirs | Where-Object { $_ -and (Test-Path (Join-Path $_ 'pg_ctl.exe')) } | Select-Object -First 1
if (-not $bin) { Write-Output 'SKIP: no PostgreSQL programs on this computer'; exit 0 }

$work = Join-Path $env:TEMP ("tc-gateway-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory $work | Out-Null
$script:failures = 0
function Check([string]$Label, [bool]$Ok, [string]$Detail = '') {
    if ($Ok) { Write-Output "ok - $Label" }
    else { Write-Output "not ok - $Label $Detail"; $script:failures++ }
}
function Get-FreePort {
    $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0
    $l.Start(); $port = $l.LocalEndpoint.Port; $l.Stop(); return $port
}
# Waits for the program only, never for what it leaves running.
function Invoke-Hidden([string]$Exe, [string[]]$Arguments) {
    $p = Start-Process -FilePath $Exe -ArgumentList $Arguments -WindowStyle Hidden -PassThru
    $null = $p.Handle
    $p.WaitForExit()
    return $p.ExitCode
}
function New-Database([string]$Name) {
    $data = Join-Path $work $Name
    $code = Invoke-Hidden (Join-Path $bin 'initdb.exe') @('-D', "`"$data`"", '-U', 'postgres', '--auth=trust', '-E', 'UTF8')
    if ($code -ne 0) { throw "initdb failed ($code)" }
    return $data
}
function Stop-Database([string]$Data) {
    if (Test-Path (Join-Path $Data 'postmaster.pid')) {
        $null = Invoke-Hidden (Join-Path $bin 'pg_ctl.exe') @('-D', "`"$Data`"", '-m', 'fast', '-w', 'stop')
    }
}
function Invoke-Dev([string]$Script, [string[]]$Arguments) {
    $log = Join-Path $work 'script.log'
    $file = Join-Path $repo "deploy\dev\$Script"
    $command = "& '$file' $($Arguments -join ' ') *> '$log'; if (-not `$?) { exit 1 }"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes("try { $command } catch { `$_ | Out-File -Append '$log'; exit 1 }"))
    $code = Invoke-Hidden 'powershell.exe' @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', $encoded)
    return @{ Code = $code; Text = [string](Get-Content $log -Raw -ErrorAction SilentlyContinue) }
}

# The script leaves lucidd alone when its port is already in use.
$busy = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0
$busy.Start()
$lucidPort = $busy.LocalEndpoint.Port
$root = Join-Path $work 'root'
try {
    $mine = New-Database 'mine'
    $other = New-Database 'other'
    $port = Get-FreePort
    $start = @('-Root', "'$root'", '-PgBin', "'$bin'", '-PgData', "'$mine'", '-PgPort', $port, '-LucidPort', $lucidPort)
    $stop = @('-Root', "'$root'", '-PgBin', "'$bin'", '-PgData', "'$mine'")

    $r = Invoke-Dev 'start-gateway.ps1' $start
    Check 'starts the database' ($r.Code -eq 0 -and $r.Text -match 'postgres: started') $r.Text
    $r = Invoke-Dev 'stop-gateway.ps1' $stop
    Check 'stops the database it started' ($r.Text -match 'postgres: stopped' -and -not (Test-Path (Join-Path $mine 'postmaster.pid'))) $r.Text

    # A server that runs but does not listen.
    $sockets = $work -replace '\\', '/'
    Add-Content (Join-Path $mine 'postgresql.conf') "listen_addresses = ''`nunix_socket_directories = '$sockets'"
    $r = Invoke-Dev 'start-gateway.ps1' $start
    Check 'fails when the port does not open' ($r.Code -ne 0 -and $r.Text -notmatch 'postgres: started') $r.Text
    Stop-Database $mine

    # Left-over PID files that now name another database's server.
    $otherPort = Get-FreePort
    $code = Invoke-Hidden (Join-Path $bin 'pg_ctl.exe') @('-D', "`"$other`"", '-l', "`"$(Join-Path $work 'other.log')`"", '-o', "`"-p $otherPort`"", '-w', 'start')
    if ($code -ne 0) { throw "could not start the other database ($code)" }
    $pidLines = Get-Content (Join-Path $other 'postmaster.pid')
    $otherPid = [int]$pidLines[0]
    Set-Content (Join-Path $mine 'postmaster.pid') $pidLines
    New-Item -ItemType Directory -Force (Join-Path $root 'run') | Out-Null
    Set-Content (Join-Path $root 'run\postgres.pid') $otherPid
    $r = Invoke-Dev 'stop-gateway.ps1' $stop
    Start-Sleep -Seconds 2
    Check 'leaves the server of another database running' ([bool](Get-Process -Id $otherPid -ErrorAction SilentlyContinue)) $r.Text
    Remove-Item (Join-Path $mine 'postmaster.pid') -ErrorAction SilentlyContinue
} finally {
    $busy.Stop()
    foreach ($name in 'mine', 'other') { Stop-Database (Join-Path $work $name) }
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
if ($script:failures) { Write-Output "$($script:failures) test(s) failed"; exit 1 }
Write-Output 'all developer gateway tests passed'
