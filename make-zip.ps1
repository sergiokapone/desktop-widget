# Збирає zip для розповсюдження: dist\DesktopWidget-<дата>.zip (усередині папка DesktopWidget).
# Беруться лише програмні файли: без config.json, events.txt, кешів, логів, токенів і самого цього скрипта.
#   pwsh -File make-zip.ps1            (або подвійний клік по make-zip.cmd, якщо він є)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$files = 'DesktopWidget.ps1', 'DesktopWidget.cmd', 'DesktopWidget.vbs', 'install-autostart.cmd', 'install-autostart.ps1',
         'media-helper.ps1', 'icon.ico', 'config.example.json', 'events.example.txt', 'README.md', 'SETUP.md'
$dirs = 'icons'

$dist = Join-Path $root 'dist'; New-Item -ItemType Directory -Force $dist | Out-Null
$stage = Join-Path ([IO.Path]::GetTempPath()) ('dw-zip-' + [guid]::NewGuid().ToString('N'))
$pkg = Join-Path $stage 'DesktopWidget'; New-Item -ItemType Directory -Force $pkg | Out-Null
try {
    foreach ($f in $files) {
        $p = Join-Path $root $f
        if (-not (Test-Path $p)) { throw "Немає файлу: $f" }
        Copy-Item $p $pkg
    }
    foreach ($d in $dirs) { Copy-Item (Join-Path $root $d) (Join-Path $pkg $d) -Recurse }

    # запобіжник: у пакеті не має бути ключів і особистих даних
    $bad = Get-ChildItem $pkg -Recurse -File -Include *.ps1, *.json, *.md, *.txt | Select-String -Pattern '"alertToken"\s*:\s*"[^"]+"|calendar\.google\.com/calendar/ical/[^/".\s][^"\s]*/basic\.ics' -List
    if ($bad) { throw "У пакеті знайдено особисті дані: $($bad.Path -join ', ')" }

    $zip = Join-Path $dist ('DesktopWidget-' + (Get-Date -Format 'yyyyMMdd') + '.zip')
    Remove-Item $zip -ErrorAction SilentlyContinue
    Compress-Archive -Path $pkg -DestinationPath $zip -CompressionLevel Optimal
    $n = (Get-ChildItem $pkg -Recurse -File).Count
    Write-Host ("[OK] {0}  ({1} файлів, {2:N0} КБ)" -f $zip, $n, ((Get-Item $zip).Length / 1KB))
}
finally { Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue }
