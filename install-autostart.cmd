@echo off
rem Adds the widget to Windows startup (current user). Run again to refresh. To remove: install-autostart.cmd -Remove
where pwsh >nul 2>nul && (pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-autostart.ps1" %*) || (powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-autostart.ps1" %*)
pause
