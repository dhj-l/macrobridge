# Builds the MacroBridge release desktop exe and NSIS installer, signs BOTH with the local
# development code signing certificate, and verifies manifest + signature status.
#
# Why two build phases?
# - The NSIS installer embeds target\release\macrobridge-desktop.exe, so the exe must be signed
#   BEFORE the installer is packed.
# - Phase 2 bundles NSIS without rebuilding the frontend (beforeBuildCommand is overridden to a
#   no-op in BOTH phases so TAURI_CONFIG stays identical and cargo does not relink the exe).
#   The script also compares the exe SHA-256 before/after phase 2 to prove the signature survived.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-signed-release.ps1
#   optional: -AllowUntrusted  (pre-trust local verification: signature attached, status UnknownError)
#
# Normal user flow:
#   1) Double-click scripts\install-trusted-dev-cert.cmd  (one UAC prompt, imports root cert)
#   2) Run this script (may be run from a normal PowerShell; it does not modify trust stores)
#   3) Double-click target\release\bundle\nsis\MacroBridge_0.1.0_x64-setup.exe (installs perMachine)

[CmdletBinding()]
param(
    [switch]$AllowUntrusted
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$desktopDir = Join-Path $root "apps\desktop"
$exePath = Join-Path $root "target\release\macrobridge-desktop.exe"
$setupPath = Join-Path $root "target\release\bundle\nsis\MacroBridge_0.1.0_x64-setup.exe"
$signScript = Join-Path $PSScriptRoot "sign-macrobridge.ps1"
$manifestScript = Join-Path $PSScriptRoot "check-exe-manifest.ps1"
$certScript = Join-Path $PSScriptRoot "setup-uiaccess-dev-cert.ps1"
$Subject = "CN=MacroBridge Local Code Signing (dhj-local)"
# Pass the config override as a UTF-8 JSON file (PowerShell 5 strips embedded double quotes when
# passing JSON strings directly to native executables). Same path/content in both phases keeps
# TAURI_CONFIG identical so cargo's build-script fingerprint does not change between phases.
$noopConfigPath = Join-Path $env:TEMP "macrobridge-tauri-noop-before-build.json"
[System.IO.File]::WriteAllText(
    $noopConfigPath,
    '{"build":{"beforeBuildCommand":"node -e 0"}}',
    (New-Object System.Text.UTF8Encoding($false))
)

function Invoke-Checked {
    param([string]$Label, [scriptblock]$Action)
    Write-Host "==== $Label ===="
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "$Label failed with exit code $LASTEXITCODE"
    }
}

function Get-Sha256 {
    param([string]$Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}

# 0. Ensure the local code signing certificate exists (non-admin: only creates in CurrentUser\My).
$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
    $_.Subject -eq $Subject -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
} | Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $cert) {
    Write-Host "No local code signing certificate found; running setup-uiaccess-dev-cert.ps1 (creates certificate only) ..."
    & $certScript
    if ($LASTEXITCODE -ne 0) { throw "Certificate setup failed." }
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
        $_.Subject -eq $Subject -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
    } | Sort-Object NotAfter -Descending | Select-Object -First 1
    if (-not $cert) { throw "Certificate still missing after setup." }
}
Write-Host "Using certificate: $($cert.Subject) ($($cert.Thumbprint))"

# 1. Phase 1: build frontend + release exe (no bundle).
Invoke-Checked "Frontend build (pnpm --dir apps/desktop build)" {
    pnpm --dir $desktopDir build
}
Invoke-Checked "Phase 1: tauri build --no-bundle" {
    pnpm --dir $desktopDir tauri build --no-bundle --config $noopConfigPath
}

# 2. Verify manifest strings in the freshly built exe.
& $manifestScript -FilePath $exePath
if ($LASTEXITCODE -ne 0) { throw "Manifest check failed." }

# 3. Sign the main exe.
$signArgs = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $signScript, "-FilePath", $exePath)
if ($AllowUntrusted) { $signArgs += "-AllowUntrusted" }
& powershell @signArgs
if ($LASTEXITCODE -ne 0) { throw "Signing main exe failed with exit code $LASTEXITCODE." }
$exeHashAfterSign = Get-Sha256 -Path $exePath
Write-Host "Main exe SHA-256 after signing: $exeHashAfterSign"

# 4. Phase 2: bundle NSIS only (no frontend rebuild, same --config => cargo must not relink).
Invoke-Checked "Phase 2: tauri build --bundles nsis" {
    pnpm --dir $desktopDir tauri build --bundles nsis --config $noopConfigPath
}

# 5. Prove the signed exe was not rebuilt/relinked during bundling.
$exeHashAfterBundle = Get-Sha256 -Path $exePath
if ($exeHashAfterBundle -ne $exeHashAfterSign) {
    throw "Main exe changed during bundling ($exeHashAfterSign -> $exeHashAfterBundle); signature may be lost. Check tauri.conf.json / build hooks."
}
& $manifestScript -FilePath $exePath
if ($LASTEXITCODE -ne 0) { throw "Manifest check failed after bundling." }

if (-not (Test-Path -LiteralPath $setupPath)) {
    throw "NSIS installer not found: $setupPath"
}

# 6. Sign the NSIS installer.
$setupSignArgs = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $signScript, "-FilePath", $setupPath)
if ($AllowUntrusted) { $setupSignArgs += "-AllowUntrusted" }
& powershell @setupSignArgs
if ($LASTEXITCODE -ne 0) { throw "Signing NSIS installer failed with exit code $LASTEXITCODE." }

# 7. Final report.
Write-Host ""
Write-Host "================ Final artifacts ================"
$allValid = $true
foreach ($path in @($exePath, $setupPath)) {
    $fi = Get-Item -LiteralPath $path
    $sig = Get-AuthenticodeSignature -FilePath $path
    $sha = Get-Sha256 -Path $path
    Write-Host "Path        : $($fi.FullName)"
    Write-Host "Size        : $($fi.Length) bytes"
    Write-Host "Modified    : $($fi.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss'))"
    Write-Host "SHA-256     : $sha"
    Write-Host "Sig status  : $($sig.Status)"
    if ($sig.SignerCertificate) { Write-Host "Signer      : $($sig.SignerCertificate.Subject) ($($sig.SignerCertificate.Thumbprint))" }
    Write-Host "------------------------------------------------"
    if ($sig.Status -ne "Valid") { $allValid = $false }
}

if ($allValid) {
    Write-Host "[OK] Both artifacts are signed and trusted (Status=Valid)."
    exit 0
}
if ($AllowUntrusted) {
    Write-Warning "[WARN] Artifacts are signed but NOT trusted yet (Status != Valid). Import the root certificate with scripts\install-trusted-dev-cert.cmd and re-verify before relying on UIAccess."
    exit 0
}
Write-Error "[ERROR] Signature verification failed (Status != Valid). Import the root certificate first."
exit 3
