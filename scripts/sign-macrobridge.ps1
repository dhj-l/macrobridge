# Signs a MacroBridge binary with the local development code signing certificate
# (Subject: CN=MacroBridge Local Code Signing (dhj-local)) using SHA-256.
#
# After signing, the signature is verified with Get-AuthenticodeSignature:
# - Status "Valid" means the certificate chain is trusted by this machine (root imported).
# - Any other status fails with a non-zero exit code and a clear message.
#   (-AllowUntrusted is only for pre-trust local verification: it accepts UnknownError/NotTrusted
#    with a warning so artifacts can be signed before the root certificate is imported.)
#
# Every invocation appends one JSON line (UTF-8) to the signing log (default:
# %TEMP%\macrobridge-sign.log) with timestamp, target path, size, SHA-256, whether the file
# contains the Tauri bundle-type markers (__TAURI_BUNDLE_TYPE_VAR_NSS / __TAURI_BUNDLE_TYPE_VAR_UNK)
# and the Authenticode status/signer thumbprint before and after signing. build-signed-release.ps1
# reads this log to prove the NSIS-embedded exe was signed AFTER Tauri patched it to NSS.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-macrobridge.ps1 -FilePath <exe>
#   optional: -Thumbprint <cert thumbprint>  -AllowUntrusted  -LogPath <path>

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$FilePath,
    [string]$Thumbprint = "",
    [switch]$AllowUntrusted,
    [string]$LogPath = ""
)

$ErrorActionPreference = "Stop"
$Subject = "CN=MacroBridge Local Code Signing (dhj-local)"
if ([string]::IsNullOrWhiteSpace($LogPath)) {
    $LogPath = Join-Path $env:TEMP "macrobridge-sign.log"
}

function Get-BinaryMarkers {
    param([string]$Path)
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    $ascii = [System.Text.Encoding]::ASCII.GetString($bytes)
    $hasNss = $ascii.Contains("__TAURI_BUNDLE_TYPE_VAR_NSS")
    $hasUnk = $ascii.Contains("__TAURI_BUNDLE_TYPE_VAR_UNK")
    return @{ containsNss = $hasNss; containsUnk = $hasUnk }
}

function Get-FileSnapshot {
    param([string]$Path)
    $fi = Get-Item -LiteralPath $Path
    $sig = Get-AuthenticodeSignature -FilePath $Path
    $sha = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    $markers = Get-BinaryMarkers -Path $Path
    $signerThumbprint = ""
    if ($sig.SignerCertificate) {
        $signerThumbprint = $sig.SignerCertificate.Thumbprint
    }
    return @{
        size = [int64]$fi.Length
        sha256 = $sha
        status = [string]$sig.Status
        signerThumbprint = $signerThumbprint
        containsNss = [bool]$markers.containsNss
        containsUnk = [bool]$markers.containsUnk
    }
}

function Write-SignLogEntry {
    param([hashtable]$Entry)
    try {
        $json = $Entry | ConvertTo-Json -Compress -Depth 6
        [System.IO.File]::AppendAllText(
            $LogPath,
            ($json + "`n"),
            (New-Object System.Text.UTF8Encoding($false))
        )
    } catch {
        Write-Warning "[sign] Failed to append signing log '$LogPath': $($_.Exception.Message)"
    }
}

if (-not (Test-Path -LiteralPath $FilePath)) {
    Write-Host "[sign] File not found: $FilePath" -ForegroundColor Red
    exit 1
}
$resolved = (Resolve-Path -LiteralPath $FilePath).Path
$before = Get-FileSnapshot -Path $resolved

