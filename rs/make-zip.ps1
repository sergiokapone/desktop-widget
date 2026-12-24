# Збирає zip Rust-версії для розповсюдження: ..\dist\DesktopWidget-rs-<дата>.zip (усередині папка DesktopWidget-rs).
# desktop-widget.exe (значок і картинки меню всередині) + config.example.json + SETUP.md + sounds\*.wav. config.json створюється при першому запуску.
# Без config.json, events.txt, кешів, логів і токенів.
#   pwsh -File rs\make-zip.ps1          (додайте -NoBuild, щоб не перезбирати)
param([switch]$NoBuild, [switch]$NoUpx)
$ErrorActionPreference = 'Stop'
$rs = $PSScriptRoot; $root = Split-Path $rs
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = 'D:\Programs\Programming\Rust\cargo\bin\cargo.exe' }
if (-not $NoBuild) {
    if (-not (Test-Path $cargo)) { throw 'cargo не знайдено' }
    Push-Location $rs; try { & $cargo build --release; if ($LASTEXITCODE) { throw 'збірка не вдалась' } } finally { Pop-Location }
}
$exe = Join-Path $rs 'target\release\desktop-widget.exe'
# якщо запущений віджет блокує target\release\desktop-widget.exe, свіжа збірка лежить у deps\desktop_widget.exe
$depsExe = Join-Path $rs 'target\release\deps\desktop_widget.exe'
if ((Test-Path $depsExe) -and (-not (Test-Path $exe) -or (Get-Item $depsExe).LastWriteTime -gt (Get-Item $exe).LastWriteTime)) { $exe = $depsExe }
if (-not (Test-Path $exe)) { throw "Немає $exe" }
$files = 'config.example.json', 'SETUP.md', 'HELP.md', 'LICENSE'   # значок вбудований в exe, картинки меню теж

$dist = Join-Path $root 'dist'; New-Item -ItemType Directory -Force $dist | Out-Null
$stage = Join-Path ([IO.Path]::GetTempPath()) ('dwrs-zip-' + [guid]::NewGuid().ToString('N'))
$pkg = Join-Path $stage 'DesktopWidget-rs'; New-Item -ItemType Directory -Force $pkg | Out-Null
try {
    $pkgExe = Join-Path $pkg 'desktop-widget.exe'
    Copy-Item $exe $pkgExe
    # стиснення UPX (лише копії в пакеті; exe у target не чіпаємо). -NoUpx вимикає: упаковані exe частіше хибно лякають антивіруси
    if (-not $NoUpx) {
        $upx = (Get-Command upx -ErrorAction SilentlyContinue).Source
        if (-not $upx) { $upx = 'D:\Programs\Utility\UPX\upx.exe' }
        if (Test-Path $upx) {
            $before = (Get-Item $pkgExe).Length
            & $upx --best --lzma -q $pkgExe | Out-Null
            if ($LASTEXITCODE) { Write-Warning 'UPX не стиснув, лишаю exe як є' }
            else { Write-Host ('UPX: {0:N0} КБ -> {1:N0} КБ' -f ($before / 1KB), ((Get-Item $pkgExe).Length / 1KB)) }
        } else { Write-Warning 'upx.exe не знайдено, пакую без стиснення' }
    }
    foreach ($f in $files) {
        $p = Join-Path $root $f
        if (-not (Test-Path $p)) { throw "Немає файлу: $f" }
        Copy-Item $p $pkg
    }
    # записи голосу для таймера й світла; оновлювач копіює їх поруч із config.json, якщо там таких ще немає
    $snd = New-Item -ItemType Directory (Join-Path $pkg 'sounds')
    foreach ($f in 'light.wav', 'timer.wav') { Copy-Item (Join-Path $root "sounds\$f") $snd -ErrorAction Stop }

    # запобіжник: у пакеті не має бути ключів і особистих даних
    $bad = Get-ChildItem $pkg -Recurse -File -Include *.ps1, *.json, *.md, *.txt | Select-String -Pattern '"(alert|github)Token"\s*:\s*"[^"]+"|calendar\.google\.com/calendar/ical/[^/".\s][^"\s]*/basic\.ics' -List
    if ($bad) { throw "У пакеті знайдено особисті дані: $($bad.Path -join ', ')" }

    $zip = Join-Path $dist ('DesktopWidget-rs-' + (Get-Date -Format 'yyyyMMdd') + '.zip')
    Remove-Item $zip -ErrorAction SilentlyContinue
    Compress-Archive -Path $pkg -DestinationPath $zip -CompressionLevel Optimal
    $n = (Get-ChildItem $pkg -Recurse -File).Count
    Write-Host ("[OK] {0}  ({1} файлів, {2:N0} КБ)" -f $zip, $n, ((Get-Item $zip).Length / 1KB))
}
finally { Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue }
