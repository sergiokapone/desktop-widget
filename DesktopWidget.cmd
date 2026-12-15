@echo off
rem Desktop widget launcher. Settings: config.json next to this file.
rem Starts DesktopWidget.vbs (wscript, no console at all - on Windows 11 a plain start would leave a Windows Terminal tab open).
start "" wscript.exe "%~dp0DesktopWidget.vbs"
