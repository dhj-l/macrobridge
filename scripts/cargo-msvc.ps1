# 在 PowerShell 下加载 VS 2022 C++ Build Tools 环境后执行 cargo（透传全部原始参数到 cargo，不做参数名绑定）。
# 用法：
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-msvc.ps1 test -p core-types
param()

$ErrorActionPreference = "Stop"
$CargoArgs = @($args)
$root = Split-Path -Parent $PSScriptRoot

if (-not (Get-Command link.exe -ErrorAction SilentlyContinue)) {
    $vswhereCandidates = @(
        "C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe",
        "D:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe"
    )
    $vswhere = $vswhereCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $vswhere) {
        throw "未找到 vswhere.exe，请确认已安装 Visual Studio 2022 Build Tools（含 C++ 工作负载）。"
    }
    $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (-not $vsPath) {
        throw "未找到含 MSVC v143 x64 生成工具的 Visual Studio 实例。"
    }
    $devShellModule = Join-Path $vsPath "Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
    Import-Module $devShellModule
    Enter-VsDevShell -VsInstallPath $vsPath -SkipAutomaticLocation -DevCmdArguments "-arch=x64 -host_arch=x64" | Out-Null
}

$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if ((Test-Path $cargoBin) -and ($env:PATH -notlike "*$cargoBin*")) {
    $env:PATH = "$cargoBin;$env:PATH"
}

Set-Location $root
& cargo @CargoArgs
exit $LASTEXITCODE
