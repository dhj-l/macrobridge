# Builds the MacroBridge release desktop exe and NSIS installer and signs them at the
# correct time via Tauri's official bundle.windows.signCommand.
#
# Why signCommand (and why the old "hash unchanged" check was wrong)?
# Tauri's NSIS bundler patches the main exe bundle-type marker in place before packing:
#   __TAURI_BUNDLE_TYPE_VAR_UNK -> __TAURI_BUNDLE_TYPE_VAR_NSS
# and restores the source exe afterwards. Signing the exe BEFORE `tauri build` therefore
# leaves the copy embedded in the installer with a stale signature (HashMismatch after
# installation, which makes Windows reject the uiAccess="true" exe with a UIAccess
# referral error). The old script compared the source exe SHA-256 before/after bundling,
# but Tauri restores the source file, so the hash stayed identical even though the
# embedded copy was patched and its signature broken.
#
# With bundle.windows.signCommand configured (via a temporary merged config file so the
# base tauri.conf.json stays usable on machines without the trusted root certificate),
# Tauri calls scripts\sign-macrobridge.ps1:
#   - right after patching the main exe to NSS (before NSIS packs it);
#   - for NSIS plugin DLLs;
#   - after makensis produces the NSIS installer.
# The script then reads the structured signing log and asserts:
#   - an NSS main exe entry with Status=Valid exists;
#   - the NSIS installer entry with Status=Valid exists.
# Finally it signs the restored (UNK) release exe so target\release is also a Valid UNK
# artifact, runs check-exe-manifest.ps1 and verify-release-artifacts.ps1.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-signed-release.ps1
#   optional: -SignLogPath <path> (default %TEMP%\macrobridge-sign.log)
#
# Normal user flow:
#   1) Double-click scripts\install-trusted-dev-cert.cmd  (one UAC prompt, imports root cert)
#   2) Run this script (normal PowerShell is enough; it does not modify trust stores)
#   3) Double-click target\release\bundle\nsis\MacroBridge_<version>_x64-setup.exe (installs perMachine)

[CmdletBinding()]
param(
    [string]$SignLogPath = ""
)

$ErrorActionPreference = "Stop"

# Ensure cargo is on PATH for `tauri build` (cargo metadata is invoked by the Tauri CLI).
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if ((Test-Path -LiteralPath $cargoBin) -and ($env:PATH -notlike "*$cargoBin*")) {
    $env:PATH = "$cargoBin;$env:PATH"
}

$root = Split-Path -Parent $PSScriptRoot
$desktopDir = Join-Path $root "apps\desktop"
$tauriConfigPath = Join-Path $desktopDir "src-tauri\tauri.conf.json"
$productVersion = [string](Get-Content -LiteralPath $tauriConfigPath -Raw -Encoding UTF8 | ConvertFrom-Json).version
if ([string]::IsNullOrWhiteSpace($productVersion)) {
    Write-Host "[ERROR] Cannot read product version from $tauriConfigPath." -ForegroundColor Red
    exit 4
}
$exePath = Join-Path $root "target\release\macrobridge-desktop.exe"
$setupPath = Join-Path $root "target\release\bundle\nsis\MacroBridge_${productVersion}_x64-setup.exe"
$signScript = Join-Path $PSScriptRoot "sign-macrobridge.ps1"
$manifestScript = Join-Path $PSScriptRoot "check-exe-manifest.ps1"
$verifyScript = Join-Path $PSScriptRoot "verify-release-artifacts.ps1"
$certScript = Join-Path $PSScriptRoot "setup-uiaccess-dev-cert.ps1"
$Subject = "CN=MacroBridge Local Code Signing (dhj-local)"
if ([string]::IsNullOrWhiteSpace($SignLogPath)) {
    $SignLogPath = Join-Path $env:TEMP "macrobridge-sign.log"
}

