' Hidden launcher: wscript starts the widget with a hidden window, so Windows 11 never opens a Windows Terminal tab
' (a .cmd or a shortcut to pwsh would be handed over to Windows Terminal, and that tab stays open).
Dim sh, dir, ps, c
Set sh = CreateObject("WScript.Shell")
dir = Left(WScript.ScriptFullName, InStrRev(WScript.ScriptFullName, "\"))
ps = "-STA -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File """ & dir & "DesktopWidget.ps1"""
c = "cmd /c where pwsh >nul 2>nul && (start """" /b pwsh " & ps & ") || (start """" /b powershell " & ps & ")"
sh.Run c, 0, False
