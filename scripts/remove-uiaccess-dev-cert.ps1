# Removes ONLY certificates whose Subject is EXACTLY
#   CN=MacroBridge Local Code Signing (dhj-local)
# from LocalMachine\Root, LocalMachine\TrustedPublisher and CurrentUser\My.
#
# Safety:
# - Every candidate is re-checked for exact Subject equality right before removal.
# - No wildcard / batch cleanup of the root store is ever performed.
# - LocalMachine stores require an elevated (Administrator) PowerShell; without elevation
#   those stores are skipped with a warning and the script exits non-zero so you can re-run elevated.

[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
$Subject = "CN=MacroBridge Local Code Signing (dhj-local)"

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

$isAdmin = Test-IsAdmin
$stores = @(
    "Cert:\LocalMachine\Root",
    "Cert:\LocalMachine\TrustedPublisher",
    "Cert:\CurrentUser\My"
)

$totalRemoved = 0
$skippedMachineStores = $false

foreach ($store in $stores) {
    $isMachineStore = $store -like "Cert:\LocalMachine\*"
    if ($isMachineStore -and -not $isAdmin) {
        Write-Warning "Skipping $store (requires an elevated Administrator PowerShell)."
        $skippedMachineStores = $true
        continue
    }

    $targets = @(Get-ChildItem $store -ErrorAction SilentlyContinue | Where-Object { $_.Subject -eq $Subject })
    if ($targets.Count -eq 0) {
        Write-Host "No exact-subject certificate in $store."
        continue
    }

    foreach ($item in $targets) {
        # Double-check exact subject equality immediately before deleting; never touch other certs.
        if ($item.Subject -ne $Subject) {
            continue
        }
        Write-Host "Removing exact-subject certificate from ${store}: Thumbprint=$($item.Thumbprint)"
        Remove-Item -Path $item.PSPath -Force
        $totalRemoved += 1
    }
}

Write-Host "Removed $totalRemoved certificate(s) with exact subject: $Subject"
if ($skippedMachineStores) {
    Write-Host "Re-run this script from an Administrator PowerShell to clean LocalMachine stores."
    exit 1
}
exit 0