function Fail-Build {
    param([string]$Message, [int]$ExitCode = 4)
    Write-Host "[ERROR] $Message" -ForegroundColor Red
    exit $ExitCode
}

function Invoke-Checked {
    param([string]$Label, [scriptblock]$Action)
    Write-Host "==== $Label ===="
    & $Action
    if ($LASTEXITCODE -ne 0) {
        Fail-Build "$Label failed with exit code $LASTEXITCODE." 2
    }
}

function Get-Sha256 {
    param([string]$Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}

function Get-AsciiContent {
    param([string]$Path)
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    return [System.Text.Encoding]::ASCII.GetString($bytes)
}

# 0. Ensure the local code signing certificate exists (non-admin: only creates in CurrentUser\My).
$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
    $_.Subject -eq $Subject -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
} | Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $cert) {
    Write-Host "No local code signing certificate found; running setup-uiaccess-dev-cert.ps1 (creates certificate only) ..."
    & $certScript
    if ($LASTEXITCODE -ne 0) { Fail-Build "Certificate setup failed." 1 }
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
        $_.Subject -eq $Subject -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date)
    } | Sort-Object NotAfter -Descending | Select-Object -First 1
    if (-not $cert) { Fail-Build "Certificate still missing after setup." 1 }
}
Write-Host "Using certificate: $($cert.Subject) ($($cert.Thumbprint))"

# Reset the signing log so assertions only see invocations from this build.
if (Test-Path -LiteralPath $SignLogPath) {
    Remove-Item -LiteralPath $SignLogPath -Force
}
Write-Host "Signing log: $SignLogPath"

# 1. Build the frontend explicitly, then let Tauri build the release exe + NSIS bundle in one
#    invocation with signCommand injected through a temporary merged config file.
# Prefer PowerShell 7 (pwsh) for child signing/verification scripts when available: on CI the
# parent step runs under pwsh, and launching Windows PowerShell 5.1 from it inherits a PS 7
# PSModulePath that breaks autoloading of Microsoft.PowerShell.Security cmdlets.
$pwshCommand = Get-Command pwsh -ErrorAction SilentlyContinue
$signShell = if ($pwshCommand) { "pwsh" } else { "powershell" }
$signConfigPath = Join-Path $env:TEMP "macrobridge-tauri-sign-config.json"
$signConfig = [ordered]@{
    build = [ordered]@{
        beforeBuildCommand = "node -e 0"
    }
    bundle = [ordered]@{
        windows = [ordered]@{
            signCommand = [ordered]@{
                cmd = $signShell
                args = @(
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    $signScript,
                    "-FilePath",
                    "%1",
                    "-LogPath",
                    $SignLogPath
                )
            }
        }
    }
}
$signConfigJson = $signConfig | ConvertTo-Json -Depth 8
[System.IO.File]::WriteAllText(
    $signConfigPath,
    $signConfigJson,
    (New-Object System.Text.UTF8Encoding($false))
)

# Remove any previous exe so cargo relinks a fresh unsigned binary. Tauri copies this
# pre-patch exe before bundling and restores it afterwards; if it were already signed from an
# older run, the post-patch re-sign would operate on a stale signature.
if (Test-Path -LiteralPath $exePath) {
    Remove-Item -LiteralPath $exePath -Force
    Write-Host "Removed previous release exe to force a fresh unsigned build."
}

Invoke-Checked "Frontend build (pnpm --dir apps/desktop build)" {
    pnpm --dir $desktopDir build
}

Invoke-Checked "Tauri build with signCommand (pnpm --dir apps/desktop tauri build --bundles nsis)" {
    pnpm --dir $desktopDir tauri build --bundles nsis --config $signConfigPath
}

if (-not (Test-Path -LiteralPath $exePath)) {
    Fail-Build "Release exe not found after build: $exePath" 4
}
if (-not (Test-Path -LiteralPath $setupPath)) {
    Fail-Build "NSIS installer not found after build: $setupPath" 4
}

