@echo off
setlocal
powershell.exe -NoProfile -File "%~dp0scripts\run.ps1" %*
exit /b %ERRORLEVEL%
