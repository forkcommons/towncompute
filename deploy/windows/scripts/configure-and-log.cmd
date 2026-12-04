@echo off
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0configure.ps1" -InstallDir "%~dp0.." %* > "%ProgramData%\TownCompute-configure.log" 2>&1
exit /b %ERRORLEVEL%
