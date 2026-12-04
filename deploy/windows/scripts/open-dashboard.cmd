@echo off
powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0open-dashboard.ps1"
exit /b %ERRORLEVEL%
