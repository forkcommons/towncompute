@echo off
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0hubctl.ps1" start > "%ProgramData%\TownCompute-hubctl.log" 2>&1
exit /b %ERRORLEVEL%
