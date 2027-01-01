@echo off
setlocal
rem Trusts the public MacroBridge release signing certificate (PUBLIC key only) so
rem this machine accepts cloud-built, signed MacroBridge releases. Shows ONE UAC prompt.
rem Usage: double-click, or run scripts\install-release-cert.cmd [path\to\cert.cer]

set "MB_CERT_SCRIPT=%~dp0trust-certificate.ps1"
set "MB_CERT_FILE=%~dp0..\docs\certs\MacroBridge-Local-CodeSigning.cer"
if not "%~1"=="" set "MB_CERT_FILE=%~1"

powershell -NoProfile -ExecutionPolicy Bypass -Command "$q = [string][char]34; $p = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-File', ($q + $env:MB_CERT_SCRIPT + $q), '-CerPath', ($q + $env:MB_CERT_FILE + $q)); exit $p.ExitCode"
set "RC=%ERRORLEVEL%"
echo.
if "%RC%"=="0" (
  echo [OK] Release signing certificate trusted. You can now run the MacroBridge installer.
) else (
  echo [ERROR] Trust import failed or the UAC prompt was cancelled ^(exit code %RC%^).
)
echo.
pause
exit /b %RC%
