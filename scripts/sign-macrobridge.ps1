# Signs a MacroBridge binary with the local development code signing certificate
# (Subject: CN=MacroBridge Local Code Signing (dhj-local)) using SHA-256.
#
# After signing, the signature is verified with Get-AuthenticodeSignature:
# - Status "Valid" means the certificate chain is trusted by this machine (root imported).
# - Any other status fails with a non-zero exit code and a clear message.
#   (-AllowUntrusted is only for pre-trust local verification: it accepts UnknownError/NotTrusted
#    with a warning so artifacts can be signed before the root certificate is imported.)
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-macrobridge.ps1 -FilePath <exe>
#   optional: -Thumbprint <cert thumbprint>  -AllowUntrusted

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$FilePath,
    [string]$Thumbprint = "",
    [switch]$AllowUntrusted
)

$ErrorActionPreference = "Stop"
$Subject = "CN=MacroBridge Local Code Signing (dhj-local)"

if (-not (Test-Path -LiteralPath $FilePath)) {
    Write-Error "File not found: $FilePath"
    exit 1
}
$resolved = (Resolve-Path -LiteralPath $FilePath).Path

$cert = $null
if (-not [string]::IsNullOrWhiteSpace($Thumbprint)) {
    $clean = $Thumbprint.Replace(" ", "").ToUpperInvariant()
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
        $_.Thumbprint -eq $clean -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
    } | Select-Object -First 1
    if (-not $cert) {
        Write-Error "Certificate with thumbprint $Thumbprint was not found in Cert:\CurrentUser\My (or it has no private key / is expired)."
        exit 2
    }
} else {
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
        $_.Subject -eq $Subject -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
    } | Sort-Object NotAfter -Descending | Select-Object -First 1
    if (-not $cert) {
        Write-Error "No valid code signing certificate with subject '$Subject' in Cert:\CurrentUser\My. Run scripts\setup-uiaccess-dev-cert.ps1 first."
        exit 2
    }
}

Write-Host "[sign] File       : $resolved"
Write-Host "[sign] Certificate: $($cert.Subject)"
Write-Host "[sign] Thumbprint : $($cert.Thumbprint)"

Set-AuthenticodeSignature -FilePath $resolved -Certificate $cert -HashAlgorithm SHA256 | Out-Null

$verify = Get-AuthenticodeSignature -FilePath $resolved
$status = $verify.Status
Write-Host "[sign] Signature status : $status"
if ($verify.StatusMessage) {
    Write-Host "[sign] Status message   : $($verify.StatusMessage)"
}
if ($verify.SignerCertificate) {
    Write-Host "[sign] Signer thumbprint: $($verify.SignerCertificate.Thumbprint)"
}

if ($status -eq "Valid") {
    Write-Host "[sign] OK: signature chain is trusted (Valid)."
    exit 0
}

if ($AllowUntrusted -and ($status -eq "UnknownError" -or $status -eq "NotTrusted")) {
    Write-Warning "[sign] Signature attached but NOT trusted yet (status=$status). Run scripts\install-trusted-dev-cert.cmd to import the root certificate into LocalMachine\Root, then verify again."
    exit 0
}

Write-Host "[sign] FAILED: signature status is '$status' (expected Valid)." -ForegroundColor Red
Write-Host "[sign] Please run scripts\install-trusted-dev-cert.cmd (or setup-uiaccess-dev-cert.ps1 as Administrator) to import the root certificate, then retry." -ForegroundColor Red
exit 3
