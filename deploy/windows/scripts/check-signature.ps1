# Says whether the file in TOWNCOMPUTE_SIGNED_FILE may run: 'OK', or 'BAD ...'
# with what is wrong. update-rollback.ps1 runs it with a time limit. The same
# rule as the service (helper_agent.rs).

$ErrorActionPreference = 'Stop'

$signature = Get-AuthenticodeSignature -LiteralPath $env:TOWNCOMPUTE_SIGNED_FILE
if ($signature.Status -ne 'Valid') { "BAD status $($signature.Status)" }
elseif (-not $signature.SignerCertificate -or $signature.SignerCertificate.GetNameInfo(
        [Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false) -cne 'Scott Converse') { 'BAD signer' }
elseif (-not $signature.TimeStamperCertificate) { 'BAD timestamp' }
else { 'OK' }
