# Заміри віджета по версіях: дописує рядок у rs\PERFORMANCE.md для кожної збірки.
#   pwsh -File rs\perf.ps1                                  поточна target\release
#   pwsh -File rs\perf.ps1 -Zip dist\a.zip,dist\b.zip       старі пакети з dist
#   -Version 0.4.12    назва версії, якщо exe її не вміє назвати (до 0.4.13 немає --version)
#   -Seconds 90        скільки міряти процесор
# Віджет запускається на копії config.json (без оновлень, звуків і гарячої клавіші); запущений користувачем не чіпається.
# Порівнювати варто рядки, зняті за один раз на тому самому конфігу: мережа й завантаження ПК теж впливають.
param([string[]]$Zip, [string]$Version, [int]$Seconds = 90, [string]$Config)
$ErrorActionPreference = 'Stop'
$rs = $PSScriptRoot; $root = Split-Path $rs
if (-not $Config) { $Config = Join-Path $root 'config.json' }
$out = Join-Path $rs 'PERFORMANCE.md'
if (-not (Test-Path $out)) {
    Set-Content $out @(
        '# Заміри по версіях', ''
        'Знімаються скриптом `perf.ps1`. ЦП - відсоток одного ядра за час заміру; перший кадр - медіана трьох запусків.', ''
        '| Дата | Версія | ЦП, % ядра | Пам''ять WS, МБ | Приватна, МБ | Перший кадр, мс | Дескриптори | Потоки | exe, КБ | Картки |'
        '|---|---|---|---|---|---|---|---|---|---|')
}
$builds = if ($Zip) { $Zip | ForEach-Object { (Resolve-Path $_).Path } } else { , $null }
foreach ($z in $builds) {
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('dwperf-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $tmp | Out-Null
    try {
        if ($z) {
            Expand-Archive $z $tmp
            $exe = (Get-ChildItem $tmp -Recurse -Filter desktop-widget.exe | Select-Object -First 1).FullName
        } else {
            $exe = Join-Path $tmp 'desktop-widget.exe'
            Copy-Item (Join-Path $rs 'target\release\desktop-widget.exe') $exe
        }
        $work = New-Item -ItemType Directory (Join-Path $tmp 'work')
        Copy-Item (Join-Path $root 'icons') $work -Recurse
        Copy-Item (Join-Path $root 'icon.ico') $work
        if (Test-Path (Join-Path $root 'events.txt')) { Copy-Item (Join-Path $root 'events.txt') $work }
        $c = Get-Content $Config -Raw | ConvertFrom-Json -AsHashtable
        $c.autoUpdate = $false; $c.checkUpdates = $false; $c.lightSound = 'off'; $c.hotkey = ''; $c.mirror = $false; $c.pinToDesktop = $false
        $cfg = Join-Path $work 'config.json'
        $ver = $Version
        if (-not $ver) {
            if ($z -and (Split-Path $z -Leaf) -lt 'DesktopWidget-rs-20261225') { $ver = '?' }   # старіші exe замість --version відкрили б віджет
            else { $ver = (& $exe --version | Out-String).Trim() }
        }
        $log = Join-Path (Split-Path $exe) 'cache\widget.log'
        $start = {
            $c | ConvertTo-Json -Depth 20 | Set-Content $cfg
            Start-Process $exe -ArgumentList "--config=$cfg", '--dx=600' -PassThru
        }
        foreach ($i in 1..2) { $p = & $start; Start-Sleep 4; Stop-Process -Id $p.Id -Confirm:$false; $p.WaitForExit() }
        $p = & $start
        try {
            Start-Sleep 15   # запуск і перші запити в мережу не рахуємо
            $p.Refresh(); $c0 = $p.TotalProcessorTime.TotalSeconds; $sw = [Diagnostics.Stopwatch]::StartNew()
            Start-Sleep $Seconds
            $p.Refresh()
            $cpu = 100 * ($p.TotalProcessorTime.TotalSeconds - $c0) / $sw.Elapsed.TotalSeconds
            $ws = $p.WorkingSet64 / 1MB; $priv = $p.PrivateMemorySize64 / 1MB; $h = $p.HandleCount; $t = $p.Threads.Count
        } finally { Stop-Process -Id $p.Id -Confirm:$false }
        $ff = @(Select-String -Path $log -Pattern 'first frame in (\d+)' | ForEach-Object { [int]$_.Matches[0].Groups[1].Value }) | Sort-Object
        $med = if ($ff.Count) { $ff[[int][math]::Floor($ff.Count / 2)] } else { '—' }
        $cards = @($c.show.Keys | Where-Object { $c.show[$_] }).Count
        $row = '| {0:yyyy-MM-dd} | {1} | {2:N1} | {3:N0} | {4:N0} | {5} | {6} | {7} | {8:N0} | {9} |' -f (Get-Date), $ver, $cpu, $ws, $priv, $med, $h, $t, ((Get-Item $exe).Length / 1KB), $cards
        Add-Content $out $row
        Write-Host $row
    } finally { Start-Sleep 1; Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue }
}
