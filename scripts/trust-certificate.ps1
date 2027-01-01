# Imports the PUBLIC MacroBridge release signing certificate into the local machine
# trust stores so Windows accepts the uiAccess="true" MacroBridge release binaries
# signed by the cloud CI/CD release workflow. Must run elevated (Administrator).
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$CerPath
)

$ErrorActionPreference = "Stop"

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Error "This script requires an elevated (Administrator) PowerShell."
    exit 2
}

if (-not (Test-Path -LiteralPath $CerPath)) {
    Write-Error "Certificate file not found: $CerPath"
    exit 1
}

$resolved = (Resolve-Path -LiteralPath $CerPath).Path
Write-Host "[trust] Certificate file: $resolved"
$imported = Import-Certificate -FilePath $resolved -CertStoreLocation Cert:\LocalMachine\Root
Import-Certificate -FilePath $resolved -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null

$thumb = $imported.Thumbprint
$inRoot = @(Get-ChildItem Cert:\LocalMachine\Root | Where-Object { $_.Thumbprint -eq $thumb }).Count -gt 0
$inPub = @(Get-ChildItem Cert:\LocalMachine\TrustedPublisher | Where-Object { $_.Thumbprint -eq $thumb }).Count -gt 0
if (-not ($inRoot -and $inPub)) {
    Write-Error "Trust import verification failed (Root=$inRoot, TrustedPublisher=$inPub)."
    exit 3
}

Write-Host "[trust] Imported and verified in LocalMachine\Root and LocalMachine\TrustedPublisher."
Write-Host "[trust] Subject   : $($imported.Subject)"
Write-Host "[trust] Thumbprint: $thumb"
exit 0