# 2. Read the structured signing log written by sign-macrobridge.ps1.
if (-not (Test-Path -LiteralPath $SignLogPath)) {
    Fail-Build "Signing log was not created: $SignLogPath (signCommand was probably not invoked)." 4
}
$signEntries = @()
foreach ($line in (Get-Content -LiteralPath $SignLogPath -Encoding UTF8)) {
    if ([string]::IsNullOrWhiteSpace($line)) { continue }
    try {
        $signEntries += ($line | ConvertFrom-Json)
    } catch {
        Fail-Build "Signing log contains an unparsable line: $line" 4
    }
}
if ($signEntries.Count -eq 0) {
    Fail-Build "Signing log is empty: $SignLogPath" 4
}

Write-Host ""
Write-Host "================ Signing log summary ================"
foreach ($entry in $signEntries) {
    Write-Host ("{0} | nss={1} unk={2} | {3} -> {4} | {5}" -f `
        $entry.timestamp, $entry.containsNss, $entry.containsUnk, $entry.statusBefore, $entry.statusAfter, $entry.filePath)
}
Write-Host "====================================================="

$nssExeEntry = $signEntries | Where-Object {
    ($_.filePath -ieq $exePath) -and ($_.containsNss -eq $true) -and ($_.statusAfter -eq "Valid")
} | Select-Object -Last 1
if (-not $nssExeEntry) {
    Fail-Build "Signing log has no Valid signature entry for the NSS-patched main exe ($exePath). signCommand likely ran before the UNK->NSS patch or did not run." 4
}
Write-Host "[OK] NSS main exe was signed after patching: sha256=$($nssExeEntry.sha256After) status=$($nssExeEntry.statusAfter)"

$setupEntry = $signEntries | Where-Object {
    ($_.filePath -ieq $setupPath) -and ($_.statusAfter -eq "Valid")
} | Select-Object -Last 1
if (-not $setupEntry) {
    Fail-Build "Signing log has no Valid signature entry for the NSIS installer ($setupPath)." 4
}
Write-Host "[OK] NSIS installer was signed: sha256=$($setupEntry.sha256After) status=$($setupEntry.statusAfter)"

# 3. Tauri restores the pre-patch copy of the main exe after bundling (UNK, unsigned when
#    freshly built). Sign it too so target\release\macrobridge-desktop.exe is a Valid UNK
#    artifact for local runs and verify-release-artifacts.ps1.
$restoredAscii = Get-AsciiContent -Path $exePath
if (-not $restoredAscii.Contains("__TAURI_BUNDLE_TYPE_VAR_UNK")) {
    Fail-Build "Restored release exe does not contain __TAURI_BUNDLE_TYPE_VAR_UNK; unexpected state." 4
}
Write-Host "Signing restored UNK release exe ..."
& $signShell -NoProfile -ExecutionPolicy Bypass -File $signScript -FilePath $exePath -LogPath $SignLogPath
if ($LASTEXITCODE -ne 0) {
    Fail-Build "Signing restored release exe failed with exit code $LASTEXITCODE." 3
}

# 4. Manifest check on the restored release exe.
& $manifestScript -FilePath $exePath
if ($LASTEXITCODE -ne 0) { Fail-Build "Manifest check failed." 4 }

# 5. Final artifact report (no "hash unchanged" claim: Tauri restores the source exe after packing).
Write-Host ""
Write-Host "================ Final artifacts ================"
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
}

# 6. Run the post-delivery verification script (checks release exe, installer, and the
#    installed copy if present). Propagate its non-zero exit code.
& $signShell -NoProfile -ExecutionPolicy Bypass -File $verifyScript
$verifyExit = $LASTEXITCODE
if ($verifyExit -ne 0) {
    Write-Host "[ERROR] verify-release-artifacts.ps1 reported failures (exit $verifyExit). See PASS/FAIL lines above." -ForegroundColor Red
    exit $verifyExit
}
exit 0
