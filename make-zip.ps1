# Zip для розповсюдження = Rust-версія (exe + config.example.json + ресурси). Усі параметри йдуть у rs\make-zip.ps1 (-NoBuild, -NoUpx).
# Стару PowerShell-версію збирає make-zip-ps.ps1.
& (Join-Path $PSScriptRoot rs\make-zip.ps1) @args