$cert = $null
if (-not [string]::IsNullOrWhiteSpace($Thumbprint)) {
    $clean = $Thumbprint.Replace(" ", "").ToUpperInvariant()
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
        $_.Thumbprint -eq $clean -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
    } | Select-Object -First 1
    if (-not $cert) {
        Write-SignLogEntry -Entry ([ordered]@{
            timestamp = (Get-Date).ToString("o")
            filePath = $resolved
            sizeBefore = $before.size
            sizeAfter = $before.size
            sha256Before = $before.sha256
            sha256After = $before.sha256
            containsNss = $before.containsNss
            containsUnk = $before.containsUnk
            statusBefore = $before.status
            statusAfter = $before.status
            signerThumbprintBefore = $before.signerThumbprint
            signerThumbprintAfter = $before.signerThumbprint
            certThumbprint = ""
            result = "CertMissing"
            error = "Certificate with thumbprint $Thumbprint was not found in Cert:\CurrentUser\My (or it has no private key / is expired)."
        })
        Write-Host "[sign] Certificate with thumbprint $Thumbprint was not found in Cert:\CurrentUser\My (or it has no private key / is expired)." -ForegroundColor Red
        exit 2
    }
} else {
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
        $_.Subject -eq $Subject -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
    } | Sort-Object NotAfter -Descending | Select-Object -First 1
    if (-not $cert) {
        Write-SignLogEntry -Entry ([ordered]@{
            timestamp = (Get-Date).ToString("o")
            filePath = $resolved
            sizeBefore = $before.size
            sizeAfter = $before.size
            sha256Before = $before.sha256
            sha256After = $before.sha256
            containsNss = $before.containsNss
            containsUnk = $before.containsUnk
            statusBefore = $before.status
            statusAfter = $before.status
            signerThumbprintBefore = $before.signerThumbprint
            signerThumbprintAfter = $before.signerThumbprint
            certThumbprint = ""
            result = "CertMissing"
            error = "No valid code signing certificate with subject '$Subject' in Cert:\CurrentUser\My."
        })
        Write-Host "[sign] No valid code signing certificate with subject '$Subject' in Cert:\CurrentUser\My. Run scripts\setup-uiaccess-dev-cert.ps1 first." -ForegroundColor Red
        exit 2
    }
}

Write-Host "[sign] File       : $resolved"
Write-Host "[sign] Certificate: $($cert.Subject)"
Write-Host "[sign] Thumbprint : $($cert.Thumbprint)"

$signError = ""
try {
    Set-AuthenticodeSignature -FilePath $resolved -Certificate $cert -HashAlgorithm SHA256 | Out-Null
} catch {
    $signError = $_.Exception.Message
}
$after = Get-FileSnapshot -Path $resolved

$verify = Get-AuthenticodeSignature -FilePath $resolved
$status = [string]$verify.Status
Write-Host "[sign] Signature status : $status"
if ($verify.StatusMessage) {
    Write-Host "[sign] Status message   : $($verify.StatusMessage)"
}
if ($verify.SignerCertificate) {
    Write-Host "[sign] Signer thumbprint: $($verify.SignerCertificate.Thumbprint)"
}

$result = "Failed"
$exitCode = 3
if ($status -eq "Valid") {
    $result = "Valid"
    $exitCode = 0
} elseif ($AllowUntrusted -and ($status -eq "UnknownError" -or $status -eq "NotTrusted")) {
    $result = "Untrusted"
    $exitCode = 0
}

Write-SignLogEntry -Entry ([ordered]@{
    timestamp = (Get-Date).ToString("o")
    filePath = $resolved
    sizeBefore = $before.size
    sizeAfter = $after.size
    sha256Before = $before.sha256
    sha256After = $after.sha256
    containsNss = $after.containsNss
    containsUnk = $after.containsUnk
    statusBefore = $before.status
    statusAfter = $status
    signerThumbprintBefore = $before.signerThumbprint
    signerThumbprintAfter = $after.signerThumbprint
    certThumbprint = $cert.Thumbprint
    result = $result
    error = $signError
})

if ($exitCode -eq 0) {
    if ($result -eq "Valid") {
        Write-Host "[sign] OK: signature chain is trusted (Valid)."
    } else {
        Write-Warning "[sign] Signature attached but NOT trusted yet (status=$status). Run scripts\install-trusted-dev-cert.cmd to import the root certificate into LocalMachine\Root, then verify again."
    }
    exit 0
}

Write-Host "[sign] FAILED: signature status is '$status' (expected Valid)." -ForegroundColor Red
Write-Host "[sign] Please run scripts\install-trusted-dev-cert.cmd (or setup-uiaccess-dev-cert.ps1 as Administrator) to import the root certificate, then retry." -ForegroundColor Red
exit 3
