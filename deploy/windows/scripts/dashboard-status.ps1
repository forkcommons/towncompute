# Asks a dashboard on this computer whether it still needs its first setup.
# hubctl.ps1 and open-dashboard.ps1 use it.
#
# The request is written on the stream itself: Invoke-RestMethod cannot take a
# certificate check written in PowerShell, so it fails on a hub with HTTPS. The
# certificate is not judged here, the browser does that.

# $true or $false; $null when no dashboard answers on the port.
function Get-SetupNeeded([string]$Scheme, [int]$Port) {
    $client = New-Object Net.Sockets.TcpClient
    try {
        $client.Connect('localhost', $Port)
        $stream = $client.GetStream()
        $stream.ReadTimeout = 5000
        $stream.WriteTimeout = 5000
        if ($Scheme -eq 'https') {
            $stream = New-Object Net.Security.SslStream($stream, $false,
                [Net.Security.RemoteCertificateValidationCallback] { $true })
            $stream.AuthenticateAsClient('localhost', $null, [Security.Authentication.SslProtocols]::Tls12, $false)
        }
        $ask = [Text.Encoding]::ASCII.GetBytes(
            "GET /setup/status HTTP/1.1`r`nHost: localhost`r`nConnection: close`r`n`r`n")
        $stream.Write($ask, 0, $ask.Length)
        $answer = (New-Object IO.StreamReader($stream)).ReadToEnd()
        if ($answer -match '"needs_setup"\s*:\s*(true|false)') { return $Matches[1] -eq 'true' }
        return $null
    }
    catch { return $null }
    finally { $client.Close() }
}
