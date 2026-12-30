@echo off
setlocal
set "MB_CERT_SCRIPT=%~dp0setup-uiaccess-dev-cert.ps1"
echo ======================================================================
echo  MacroBridge local code signing certificate - Trust Setup
echo  This will show ONE UAC prompt and import the PUBLIC certificate
echo  into LocalMachine\Root and LocalMachine\TrustedPublisher.
echo  The private key never leaves Cert:\CurrentUser\My.
echo ======================================================================
echo.
powershell -NoProfile -ExecutionPolicy Bypass -Command "$q = [string][char]34; $p = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-File', ($q + $env:MB_CERT_SCRIPT + $q), '-InstallTrust'); exit $p.ExitCode"
set "RC=%ERRORLEVEL%"
echo.
if "%RC%"=="0" (
  echo [OK] Trust setup finished. You can close this window.
) else (
  echo [ERROR] Trust setup failed or the UAC prompt was cancelled ^(exit code %RC%^).
)
echo.
pause
exit /b %RC%
