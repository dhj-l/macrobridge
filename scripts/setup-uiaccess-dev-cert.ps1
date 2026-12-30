# Creates (idempotently) a local self-signed code signing certificate for MacroBridge
# UIAccess development builds and optionally imports its PUBLIC certificate into the
# LocalMachine trust stores (requires an elevated PowerShell / one UAC confirmation).
#
# Security boundary:
# - Private key stays in Cert:\CurrentUser\My and is created with -KeyExportPolicy NonExportable.
# - Only the PUBLIC .cer is exported to disk; the private key is never exported.
# - This script NEVER modifies LocalMachine trust stores unless running elevated
#   (or -InstallTrust is passed from an elevated process).
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\setup-uiaccess-dev-cert.ps1
#   (elevated) ... -InstallTrust
#   Or double-click scripts\install-trusted-dev-cert.cmd for a single UAC prompt.

[CmdletBinding()]
param(
    [switch]$InstallTrust,
    [string]$CerPath = ""
)

$ErrorActionPreference = "Stop"
$Subject = "CN=MacroBridge Local Code Signing (dhj-local)"

if ([string]::IsNullOrWhiteSpace($CerPath)) {
    $CerDir = Join-Path $env:LOCALAPPDATA "MacroBridge\certs"
    $CerPath = Join-Path $CerDir "MacroBridge-Local-CodeSigning.cer"
}

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

Write-Host "[1/4] Looking for an existing code signing certificate in Cert:\CurrentUser\My ..."
$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
    $_.Subject -eq $Subject -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
} | Sort-Object NotAfter -Descending | Select-Object -First 1

if (-not $cert) {
    Write-Host "      Not found. Creating self-signed code signing certificate ..."
    $cert = New-SelfSignedCertificate `
        -Type CodeSigningCert `
        -Subject $Subject `
        -CertStoreLocation "Cert:\CurrentUser\My" `
        -KeyAlgorithm RSA `
        -KeyLength 3072 `
        -HashAlgorithm SHA256 `
        -KeyUsage DigitalSignature `
        -KeyExportPolicy NonExportable `
        -NotAfter (Get-Date).AddYears(5)
    Write-Host "      Created new certificate."
} else {
    Write-Host "      Reusing existing certificate."
}

$thumb = $cert.Thumbprint
Write-Host "      Subject   : $($cert.Subject)"
Write-Host "      Thumbprint: $thumb"
Write-Host "      NotAfter  : $($cert.NotAfter)"

Write-Host "[2/4] Exporting PUBLIC certificate only (no private key) ..."
$cerDir = Split-Path -Parent $CerPath
if (-not (Test-Path -LiteralPath $cerDir)) {
    New-Item -ItemType Directory -Path $cerDir -Force | Out-Null
}
Export-Certificate -Cert $cert -FilePath $CerPath -Type CERT -Force | Out-Null
Write-Host "      Public certificate: $CerPath"

$isAdmin = Test-IsAdmin
$doImport = $InstallTrust.IsPresent -or $isAdmin

if (-not $doImport) {
    Write-Host "[3/4] Trust import skipped: current PowerShell is NOT running as Administrator."
    Write-Host "      For Windows UIAccess, the signing certificate must chain to a trusted root in"
    Write-Host "      LocalMachine\Root (and LocalMachine\TrustedPublisher is also recommended)."
    Write-Host "      Please right-click PowerShell -> Run as administrator and run this script again,"
    Write-Host "      OR double-click scripts\install-trusted-dev-cert.cmd to trigger one UAC prompt."
    Write-Host "[4/4] Done (certificate created; system trust stores NOT modified)."
    exit 0
}

if (-not $isAdmin) {
    Write-Error "-InstallTrust requires an elevated (Administrator) PowerShell. Right-click PowerShell -> Run as administrator, or run scripts\install-trusted-dev-cert.cmd."
    exit 1
}

Write-Host "[3/4] Importing public certificate into LocalMachine trust stores ..."
$rootStore = "Cert:\LocalMachine\Root"
$pubStore = "Cert:\LocalMachine\TrustedPublisher"

$existingRoot = @(Get-ChildItem $rootStore | Where-Object { $_.Thumbprint -eq $thumb })
if ($existingRoot.Count -eq 0) {
    Import-Certificate -FilePath $CerPath -CertStoreLocation $rootStore | Out-Null
}
$existingPub = @(Get-ChildItem $pubStore | Where-Object { $_.Thumbprint -eq $thumb })
if ($existingPub.Count -eq 0) {
    Import-Certificate -FilePath $CerPath -CertStoreLocation $pubStore | Out-Null
}

$okRoot = @(Get-ChildItem $rootStore | Where-Object { $_.Thumbprint -eq $thumb }).Count -gt 0
$okPub = @(Get-ChildItem $pubStore | Where-Object { $_.Thumbprint -eq $thumb }).Count -gt 0
if (-not ($okRoot -and $okPub)) {
    Write-Error "Trust import verification failed (Root=$okRoot, TrustedPublisher=$okPub)."
    exit 2
}

Write-Host "      Imported and verified in LocalMachine\Root and LocalMachine\TrustedPublisher."
Write-Host "[4/4] Success. Thumbprint: $thumb"
Write-Host "      Next: run scripts\build-signed-release.ps1 to build and sign MacroBridge."
exit 0
