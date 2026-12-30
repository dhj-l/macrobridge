# Verifies the MacroBridge release artifacts and (when present) the installed copy.
# Read-only, runs with normal user privileges.
#
# Checks:
#   1. target\release\macrobridge-desktop.exe: contains uiAccess="true" + asInvoker,
#      contains __TAURI_BUNDLE_TYPE_VAR_UNK, Authenticode status Valid.
#   2. target\release\bundle\nsis\MacroBridge_0.1.0_x64-setup.exe: Authenticode status Valid.
#   3. C:\Program Files\MacroBridge\macrobridge-desktop.exe (if installed): MUST contain
#      __TAURI_BUNDLE_TYPE_VAR_NSS and Authenticode status Valid. This is the regression point:
#      Tauri's NSIS bundler patches UNK -> NSS inside the embedded exe, so signing before
#      bundling leaves the installed copy with HashMismatch and UIAccess refuses to start it.
#      If the installed file does not exist the check is reported as SKIP.
#
# Exit code: 0 when every applicable check passes, 1 otherwise.

[CmdletBinding()]
param(
    [string]$Root = "",
    [string]$InstalledExePath = "C:\Program Files\MacroBridge\macrobridge-desktop.exe"
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($Root)) {
    $Root = Split-Path -Parent $PSScriptRoot
}
$exePath = Join-Path $Root "target\release\macrobridge-desktop.exe"
$setupPath = Join-Path $Root "target\release\bundle\nsis\MacroBridge_0.1.0_x64-setup.exe"

$script:failed = 0

function Get-AsciiContent {
    param([string]$Path)
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    return [System.Text.Encoding]::ASCII.GetString($bytes)
}

function Write-CheckResult {
    param([string]$Status, [string]$Message)
    $color = "Gray"
    if ($Status -eq "PASS") { $color = "Green" }
    elseif ($Status -eq "FAIL") { $color = "Red" }
    elseif ($Status -eq "SKIP") { $color = "Yellow" }
    Write-Host ("[{0}] {1}" -f $Status, $Message) -ForegroundColor $color
}

function Test-Signature {
    param([string]$Label, [string]$Path)
    $sig = Get-AuthenticodeSignature -FilePath $Path
    $signer = ""
    if ($sig.SignerCertificate) {
        $signer = " signer=$($sig.SignerCertificate.Subject) ($($sig.SignerCertificate.Thumbprint))"
    }
    if ([string]$sig.Status -eq "Valid") {
        Write-CheckResult "PASS" "$Label signature Valid.$signer"
        return $true
    }
    $msg = ""
    if ($sig.StatusMessage) { $msg = " message=$($sig.StatusMessage)" }
    Write-CheckResult "FAIL" "$Label signature status is '$($sig.Status)' (expected Valid).$msg$signer"
    return $false
}

function Get-FileFacts {
    param([string]$Label, [string]$Path)
    $fi = Get-Item -LiteralPath $Path
    $sha = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    Write-Host ("  {0}: size={1} modified={2} sha256={3}" -f $Label, $fi.Length, $fi.LastWriteTime.ToString("yyyy-MM-dd HH:mm:ss"), $sha)
}

Write-Host "================ verify-release-artifacts ================"

# 1. Release exe (UNK marker, uiAccess manifest, Valid signature).
if (-not (Test-Path -LiteralPath $exePath)) {
    Write-CheckResult "FAIL" "Release exe missing: $exePath"
} else {
    Write-Host "--- 1. Release exe: $exePath"
    Get-FileFacts "release-exe" $exePath
    $ascii = Get-AsciiContent -Path $exePath
    $hasUiAccess = $ascii.Contains('uiAccess="true"')
    $hasAsInvoker = $ascii.Contains('level="asInvoker"')
    $hasUnk = $ascii.Contains("__TAURI_BUNDLE_TYPE_VAR_UNK")
    $hasNss = $ascii.Contains("__TAURI_BUNDLE_TYPE_VAR_NSS")
    if ($hasUiAccess) { Write-CheckResult "PASS" "Release exe contains uiAccess=`"true`"." }
    else { Write-CheckResult "FAIL" "Release exe is missing uiAccess=`"true`"."; $script:failed++ }
    if ($hasAsInvoker) { Write-CheckResult "PASS" "Release exe contains level=`"asInvoker`"." }
    else { Write-CheckResult "FAIL" "Release exe is missing level=`"asInvoker`"."; $script:failed++ }
    if ($hasUnk) { Write-CheckResult "PASS" "Release exe contains __TAURI_BUNDLE_TYPE_VAR_UNK." }
    else { Write-CheckResult "FAIL" "Release exe is missing __TAURI_BUNDLE_TYPE_VAR_UNK (containsNss=$hasNss)."; $script:failed++ }
    if (-not (Test-Signature -Label "Release exe" -Path $exePath)) { $script:failed++ }
}

# 2. NSIS installer.
if (-not (Test-Path -LiteralPath $setupPath)) {
    Write-CheckResult "FAIL" "NSIS installer missing: $setupPath"
} else {
    Write-Host "--- 2. NSIS installer: $setupPath"
    Get-FileFacts "nsis-setup" $setupPath
    if (-not (Test-Signature -Label "NSIS installer" -Path $setupPath)) { $script:failed++ }
}

# 3. Installed copy (the real regression guard).
if (-not (Test-Path -LiteralPath $InstalledExePath)) {
    Write-CheckResult "SKIP" "Installed copy not found at $InstalledExePath (not installed yet)."
} else {
    Write-Host "--- 3. Installed copy: $InstalledExePath"
    Get-FileFacts "installed-exe" $InstalledExePath
    $installedAscii = Get-AsciiContent -Path $InstalledExePath
    $installedHasNss = $installedAscii.Contains("__TAURI_BUNDLE_TYPE_VAR_NSS")
    $installedHasUnk = $installedAscii.Contains("__TAURI_BUNDLE_TYPE_VAR_UNK")
    if ($installedHasNss) {
        Write-CheckResult "PASS" "Installed exe contains __TAURI_BUNDLE_TYPE_VAR_NSS."
    } else {
        Write-CheckResult "FAIL" "Installed exe is missing __TAURI_BUNDLE_TYPE_VAR_NSS (containsUnk=$installedHasUnk)."
        $script:failed++
    }
    if (-not (Test-Signature -Label "Installed exe" -Path $InstalledExePath)) {
        $script:failed++
        Write-Host "  Reinstall the fixed installer (right-click Run as administrator, keep C:\Program Files\MacroBridge) to replace this stale copy." -ForegroundColor Yellow
    }
}

Write-Host "=========================================================="
if ($script:failed -gt 0) {
    Write-Host "[FAIL] verify-release-artifacts failed with $($script:failed) failed check(s)." -ForegroundColor Red
    exit 1
}
Write-Host "[PASS] verify-release-artifacts: all applicable checks passed." -ForegroundColor Green
exit 0
