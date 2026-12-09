@echo off
rem Запуск віджетів на робочому столі (без вікна консолі). Налаштування: config.json поруч.
start "" pwsh -STA -NoProfile -WindowStyle Hidden -File "%~dp0DesktopWidget.ps1"
