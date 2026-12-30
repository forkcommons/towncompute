# Asks a dashboard on this computer whether it still needs its first setup.
# hubctl.ps1 and open-dashboard.ps1 use it.
#
# The request is written on the stream itself: Invoke-RestMethod cannot take a
# certificate check written in PowerShell, so it fails on a hub with HTTPS. The
# certificate is not judged here, the browser does that.

# The host of a saved BIND_ADDR: IPv4 or [IPv6] with a port. Text the service
# would not accept as an address stays closed to the network.
function Get-BindHost([string]$BindAddr) {
    if ($BindAddr.Trim() -match '^(\d{1,3}(\.\d{1,3}){3}|\[[0-9A-Fa-f.]*:[0-9A-Fa-f:.]*\]):\d+$') {
        $name = $Matches[1]
        $address = $null
        if ([Net.IPAddress]::TryParse($name.Trim('[', ']'), [ref]$address)) { return $name }
    }
    return '127.0.0.1'
}

# True when only this computer reaches that address.
function Test-LoopbackHost([string]$BindHost) {
    return $BindHost -like '127.*' -or $BindHost -eq '[::1]'
}

# How this computer asks a hub listening on that address.
function Get-LocalName([string]$BindHost) {
    if ($BindHost -in @('0.0.0.0', '[::]', '127.0.0.1', '[::1]')) { return 'localhost' }
    return $BindHost
}

# A connection to the first address of the name that answers; $null when none
# does. New-Object TcpClient alone speaks IPv4 only.
function Connect-Hub([string]$HostName, [int]$Port) {
    foreach ($address in [Net.Dns]::GetHostAddresses($HostName.Trim('[', ']'))) {
        $client = New-Object Net.Sockets.TcpClient($address.AddressFamily)
        try { $client.Connect($address, $Port); return $client }
        catch { $client.Close() }
    }
    return $null
}

# $true or $false; $null when no dashboard answers on the port.
function Get-SetupNeeded([string]$Scheme, [int]$Port, [string]$HostName = 'localhost') {
    $client = $null
    try {
        $client = Connect-Hub $HostName $Port
        if (-not $client) { return $null }
        $stream = $client.GetStream()
        $stream.ReadTimeout = 5000
        $stream.WriteTimeout = 5000
        if ($Scheme -eq 'https') {
            $stream = New-Object Net.Security.SslStream($stream, $false,
                [Net.Security.RemoteCertificateValidationCallback] { $true })
            $stream.AuthenticateAsClient($HostName.Trim('[', ']'), $null, [Security.Authentication.SslProtocols]::Tls12, $false)
        }
        $ask = [Text.Encoding]::ASCII.GetBytes(
            "GET /setup/status HTTP/1.1`r`nHost: $HostName`r`nConnection: close`r`n`r`n")
        $stream.Write($ask, 0, $ask.Length)
        $answer = (New-Object IO.StreamReader($stream)).ReadToEnd()
        if ($answer -match '"needs_setup"\s*:\s*(true|false)') { return $Matches[1] -eq 'true' }
        return $null
    }
    catch { return $null }
    finally { if ($client) { $client.Close() } }
}
