# Збирає zip Rust-версії для розповсюдження: ..\dist\DesktopWidget-rs-<дата>.zip (усередині папка DesktopWidget-rs).
# Один exe + ресурси поруч: config.json створюється з config.example.json при першому запуску.
# Без config.json, events.txt, кешів, логів і токенів.
#   pwsh -File rs\make-zip.ps1          (додайте -NoBuild, щоб не перезбирати)
param([switch]$NoBuild)
$ErrorActionPreference = 'Stop'
$rs = $PSScriptRoot; $root = Split-Path $rs
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = 'D:\Programs\Programming\Rust\cargo\bin\cargo.exe' }
if (-not $NoBuild) {
    if (-not (Test-Path $cargo)) { throw 'cargo не знайдено' }
    Push-Location $rs; try { & $cargo build --release; if ($LASTEXITCODE) { throw 'збірка не вдалась' } } finally { Pop-Location }
}
$exe = Join-Path $rs 'target\release\desktop-widget.exe'
if (-not (Test-Path $exe)) { throw "Немає $exe" }
$files = 'icon.ico', 'config.example.json', 'events.example.txt', 'media-helper.ps1', 'README.md', 'SETUP.md'

$dist = Join-Path $root 'dist'; New-Item -ItemType Directory -Force $dist | Out-Null
$stage = Join-Path ([IO.Path]::GetTempPath()) ('dwrs-zip-' + [guid]::NewGuid().ToString('N'))
$pkg = Join-Path $stage 'DesktopWidget-rs'; New-Item -ItemType Directory -Force $pkg | Out-Null
try {
    Copy-Item $exe (Join-Path $pkg 'desktop-widget.exe')
    foreach ($f in $files) {
        $p = Join-Path $root $f
        if (-not (Test-Path $p)) { throw "Немає файлу: $f" }
        Copy-Item $p $pkg
    }
    Copy-Item (Join-Path $root 'icons') (Join-Path $pkg 'icons') -Recurse

    # запобіжник: у пакеті не має бути ключів і особистих даних
    $bad = Get-ChildItem $pkg -Recurse -File -Include *.ps1, *.json, *.md, *.txt | Select-String -Pattern '"alertToken"\s*:\s*"[^"]+"|calendar\.google\.com/calendar/ical/[^/".\s][^"\s]*/basic\.ics' -List
    if ($bad) { throw "У пакеті знайдено особисті дані: $($bad.Path -join ', ')" }

    $zip = Join-Path $dist ('DesktopWidget-rs-' + (Get-Date -Format 'yyyyMMdd') + '.zip')
    Remove-Item $zip -ErrorAction SilentlyContinue
    Compress-Archive -Path $pkg -DestinationPath $zip -CompressionLevel Optimal
    $n = (Get-ChildItem $pkg -Recurse -File).Count
    Write-Host ("[OK] {0}  ({1} файлів, {2:N0} КБ)" -f $zip, $n, ((Get-Item $zip).Length / 1KB))
}
finally { Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue }
