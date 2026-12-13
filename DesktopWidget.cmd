@echo off
rem Desktop widget launcher (no console window). Settings: config.json next to this file.
rem Prefers PowerShell 7 (pwsh), falls back to Windows PowerShell 5.1.
where pwsh >nul 2>nul && (start "" pwsh -STA -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0DesktopWidget.ps1") || (start "" powershell -STA -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0DesktopWidget.ps1")
