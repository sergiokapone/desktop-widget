# Автозапуск віджета з Windows: ярлик у папці Startup поточного користувача (вона на C:, тому
# _Restore\RestoreExtra.ps1 desktopwidget викликає цей скрипт і після перевстановлення Windows).
#   install-autostart.ps1           створити/оновити ярлик (можна запускати повторно)
#   install-autostart.ps1 -Remove   прибрати автозапуск
param([switch]$Remove)
$lnk = Join-Path ([Environment]::GetFolderPath('Startup')) 'Desktop Widget.lnk'
if ($Remove) { Remove-Item $lnk -ErrorAction SilentlyContinue; Write-Host "[OK]   autostart removed: $lnk"; return }
$cmd = Join-Path $PSScriptRoot 'DesktopWidget.vbs'   # wscript: без консолі, на Windows 11 не лишає вкладку Windows Terminal
if (-not (Test-Path $cmd)) { Write-Host "[WARN] $cmd not found"; return }
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk)
$s.TargetPath = (Join-Path $env:SystemRoot 'System32\wscript.exe'); $s.Arguments = '"' + $cmd + '"'; $s.WorkingDirectory = $PSScriptRoot; $s.WindowStyle = 7
$s.IconLocation = (Join-Path $PSScriptRoot 'icon.ico') + ',0'
$s.Description = 'Desktop widget (clock, weather, calendar, drives)'
$s.Save()
Write-Host "[SET]  autostart: $lnk -> $cmd"

