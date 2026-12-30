# Verifies that a compiled Windows executable embeds the required application manifest strings:
#   - uiAccess="true"
#   - level="asInvoker"
#   - Microsoft.Windows.Common-Controls
#
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File scripts\check-exe-manifest.ps1 -FilePath <exe>

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$FilePath
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path -LiteralPath $FilePath)) {
    Write-Error "File not found: $FilePath"
    exit 1
}
$resolved = (Resolve-Path -LiteralPath $FilePath).Path
$bytes = [System.IO.File]::ReadAllBytes($resolved)
$text = [System.Text.Encoding]::UTF8.GetString($bytes)

$needles = @(
    'uiAccess="true"',
    'level="asInvoker"',
    'Microsoft.Windows.Common-Controls'
)

$allOk = $true
Write-Host "[manifest] Checking: $resolved ($($bytes.Length) bytes)"
foreach ($needle in $needles) {
    $found = $text.Contains($needle)
    if ($found) {
        Write-Host ("[manifest] {0,-36} : FOUND" -f $needle)
    } else {
        Write-Host ("[manifest] {0,-36} : MISSING" -f $needle)
        $allOk = $false
    }
}

if (-not $allOk) {
    Write-Error "Manifest check FAILED for $resolved"
    exit 2
}
Write-Host "[manifest] OK: all required manifest strings are embedded."
exit 0
