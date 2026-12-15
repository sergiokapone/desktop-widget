# ExtraWidgets.ps1 - додаткові віджети (друга колонка зліва). Підключається з DesktopWidget.ps1 (dot-source),
# тож бачить ті самі змінні ($win, $cfg, $root, $isH) і функції (Br, TB, Log, Format-Span, Test-Show).
# Віджети: alert (повітряна тривога), air (повітря й УФ), rates (курс НБУ), net (мережа), moon (Місяць і день),
#          phone (заряд телефона через ADB), procs (найважчі процеси), hist (наука цього дня), space (Сонце),
#          media (зараз грає, через media-helper.ps1), tv (телевізор Samsung через tv.ps1).
$script:extraCards = [ordered]@{}     # ключ -> @(назва, картка, заголовок)
$script:extraNext = @{}               # ключ -> коли наступне завантаження
$script:extraJobs = @{}
$script:extraStart = @{}
$script:extraHandlers = @{}
$ukc = [System.Globalization.CultureInfo]::GetCultureInfo('uk-UA')
$invc = [System.Globalization.CultureInfo]::InvariantCulture
function Fmt($v, [string]$f) { ([double]$v).ToString($f, $ukc) }

function Add-ExtraCard([string]$key, [string]$title, $body) {
    $b = [Border]::new(); $b.Style = $win.FindResource('Card')
    $sp = [StackPanel]::new()
    $hd = TB $title 9.5 'SemiBold' '#8FA3B5'; $hd.Margin = '0,0,0,3'; $hd.TextTrimming = 'CharacterEllipsis'
    [void]$sp.Children.Add($hd); [void]$sp.Children.Add($body)
    $b.Child = $sp; $b.Width = [double]$cfg.width; $b.Margin = [Thickness]::new(0, 0, 8, 6)
    $script:extraCards[$key] = @($title, $b, $hd)
}
function Start-ExtraJob([string]$key, [scriptblock]$sb, [object[]]$jobArgs) {
    if ($script:extraJobs[$key]) { return }
    $script:extraJobs[$key] = Start-ThreadJob -ScriptBlock $sb -ArgumentList $jobArgs
}
$script:httpGet = { param($u) $r = Invoke-WebRequest $u -TimeoutSec 20 -UseBasicParsing; if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content } }
function Receive-ExtraJobs {
    foreach ($k in @($script:extraJobs.Keys)) {
        $jb = $script:extraJobs[$k]; if (-not $jb -or $jb.State -eq 'Running') { continue }
        $script:extraJobs.Remove($k)
        try {
            if ($jb.State -eq 'Completed') { $txt = (Receive-Job $jb) -join "`n"; $hnd = $script:extraHandlers[$k]; & $hnd $txt }
            else { Log "$k fetch: $($jb.State)"; $script:extraNext[$k] = (Get-Date).AddSeconds(60) }
        }
        catch { Log "${k}: $($_.Exception.Message)"; $script:extraNext[$k] = (Get-Date).AddSeconds(60) }
        finally { Remove-Job $jb -Force -ErrorAction SilentlyContinue }
    }
}

# ---------------- повітряна тривога (ubilling.net.ua/aerialalerts, без ключа) ----------------
$alState = TB 'Тривога…' 14 'SemiBold' '#8A97A6'; $alSince = TB '' 9.5 'Normal'; $alSince.Opacity = 0.8
$alBody = [StackPanel]::new(); [void]$alBody.Children.Add($alState); [void]$alBody.Children.Add($alSince)
Add-ExtraCard 'alert' ('Тривога · ' + [string]$cfg.alertRegion) $alBody
$script:alertPrev = $null
$script:extraStart['alert'] = {
    $script:extraNext['alert'] = (Get-Date).AddSeconds([Math]::Max(15, [int]$cfg.alertSeconds))
    Start-ExtraJob 'alert' $script:httpGet @('https://ubilling.net.ua/aerialalerts/')
}
$script:extraHandlers['alert'] = {
    param($t)
    $st = ($t | ConvertFrom-Json).states.PSObject.Properties[[string]$cfg.alertRegion]
    $card = $script:extraCards['alert'][1]
    if (-not $st) { $alState.Text = 'Немає області'; $alSince.Text = "У даних немає: $($cfg.alertRegion)"; return }
    $on = [bool]$st.Value.alertnow
    $ch = [datetime]::ParseExact([string]$st.Value.changed, 'yyyy-MM-dd HH:mm:ss', $invc)
    $sp = Format-Span (((Get-Date) - $ch).TotalMinutes); if (-not $sp) { $sp = '' }
    if ($on) {
        $alState.Text = 'ПОВІТРЯНА ТРИВОГА'; $alState.Foreground = Br '#FF6A5C'; $card.Background = Br '#C0551515'; Set-CardWarn $card 2
        $alSince.Text = "з $($ch.ToString('HH:mm'))" + $(if ($sp) { " · $sp" } else { '' })
    }
    else {
        $alState.Text = 'Тривоги немає'; $alState.Foreground = Br '#47C97A'; $card.ClearValue([Border]::BackgroundProperty); Set-CardWarn $card 0
        $alSince.Text = "оновлено $((Get-Date).ToString('HH:mm'))"   # поле changed для стану без тривоги в цьому API - лише час кешу
    }
    if ($null -ne $script:alertPrev -and $script:alertPrev -ne $on -and $script:ni) {
        try { $script:ni.ShowBalloonTip(5000, $(if ($on) { 'Повітряна тривога' } else { 'Відбій тривоги' }), [string]$cfg.alertRegion, $(if ($on) { 'Warning' } else { 'Info' })) } catch { }
    }
    $script:alertPrev = $on
}

# ---------------- повітря й УФ (Open-Meteo air-quality, без ключа) ----------------
$arNum = TB '--' 24 'Light'; $arNum.Margin = '0,-4,8,-2'; $arNum.VerticalAlignment = 'Center'
$arCat = TB 'Якість повітря' 10 'Normal'; $arCat.Opacity = 0.85
$arWord = TB '' 12 'SemiBold'
$arTop = [Grid]::new(); $ac0 = [ColumnDefinition]::new(); $ac0.Width = [GridLength]::Auto; $ac1 = [ColumnDefinition]::new()
$arTop.ColumnDefinitions.Add($ac0); $arTop.ColumnDefinitions.Add($ac1)
$arSt = [StackPanel]::new(); $arSt.VerticalAlignment = 'Center'; [void]$arSt.Children.Add($arCat); [void]$arSt.Children.Add($arWord)
[Grid]::SetColumn($arSt, 1); [void]$arTop.Children.Add($arNum); [void]$arTop.Children.Add($arSt)
$arPm = TB '' 9.5 'Normal'; $arPm.Opacity = 0.85; $arPm.Margin = '0,2,0,0'
$arUv = TB '' 9.5 'Normal'; $arUv.Margin = '0,1,0,0'
$arBody = [StackPanel]::new(); foreach ($e in $arTop, $arPm, $arUv) { [void]$arBody.Children.Add($e) }
Add-ExtraCard 'air' 'Повітря й УФ' $arBody
$script:extraStart['air'] = {
    $script:extraNext['air'] = (Get-Date).AddMinutes([Math]::Max(10, [int]$cfg.airMinutes))
    Start-ExtraJob 'air' $script:httpGet @("https://air-quality-api.open-meteo.com/v1/air-quality?latitude=$($cfg.lat)&longitude=$($cfg.lon)&current=european_aqi,pm2_5,pm10,uv_index&timezone=auto")
}
$script:extraHandlers['air'] = {
    param($t)
    $c = ($t | ConvertFrom-Json).current
    $aqi = [double]$c.european_aqi
    $lv = @(@(20, 'добре', '#47C97A'), @(40, 'прийнятне', '#9BD35A'), @(60, 'помірне', '#FFD34D'), @(80, 'погане', '#FFA23D'), @(100, 'дуже погане', '#FF5A4D'), @(9999, 'небезпечне', '#C05AFF'))
    foreach ($l in $lv) { if ($aqi -le $l[0]) { $arNum.Text = "$([int][Math]::Round($aqi))"; $arNum.Foreground = Br $l[2]; $arWord.Text = $l[1]; $arWord.Foreground = Br $l[2]; break } }
    $arPm.Text = "PM2.5 $(Fmt $c.pm2_5 '0.#') · PM10 $(Fmt $c.pm10 '0.#') мкг/м³"
    $uv = [double]$c.uv_index
    $ul = @(@(3, 'низький', '#47C97A'), @(6, 'помірний', '#FFD34D'), @(8, 'високий', '#FFA23D'), @(11, 'дуже високий', '#FF5A4D'), @(99, 'екстремальний', '#C05AFF'))
    foreach ($l in $ul) { if ($uv -lt $l[0]) { $arUv.Text = "УФ $(Fmt $uv '0.#') · $($l[1])"; $arUv.Foreground = Br $l[2]; break } }
}

# ---------------- курс НБУ (bank.gov.ua, без ключа) ----------------
$rtList = [StackPanel]::new()
Add-ExtraCard 'rates' 'Курс НБУ' $rtList
$script:extraStart['rates'] = {
    $script:extraNext['rates'] = (Get-Date).AddMinutes([Math]::Max(10, [int]$cfg.ratesMinutes))
    Start-ExtraJob 'rates' {
        param($u0, $u1)
        $a = Invoke-RestMethod $u0 -TimeoutSec 20
        $d = [datetime]::ParseExact($a[0].exchangedate, 'dd.MM.yyyy', [System.Globalization.CultureInfo]::InvariantCulture).AddDays(-1).ToString('yyyyMMdd')
        $b = $null; try { $b = Invoke-RestMethod ($u1 + $d) -TimeoutSec 20 } catch { }
        @{ cur = $a; prev = $b } | ConvertTo-Json -Depth 5 -Compress
    } @('https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json', 'https://bank.gov.ua/NBUStatService/v1/statdirectory/exchange?json&date=')
}
$script:extraHandlers['rates'] = {
    param($t)
    $o = $t | ConvertFrom-Json
    # Windows PowerShell 5.1 серіалізує масив у {value:[...],Count:N}: розгортаємо
    $curAll = $(if ($o.cur.PSObject.Properties['value']) { $o.cur.value } else { $o.cur })
    $prevAll = $(if ($o.prev -and $o.prev.PSObject.Properties['value']) { $o.prev.value } else { $o.prev })
    $rtList.Children.Clear()
    $date = ''; $anyMetal = $false
    foreach ($cc in @($cfg.rates)) {
        $cur = @($curAll) | Where-Object { $_.cc -eq $cc } | Select-Object -First 1
        if (-not $cur) { continue }
        $date = ([string]$cur.exchangedate).Substring(0, 5)
        $pv = @($prevAll) | Where-Object { $_.cc -eq $cc } | Select-Object -First 1
        $g = [Grid]::new(); $g.Margin = '0,1,0,1'
        foreach ($w in [GridLength]::Auto, [GridLength]::new(1, 'Star'), [GridLength]::Auto) { $cd = [ColumnDefinition]::new(); $cd.Width = $w; $g.ColumnDefinitions.Add($cd) }
        # дорогоцінні метали НБУ дає за тройську унцію (31,1035 г): показуємо за грам
        $mt = @{ XAU = @('Au', 'Золото'); XAG = @('Ag', 'Срібло'); XPT = @('Pt', 'Платина'); XPD = @('Pd', 'Паладій') }[[string]$cc]
        $k = $(if ($mt) { 1 / 31.1035 } else { 1 })
        $rf = $(if ($mt -and [double]$cur.rate * $k -lt 100) { '0.0' } elseif ($mt) { '#,##0' } else { '0.00' })
        $anyMetal = $anyMetal -or [bool]$mt
        $n = TB $(if ($mt) { $mt[0] } else { $cc }) 11 'SemiBold' '#9FB6CC'; $n.Width = 34; if ($mt) { $n.ToolTip = "$($mt[1]), грн за грам" }
        $r = TB (Fmt ([double]$cur.rate * $k) $rf) 13 'SemiBold'; $r.HorizontalAlignment = 'Right'; $r.Margin = '0,0,5,0'; [Grid]::SetColumn($r, 1)
        [void]$g.Children.Add($n); [void]$g.Children.Add($r)
        if ($pv) {
            $dl = ([double]$cur.rate - [double]$pv.rate) * $k
            if ([Math]::Abs($dl) -ge $(if ($mt) { 0.05 } else { 0.005 })) {
                $ar = TB ($(if ($dl -gt 0) { '▲' } else { '▼' }) + (Fmt ([Math]::Abs($dl)) $(if ($mt) { '#,##0.#' } else { '0.00' }))) 9 'Normal' $(if ($dl -gt 0) { '#FF8A7A' } else { '#7FD39A' }); $ar.VerticalAlignment = 'Center'; $ar.Width = 44
                [Grid]::SetColumn($ar, 2); [void]$g.Children.Add($ar)
            }
        }
        [void]$rtList.Children.Add($g)
    }
    $script:extraCards['rates'][2].Text = 'Курс НБУ' + $(if ($date) { " · $date" } else { '' }) + $(if ($anyMetal) { ' · мет. ₴/г' } else { '' })
}

# ---------------- мережа: швидкість, пінг ----------------
$script:netIn = @(); $script:netOut = @(); $script:netHistD = [System.Collections.Generic.List[double]]::new(); $script:netHistU = [System.Collections.Generic.List[double]]::new()
try {
    foreach ($inst in [System.Diagnostics.PerformanceCounterCategory]::new('Network Interface').GetInstanceNames()) {
        if ($inst -match 'Loopback|isatap|Teredo|6to4|WFP|QoS|Filter|Virtual|vEthernet|Pseudo|TAP|Bluetooth') { continue }
        $script:netIn += [System.Diagnostics.PerformanceCounter]::new('Network Interface', 'Bytes Received/sec', $inst)
        $script:netOut += [System.Diagnostics.PerformanceCounter]::new('Network Interface', 'Bytes Sent/sec', $inst)
    }
}
catch { Log "net counters: $($_.Exception.Message)" }
$ntDown = TB '' 12 'SemiBold' '#47A8FF'; $ntUp = TB '' 12 'SemiBold' '#47C97A'; $ntPing = TB '' 9.5 'Normal'
$ntRow = [Grid]::new(); foreach ($i in 0, 1) { $cd = [ColumnDefinition]::new(); $ntRow.ColumnDefinitions.Add($cd) }
[Grid]::SetColumn($ntUp, 1); [void]$ntRow.Children.Add($ntDown); [void]$ntRow.Children.Add($ntUp)
$ntCv = [Canvas]::new(); $ntCv.Width = [double]$cfg.width - 18; $ntCv.Height = 22; $ntCv.Margin = '0,3,0,2'
$ntLnD = [Polyline]::new(); $ntLnD.Stroke = Br '#47A8FF'; $ntLnD.StrokeThickness = 1.2
$ntLnU = [Polyline]::new(); $ntLnU.Stroke = Br '#47C97A'; $ntLnU.StrokeThickness = 1.2
[void]$ntCv.Children.Add($ntLnD); [void]$ntCv.Children.Add($ntLnU)
$ntBody = [StackPanel]::new(); foreach ($e in $ntRow, $ntCv, $ntPing) { [void]$ntBody.Children.Add($e) }
Add-ExtraCard 'net' 'Мережа' $ntBody
$script:pinger = [System.Net.NetworkInformation.Ping]::new(); $script:pingTask = $null; $script:pingMs = $null
function Format-Rate([double]$b) {
    if ($b -lt 1024) { return ('{0} Б/с' -f [int]$b) }
    if ($b -lt 1048576) { return ((Fmt ($b / 1024) '0.#') + ' КБ/с') }
    (Fmt ($b / 1048576) '0.0') + ' МБ/с'
}
function Update-Net {
    $d = 0.0; $u = 0.0
    foreach ($c in $script:netIn) { try { $d += $c.NextValue() } catch { } }
    foreach ($c in $script:netOut) { try { $u += $c.NextValue() } catch { } }
    $script:netHistD.Add($d); $script:netHistU.Add($u)
    while ($script:netHistD.Count -gt 40) { $script:netHistD.RemoveAt(0); $script:netHistU.RemoveAt(0) }
    $ntDown.Text = '↓ ' + (Format-Rate $d); $ntUp.Text = '↑ ' + (Format-Rate $u)
    $mx = 51200.0; foreach ($v in $script:netHistD) { if ($v -gt $mx) { $mx = $v } }; foreach ($v in $script:netHistU) { if ($v -gt $mx) { $mx = $v } }
    $w = $ntCv.Width; $h = $ntCv.Height; $pd = [PointCollection]::new(); $pu = [PointCollection]::new()
    for ($i = 0; $i -lt $script:netHistD.Count; $i++) {
        $x = $w - ($script:netHistD.Count - 1 - $i) * ($w / 39)
        $pd.Add([Point]::new($x, $h - 1 - ($h - 2) * $script:netHistD[$i] / $mx)); $pu.Add([Point]::new($x, $h - 1 - ($h - 2) * $script:netHistU[$i] / $mx))
    }
    $ntLnD.Points = $pd; $ntLnU.Points = $pu
    if ($script:pingTask -and $script:pingTask.IsCompleted) {
        try { $rp = $script:pingTask.Result; $script:pingMs = $(if ($rp.Status -eq 'Success') { [int]$rp.RoundtripTime } else { -1 }) } catch { $script:pingMs = -1 }
        $script:pingTask = $null
    }
    if (-not $script:pingTask -and ($script:tick % 3 -eq 0)) { try { $script:pingTask = $script:pinger.SendPingAsync([string]$cfg.pingHost, 1500) } catch { $script:pingMs = -1 } }
    if ($null -eq $script:pingMs) { $ntPing.Text = 'Пінг…'; $ntPing.Foreground = Br '#8A97A6' }
    elseif ($script:pingMs -lt 0) { $ntPing.Text = 'Немає мережі'; $ntPing.Foreground = Br '#FF5A4D' }
    else { $ntPing.Text = "Пінг $($script:pingMs) мс"; $ntPing.Foreground = Br $(if ($script:pingMs -lt 50) { '#47C97A' } elseif ($script:pingMs -lt 120) { '#FFB547' } else { '#FF5A4D' }) }
}

# ---------------- Місяць і тривалість дня (розрахунок локально) ----------------
$mnCv = [Canvas]::new(); $mnCv.Width = 40; $mnCv.Height = 40; $mnCv.Margin = '0,0,8,0'; $mnCv.VerticalAlignment = 'Center'
$mnDisk = [Ellipse]::new(); $mnDisk.Width = 36; $mnDisk.Height = 36; $mnDisk.Fill = Br '#2B3645'; $mnDisk.Stroke = Br '#4A5C70'; $mnDisk.StrokeThickness = 1
[Canvas]::SetLeft($mnDisk, 2); [Canvas]::SetTop($mnDisk, 2); [void]$mnCv.Children.Add($mnDisk)
$mnLit = [System.Windows.Shapes.Path]::new(); $mnLit.Fill = Br '#E8EEF5'; [void]$mnCv.Children.Add($mnLit)
$mnName = TB '' 10.5 'SemiBold'; $mnName.TextWrapping = 'Wrap'; $mnPct = TB '' 9.5 'Normal'; $mnPct.Opacity = 0.8
$mnSt = [StackPanel]::new(); $mnSt.VerticalAlignment = 'Center'; [void]$mnSt.Children.Add($mnName); [void]$mnSt.Children.Add($mnPct)
$mnTop = [StackPanel]::new(); $mnTop.Orientation = 'Horizontal'; [void]$mnTop.Children.Add($mnCv); [void]$mnTop.Children.Add($mnSt)
$mnDay = TB '' 9.5 'Normal'; $mnDay.Margin = '0,4,0,0'; $mnDay.Opacity = 0.9
$mnBody = [StackPanel]::new(); [void]$mnBody.Children.Add($mnTop); [void]$mnBody.Children.Add($mnDay)
Add-ExtraCard 'moon' 'Місяць і день' $mnBody
function Update-Moon {
    $syn = 29.530588853
    $age = ((([datetime]::UtcNow.ToOADate() + 2415018.5) - 2451550.1) % $syn); if ($age -lt 0) { $age += $syn }
    $p = $age / $syn; $ill = (1 - [Math]::Cos(2 * [Math]::PI * $p)) / 2
    $rx = [Math]::Max(0.01, 18 * [Math]::Abs([Math]::Cos(2 * [Math]::PI * $p)))
    $cw = [SweepDirection]::Clockwise; $ccw = [SweepDirection]::Counterclockwise
    if ($p -lt 0.5) { $d1 = $cw; $d2 = $(if ($p -lt 0.25) { $ccw } else { $cw }) } else { $d1 = $ccw; $d2 = $(if ($p -gt 0.75) { $cw } else { $ccw }) }
    $fig = [PathFigure]::new(); $fig.StartPoint = [Point]::new(20, 2); $fig.IsClosed = $true
    $fig.Segments.Add([ArcSegment]::new([Point]::new(20, 38), [Size]::new(18, 18), 0, $false, $d1, $true))
    $fig.Segments.Add([ArcSegment]::new([Point]::new(20, 2), [Size]::new($rx, 18), 0, $false, $d2, $true))
    $pg = [PathGeometry]::new(); $pg.Figures.Add($fig); $mnLit.Data = $pg
    $nm = if ($age -lt 1.85) { 'Новий місяць' } elseif ($age -lt 5.54) { 'Молодий серп' } elseif ($age -lt 9.22) { 'Перша чверть' } elseif ($age -lt 12.91) { 'Зростаючий' } elseif ($age -lt 16.61) { 'Повний місяць' } elseif ($age -lt 20.3) { 'Спадний' } elseif ($age -lt 23.99) { 'Остання чверть' } elseif ($age -lt 27.68) { 'Старий серп' } else { 'Новий місяць' }
    $mnName.Text = $nm; $mnPct.Text = "Освітлено $([int][Math]::Round($ill * 100))%"
    $dl = $script:wxDaily
    if ($dl -and $dl.sunrise) {
        try {
            $now = Get-Date; $sr = [datetime]::Parse($dl.sunrise[0], $invc); $ss = [datetime]::Parse($dl.sunset[0], $invc)
            $len = $ss - $sr; $txt = 'День {0} год {1:00} хв' -f [int][Math]::Floor($len.TotalHours), $len.Minutes
            if ($now -lt $sr) { $txt += "`nдо сходу " + (Format-Span (($sr - $now).TotalMinutes)) }
            elseif ($now -lt $ss) { $txt += "`nдо заходу " + (Format-Span (($ss - $now).TotalMinutes)) }
            elseif ($dl.sunrise.Count -gt 1) { $txt += "`nдо сходу " + (Format-Span (([datetime]::Parse($dl.sunrise[1], $invc) - $now).TotalMinutes)) }
            $mnDay.Text = $txt
        }
        catch { $mnDay.Text = '' }
    }
}
Update-Moon

# ---------------- телефони через ADB (кожен телефон - окрема картка; phones у config.json або phoneIp/phoneName) ----------------
$script:adb = ''
foreach ($cand in @([string]$cfg.adbPath, (Join-Path $root 'platform-tools\adb.exe'))) { if ($cand -and (Test-Path $cand)) { $script:adb = $cand; break } }
if (-not $script:adb) { $gc = Get-Command adb.exe -ErrorAction SilentlyContinue; if ($gc) { $script:adb = $gc.Source } }
$script:phones = [ordered]@{}
function Add-PhoneCard([string]$key, [string]$ip, [string]$name, [string]$serial = '') {
    $bar = [Border]::new(); $bar.Width = 36; $bar.Height = 14; $bar.BorderBrush = Br '#A9B7C6'; $bar.BorderThickness = 2; $bar.CornerRadius = 3; $bar.Margin = '0,0,8,0'; $bar.VerticalAlignment = 'Center'
    $fill = [Border]::new(); $fill.HorizontalAlignment = 'Left'; $fill.Width = 1; $fill.CornerRadius = 1.5; $fill.Margin = '1'
    $bolt = [Path]::new(); $bolt.Data = [Geometry]::Parse('M 7,0 L 0,9 L 4.5,9 L 3,16 L 11,6 L 6.5,6 L 9,0 Z'); $bolt.Fill = Br '#FFFFFF'; $bolt.Stroke = Br '#1B2733'; $bolt.StrokeThickness = 0.8
    $bolt.StrokeLineJoin = 'Round'; $bolt.Stretch = 'Fill'; $bolt.Width = 8; $bolt.Height = 11; $bolt.HorizontalAlignment = 'Center'; $bolt.VerticalAlignment = 'Center'; $bolt.Visibility = 'Collapsed'
    $grid = [Grid]::new(); [void]$grid.Children.Add($fill); [void]$grid.Children.Add($bolt); $bar.Child = $grid
    $pct = TB '--' 18 'Light'; $txt = TB 'Телефон' 9.5 'Normal'; $txt.Opacity = 0.85
    $st = [StackPanel]::new(); $st.VerticalAlignment = 'Center'; [void]$st.Children.Add($pct); [void]$st.Children.Add($txt)
    $top = [StackPanel]::new(); $top.Orientation = 'Horizontal'; [void]$top.Children.Add($bar); [void]$top.Children.Add($st)
    $l2 = TB '' 9.5 'Normal'; $l3 = TB '' 9.5 'Normal'; $l4 = TB '' 9.5 'Normal'
    foreach ($tb in $l2, $l3, $l4) { $tb.Opacity = 0.85; $tb.TextTrimming = 'CharacterEllipsis'; $tb.Margin = '0,3,0,0' }
    $wrap = [StackPanel]::new(); foreach ($c in $top, $l2, $l3, $l4) { [void]$wrap.Children.Add($c) }
    Add-ExtraCard $key $(if ($name) { "Телефон · $name" } else { 'Телефон' }) $wrap
    # картка з'являється лише коли телефон підключений (поки не відповів - прихована)
    $script:extraCards[$key][1].Visibility = 'Collapsed'
    $cacheName = $(if ($ip) { 'last-phone-port-' + ($ip -replace '[^0-9.]', '') + '.txt' } else { 'last-phone-port.txt' })
    $script:phones[$key] = @{ ip = $ip; serial = $serial; name = $name; pct = $pct; txt = $txt; fill = $fill; bolt = $bolt; l2 = $l2; l3 = $l3; l4 = $l4; cache = (Join-Path $root $cacheName) }
    $script:extraStart[$key] = [scriptblock]::Create("Start-PhoneFetch '$key'")
    $script:extraHandlers[$key] = [scriptblock]::Create("param(`$t) Update-PhoneCard '$key' `$t")
    $script:extraNext[$key] = Get-Date
}
function Set-PhoneVisible([string]$key, [bool]$on) { Set-ExtraVisible $key $on }
function Start-PhoneFetch([string]$key) {
    $script:extraNext[$key] = (Get-Date).AddMinutes([Math]::Max(1, [int]$cfg.phoneMinutes))
    $ph = $script:phones[$key]
    Start-ExtraJob $key {
        param($adb, $ip, $cache, $serial)
        # стан у кеш-файлі: порт / апаратний серійник / остання IP / MAC. Телефон впізнаємо за серійником, а не за IP:
        # роутер може видати іншу адресу, тоді шукаємо її за MAC у таблиці ARP
        $st = @(if (Test-Path $cache) { Get-Content $cache -ErrorAction SilentlyContinue })
        $port = [string]$st[0]; $hw = [string]$st[1]; $lastIp = [string]$st[2]; $mac = [string]$st[3]
        $ips = @(@($lastIp, $ip) | Where-Object { $_ } | Select-Object -Unique)
        function Get-Hw([string]$sr) { ((& $adb -s $sr shell getprop ro.serialno 2>$null) -join '').Trim() }
        function Get-Arp { foreach ($l in @(& arp.exe -a 2>$null)) { if ($l -match '^\s*(\d+\.\d+\.\d+\.\d+)\s+([0-9a-f]{2}(?:-[0-9a-f]{2}){5})\s') { , @($Matches[1], $Matches[2]) } } }
        # adb довго вважає «підключеним» телефон, у якого вимкнули налагодження: перевіряємо, чи порт справді відповідає, інакше розриваємо
        function Test-Port([string]$h, [int]$pt) { $c = [System.Net.Sockets.TcpClient]::new(); try { $t = $c.ConnectAsync($h, $pt); [void]$t.Wait(800); $c.Connected } catch { $false } finally { $c.Dispose() } }
        function Get-Dev {
            # записи бездротових з'єднань зі станом offline (телефон вимкнув налагодження) самі не зникають - прибираємо
            foreach ($ln in @(& $adb devices 2>$null | Select-Object -Skip 1 | Where-Object { $_ -match '^\d+\.\d+\.\d+\.\d+:\d+\s+offline' })) { & $adb disconnect (($ln -split '\s+')[0]) 2>$null | Out-Null }
            $all = @(& $adb devices 2>$null | Select-Object -Skip 1 | Where-Object { $_ -match '\sdevice$' } | ForEach-Object { ($_ -split '\s+')[0] })
            $live = @()
            foreach ($sr in $all) {
                if ($serial -and $sr -eq $serial) { $live += $sr; continue }
                if ($sr -match '^(.+):(\d+)$') {
                    $h = $Matches[1]; $pt = [int]$Matches[2]
                    # серійник відомий - вирішує лише він (на старій IP може вже бути інший телефон); інакше - за IP
                    if ($hw) { $ok = ((Get-Hw $sr) -eq $hw) } else { $ok = (($ips -contains $h) -or -not $ips.Count) }
                    if (-not $ok) { continue }
                    if (Test-Port $h $pt) { $live += $sr } else { & $adb disconnect $sr 2>$null | Out-Null }
                }
                else {
                    # USB: за серійником; якщо його ще не знаємо - за Wi-Fi адресою телефона
                    if ($hw) { if ((Get-Hw $sr) -eq $hw) { $live += $sr }; continue }
                    if (-not $ips.Count) { $live += $sr; continue }
                    $wl = (& $adb -s $sr shell 'ip -4 addr show wlan0' 2>$null) -join ' '
                    foreach ($x in $ips) { if ($wl -match "inet\s+$([regex]::Escape($x))/") { $live += $sr; break } }
                }
            }
            $live
        }
        $devs = @(Get-Dev)
        if (-not $devs.Count -and $ips.Count) {
            # IP змінилась? шукаємо MAC телефона в ARP; якщо нема - «простукуємо» підмережу, щоб таблиця заповнилась
            if ($mac) {
                $nip = @(Get-Arp | Where-Object { $_[1] -eq $mac } | ForEach-Object { $_[0] })
                if (-not $nip.Count) {
                    $pre = $ips[0] -replace '\.\d+$', '.'; $pts = @()
                    foreach ($i in 1..254) { $pts += ([System.Net.NetworkInformation.Ping]::new()).SendPingAsync("$pre$i", 400) }
                    try { [void][System.Threading.Tasks.Task]::WaitAll([System.Threading.Tasks.Task[]]$pts, 1500) } catch { }
                    $nip = @(Get-Arp | Where-Object { $_[1] -eq $mac } | ForEach-Object { $_[0] })
                }
                $ips = @(@($nip) + $ips | Select-Object -Unique)
            }
            # бездротове налагодження: порт змінюється при кожному вмиканні - пробуємо запам'ятований, потім скануємо порти
            :byip foreach ($x in $ips) {
                if ($port) { & $adb connect "${x}:$port" 2>$null | Out-Null; $devs = @(Get-Dev); if ($devs.Count) { break byip } }
                for ($sp = 1024; $sp -lt 65536; $sp += 2000) {
                    $en = [Math]::Min($sp + 1999, 65535); $cl = @(); $ts = @()
                    foreach ($pt in $sp..$en) { $c = [System.Net.Sockets.TcpClient]::new(); $cl += , @($pt, $c); $ts += $c.ConnectAsync($x, $pt) }
                    try { [void][System.Threading.Tasks.Task]::WaitAll([System.Threading.Tasks.Task[]]$ts, 500) } catch { }
                    $found = @(); foreach ($e in $cl) { if ($e[1].Connected) { $found += $e[0] }; $e[1].Dispose() }
                    foreach ($pt in $found) { & $adb connect "${x}:$pt" 2>$null | Out-Null; $devs = @(Get-Dev); if ($devs.Count) { break byip } }
                }
            }
        }
        $cmd = 'getprop ro.product.model; echo @@BAT; dumpsys battery; echo @@WIFI; dumpsys wifi | grep -m1 mWifiInfo; echo @@TEL; dumpsys telephony.registry | grep -E ''mServiceState=|mSignalStrength='' | head -4; echo @@BS; dumpsys batterystats | grep -i -m4 ''time remaining'''
        foreach ($s in $devs) {
            $o = (& $adb -s $s shell $cmd 2>$null) -join "`n"
            if ($o -notmatch 'level:\s*\d+') { continue }
            # запам'ятовуємо, де і хто: наступного разу знайдемо навіть на новій IP
            try {
                $nh = Get-Hw $s; if (-not $nh) { $nh = $hw }
                if ($s -match '^(.+):(\d+)$') { $port = $Matches[2]; $lastIp = $Matches[1]; $m2 = @(Get-Arp | Where-Object { $_[0] -eq $lastIp } | ForEach-Object { $_[1] }); if ($m2.Count) { $mac = $m2[0] } }
                $nv = @($port, $nh, $lastIp, $mac)
                if (($nv -join '|') -ne ($st -join '|')) { Set-Content $cache $nv -ErrorAction SilentlyContinue }
            } catch { }
            return $o
        }
        'NODEV'
    } @($script:adb, [string]$ph.ip, [string]$ph.cache, [string]$ph.serial)
}
function Update-PhoneCard([string]$key, [string]$t) {
    $ph = $script:phones[$key]
    if ($t -notmatch 'level:\s*(\d+)') {
        $ph.pct.Text = '--'; $ph.txt.Text = 'Не підключено'; $ph.fill.Width = 1; $ph.bolt.Visibility = 'Collapsed'
        if ($ph.ip) { $script:extraNext[$key] = (Get-Date).AddMinutes(5) }
        Set-CardWarn $script:extraCards[$key][1] 0; Set-PhoneVisible $key $false; return
    }
    Set-PhoneVisible $key $true
    $lv = [int]$Matches[1]
    if (-not $ph.name -and $t -match '^\s*([^\r\n@][^\r\n]*)') { $script:extraCards[$key][2].Text = 'Телефон · ' + $Matches[1].Trim() }
    $stc = $(if ($t -match 'status:\s*(\d+)') { [int]$Matches[1] } else { 0 })
    $plug = ($t -match '(AC|USB|Wireless) powered:\s*true')
    $chg = ($stc -eq 2 -or $plug)
    $tp = $(if ($t -match 'temperature:\s*(\d+)') { [int]$Matches[1] / 10 } else { $null })
    Set-CardWarn $script:extraCards[$key][1] (Get-BatWarn $lv $chg)
    $ph.pct.Text = "$lv%"
    $ph.bolt.Visibility = $(if ($chg) { 'Visible' } else { 'Collapsed' })
    $ph.fill.Width = [Math]::Max(1, 30 * $lv / 100)   # 30 = 36 - рамка 2+2 - поля 1+1
    $ph.fill.Background = Br $(if ($chg) { '#47A8FF' } elseif ($lv -le [int]$cfg.batLow) { '#FF5A4D' } elseif ($lv -le [int]$cfg.batWarn) { '#FFB547' } else { '#47C97A' })
    # скільки лишилось / до повного заряду, напруга, макс. струм
    $vv = $(if ($t -match '(?m)^\s*voltage:\s*(\d+)') { [double]$Matches[1] / 1000 } else { 0 })
    $tr = ''
    if ($t -match '(?i)(charge|battery|discharge) time remaining:\s*\+?(?:(\d+)d)?\s*(?:(\d+)h)?\s*(?:(\d+)m)?') {
        $mins = 1440 * [int]$Matches[2] + 60 * [int]$Matches[3] + [int]$Matches[4]
        if ($mins -gt 0) { $tr = $(if ($chg) { 'до повного ' } else { 'ще ' }) + (Format-Span $mins) }
    }
    $mc = $(if ($t -match 'Max charging current:\s*(\d+)') { [double]$Matches[1] / 1e6 } else { 0 })
    $l2 = @($tr); if ($vv -gt 0) { $l2 += "$(Fmt $vv '0.00') В" }; if ($mc -gt 0.05) { $l2 += "до $(Fmt $mc '0.0') А" }
    $ph.l2.Text = (($l2 | Where-Object { $_ }) -join ' · ')
    # зв'язок: Wi-Fi і стільниковий
    $ph.l3.Text = $(if ($t -match 'SSID:\s*"([^"]*)".*?RSSI:\s*(-?\d+)') { "Wi-Fi $($Matches[1]) · $($Matches[2]) дБм" } else { 'Wi-Fi не підключено' })
    $tel = ''
    if ($t -match '(?s)@@TEL(.*?)@@BS') {
        $ts = $Matches[1]
        $opm = [regex]::Matches($ts, 'mOperatorAlphaLong=([^,}]+)') | Where-Object { $_.Groups[1].Value -ne 'null' } | Select-Object -First 1
        if ($opm) {
            $tech = $(if ($ts -match 'getRilVoiceRadioTechnology=\d+\((\w+)\)') { $Matches[1] } else { '' })
            $lvl = $(if ($ts -match 'mSignalStrength=.*?level=(\d)') { $Matches[1] } else { '' })
            $tel = $opm.Groups[1].Value + $(if ($tech -and $tech -ne 'Unknown') { " · $tech" } else { '' }) + $(if ($lvl -ne '') { " · сигнал $lvl/4" } else { '' })
        }
    }
    $ph.l4.Text = $(if ($tel) { $tel } else { 'Мобільна мережа: немає' })
    $ph.txt.Text = $(if ($stc -eq 5) { 'Заряджено' } elseif ($chg) { 'Заряджається' } else { 'Від батареї' }) + $(if ($null -ne $tp) { " · $(Fmt $tp '0.#')°" } else { '' })
}
# список телефонів: phones = [{ip, name}, ...]; якщо немає - один із phoneIp/phoneName
$plist = @()
if ($cfg['phones']) { foreach ($pp in @($cfg['phones'])) { $plist += , @([string]$pp.ip, [string]$pp.name, [string]$pp.serial) } }
elseif ($script:adb) { $plist += , @([string]$cfg.phoneIp, [string]$cfg.phoneName) }
if (-not $script:adb) { $plist = @() }
$pi = 0
foreach ($pe in $plist) { $pi++; Add-PhoneCard $(if ($pi -eq 1) { 'phone' } else { "phone$pi" }) $pe[0] $pe[1] $(if ($pe.Count -gt 2) { $pe[2] } else { '' }) }

# ---------------- Сонце й космічна погода (NASA SDO + NOAA SWPC, без ключа) ----------------
$spImg = [System.Windows.Controls.Image]::new(); $spImg.Width = 120; $spImg.Height = 120; $spImg.Cursor = 'Hand'; $spImg.HorizontalAlignment = 'Center'
$spCap = TB '' 9 'Normal'; $spCap.Opacity = 0.75; $spCap.HorizontalAlignment = 'Center'; $spCap.Margin = '0,2,0,3'
$spKp = TB '' 11 'SemiBold'; $spWind = TB '' 10 'Normal'; $spFl = TB '' 10 'Normal'
$spBody = [StackPanel]::new()
foreach ($c in $spImg, $spCap, $spKp, $spWind, $spFl) { [void]$spBody.Children.Add($c) }
Add-ExtraCard 'space' 'Сонце й космічна погода' $spBody
$script:sunBands = @(@('0193', '193 Å · корона'), @('0304', '304 Å · хромосфера'), @('HMIIC', 'видимий диск'))
$script:sunIdx = 0; $script:sunTime = ''
function Set-SunImage {
    $bd = $script:sunBands[$script:sunIdx]
    $bi = [System.Windows.Media.Imaging.BitmapImage]::new()
    $bi.BeginInit()
    $bi.UriSource = [Uri]::new("https://sdo.gsfc.nasa.gov/assets/img/latest/latest_256_$($bd[0]).jpg?t=$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())")
    $bi.CreateOptions = 'IgnoreImageCache'
    $bi.EndInit()
    $spImg.Source = $bi
    $spCap.Text = "SDO · $($bd[1])"
    $spImg.ToolTip = "NASA SDO. Клік змінює діапазон: 193 Å (корональні діри), 304 Å (протуберанці), видимий диск (плями). Оновлено $($script:sunTime)"
}
$spImg.Add_MouseLeftButtonUp({ if ($script:placed) { $script:sunIdx = ($script:sunIdx + 1) % $script:sunBands.Count; Set-SunImage } })
$script:extraStart['space'] = {
    $script:extraNext['space'] = (Get-Date).AddMinutes(15)
    $sb = {
        $h = { param($u) $r = Invoke-WebRequest $u -TimeoutSec 20 -UseBasicParsing; if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content } }
        $o = @{}
        try { $k = (& $h 'https://services.swpc.noaa.gov/products/noaa-planetary-k-index.json') | ConvertFrom-Json; $o.kp = @($k)[-1].Kp } catch { }
        try { $o.wind = ((& $h 'https://services.swpc.noaa.gov/products/summary/solar-wind-speed.json') | ConvertFrom-Json).proton_speed } catch { }
        try { $o.flare = ((& $h 'https://services.swpc.noaa.gov/json/goes/primary/xray-flares-latest.json') | ConvertFrom-Json).current_class } catch { }
        $o | ConvertTo-Json -Compress
    }
    Start-ExtraJob 'space' $sb @()
}
$script:extraHandlers['space'] = {
    param($t)
    $o = $t | ConvertFrom-Json
    if ($null -ne $o.kp) {
        $kp = [double]$o.kp
        $lv = @(@(4, 'спокійно', '#47C97A'), @(5, 'слабка буря', '#FFD34D'), @(6, 'буря G1-G2', '#FFA23D'), @(99, 'сильна буря', '#FF5A4D'))
        foreach ($l in $lv) { if ($kp -lt $l[0]) { $spKp.Text = "Kp $(Fmt $kp '0.#') · $($l[1])"; $spKp.Foreground = Br $l[2]; break } }
    }
    if ($null -ne $o.wind) { $spWind.Text = "Сонячний вітер $([int]$o.wind) км/с" }
    if ($o.flare) {
        $fc = [string]$o.flare; $spFl.Text = "Рентген: клас $fc"
        $spFl.Foreground = Br $(switch -Regex ($fc) { '^[XM]' { '#FF5A4D' } '^C' { '#FFD34D' } default { '#9FB6CC' } })
    }
    $script:sunTime = (Get-Date).ToString('HH:mm')
    Set-SunImage
}
# ---------------- найважчі процеси ----------------
$pcRows = @()
$pcList = [StackPanel]::new()
foreach ($i in 0, 1, 2) {
    $g = [Grid]::new(); $g.Margin = '0,1,0,1'
    foreach ($w in [GridLength]::new(1, 'Star'), [GridLength]::Auto) { $cd = [ColumnDefinition]::new(); $cd.Width = $w; $g.ColumnDefinitions.Add($cd) }
    $nm = TB '' 10.5 'Normal'; $nm.TextTrimming = 'CharacterEllipsis'
    $vl = TB '' 10.5 'SemiBold' '#9FB6CC' 'Right'; [Grid]::SetColumn($vl, 1)
    [void]$g.Children.Add($nm); [void]$g.Children.Add($vl); [void]$pcList.Children.Add($g); $pcRows += , @($nm, $vl)
}
$pcMem = TB '' 9.5 'Normal'; $pcMem.Opacity = 0.8; $pcMem.Margin = '0,3,0,0'; $pcMem.TextTrimming = 'CharacterEllipsis'
$pcBody = [StackPanel]::new(); [void]$pcBody.Children.Add($pcList); [void]$pcBody.Children.Add($pcMem)
Add-ExtraCard 'procs' 'Найважчі процеси' $pcBody
$script:prcPrev = @{}; $script:prcAt = Get-Date; $script:prcCores = [Environment]::ProcessorCount
function Update-Procs {
    $now = Get-Date; $dt = ($now - $script:prcAt).TotalSeconds; $script:prcAt = $now
    $cpuBy = @{}; $memBy = @{}; $seen = @{}
    foreach ($pr in [System.Diagnostics.Process]::GetProcesses()) {
        try {
            $n = $pr.ProcessName
            if ($n -eq 'Idle') { continue }
            $memBy[$n] = [double]$memBy[$n] + $pr.WorkingSet64
            $cpu = $pr.TotalProcessorTime.TotalSeconds; $seen[$pr.Id] = $cpu
            $pv = $script:prcPrev[$pr.Id]
            if ($null -ne $pv -and $dt -gt 0.5) { $cpuBy[$n] = [double]$cpuBy[$n] + ($cpu - $pv) / $dt / $script:prcCores * 100 }
        }
        catch { }
        finally { $pr.Dispose() }
    }
    $script:prcPrev = $seen
    $top = @($cpuBy.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 3)
    for ($i = 0; $i -lt 3; $i++) {
        if ($i -lt $top.Count) { $pcRows[$i][0].Text = [string]$top[$i].Key; $pcRows[$i][1].Text = ('{0:0.#}%' -f $top[$i].Value) }
        else { $pcRows[$i][0].Text = ''; $pcRows[$i][1].Text = '' }
    }
    $mt = $memBy.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 1
    if ($mt) { $pcMem.Text = "RAM: $($mt.Key) $(Fmt ($mt.Value / 1GB) '0.0') ГБ" }
}

# ---------------- наука цього дня (uk.wikipedia onthisday, без ключа; фільтр за науковими словами й професіями) ----------------
$hsYear = TB '' 12 'SemiBold' '#FFB547'; $hsText = TB '' 10 'Normal'; $hsText.TextWrapping = 'Wrap'
$hsBody = [StackPanel]::new(); [void]$hsBody.Children.Add($hsYear); [void]$hsBody.Children.Add($hsText)
Add-ExtraCard 'hist' 'Наука цього дня' $hsBody
$script:histItems = @(); $script:histIdx = 0
$script:sciEv = '(?<![а-яіїєґ])(?:науков|вчен|фізик|хімік|астроном|біолог|математик|телескоп|космі|космос|ракет|супутник|зонд|планет|комет|нобел|експеримент|лаборатор|вакцин|реактор|комп.ютер|інтернет|квантов|днк|мікроскоп|винахід|винайш|теорі[яюї]|гіпотез|консорціум|протокол|процесор|лазер|електрон|атомн|ядерн|радіоактив|антибіотик|відкрив|відкрит[тоі] .{0,40}(?:елемент|закон|частинк|планет|зір|комет|галактик|вірус|бактері))'
$script:sciPerson = '(?<![а-яіїєґ])(?:фізик|фізико|хімік|астроном|біолог|математик|винахідник|вчений|науковець|природознавець|інженер|електротехнік|лікар|геолог|космонавт|астронавт|генетик|програміст|кібернетик|ботанік|зоолог|палеонтолог|мікробіолог|дослідник|хірург|біохімік|геофізик|метеоролог|механік|нобелівськ|фізіолог|анатом|імунолог|вірусолог|винахідниця)'
function Step-History([bool]$advance) {
    if (-not $script:histItems.Count) { return }
    if ($advance) { $script:histIdx = ($script:histIdx + 1) % $script:histItems.Count }
    $it = $script:histItems[$script:histIdx % $script:histItems.Count]
    $hsYear.Text = [string]$it.head; $hsText.Text = [string]$it.short; $hsText.ToolTip = [string]$it.text
}
$script:extraStart['hist'] = {
    $nowd = Get-Date
    $script:extraNext['hist'] = $nowd.Date.AddDays(1).AddMinutes(1)
    Start-ExtraJob 'hist' $script:httpGet @("https://uk.wikipedia.org/api/rest_v1/feed/onthisday/all/$($nowd.ToString('MM'))/$($nowd.ToString('dd'))")
}
$script:extraHandlers['hist'] = {
    param($t)
    $j = $t | ConvertFrom-Json
    $items = @()
    foreach ($kind in @(@('events', 'подія'), @('births', 'народився'), @('deaths', 'помер'))) {
        foreach ($e2 in @($j.($kind[0]))) {
            $tx = ([string]$e2.text) -replace '\s+', ' '
            $desc = (@($e2.pages | ForEach-Object { $_.description }) -join ' ')
            $ok = $(if ($kind[0] -eq 'events') { $tx -match $script:sciEv } else { ($desc -match $script:sciPerson) -or ($tx -match $script:sciPerson) })
            if (-not $ok) { continue }
            $sh = $tx; if ($sh.Length -gt 240) { $cut = $sh.Substring(0, 240); $sp = $cut.LastIndexOf(' '); if ($sp -gt 150) { $cut = $cut.Substring(0, $sp) }; $sh = $cut.TrimEnd(',', ';', ' ') + '…' }
            $items += [pscustomobject]@{ head = "$($e2.year) · $($kind[1])"; text = $tx; short = $sh }
        }
    }
    $script:histItems = @($items | Select-Object -First 16)
    $script:histIdx = 0
    $script:extraCards['hist'][2].Text = 'Наука цього дня · ' + (Get-Date).ToString('d MMMM', $ukc)
    if ($script:histItems.Count) { Step-History $false } else { $hsYear.Text = ''; $hsText.Text = 'На цю дату в науці нічого відомого не знайшлось.' }
}
# ---------------- спільне: показати / сховати картку, що має сенс лише коли є дані (телефон, медіа, ТВ) ----------------
function Set-ExtraVisible([string]$key, [bool]$on) {
    $c = $script:extraCards[$key][1]
    $new = $(if ($on -and (Test-Show $key)) { 'Visible' } else { 'Collapsed' })
    if ($c.Visibility -ne $new) { $c.Visibility = $new; if ($script:placed) { $win.UpdateLayout(); Update-Fit; Update-Mirrors } }
}
function New-IconBtn([string]$glyph, [string]$tip, [scriptblock]$onClick, [double]$size = 14) {
    $t = TB $glyph $size 'Normal' '#D5DEE7'; $t.FontFamily = 'Segoe MDL2 Assets'; $t.Cursor = [System.Windows.Input.Cursors]::Hand
    $t.Margin = '0,0,0,0'; $t.Padding = '7,3,7,3'; $t.ToolTip = $tip; $t.Background = [Brushes]::Transparent; $t.VerticalAlignment = 'Center'
    $t.Add_MouseEnter({ param($s, $e) $s.Foreground = Br '#FFFFFF'; $s.Background = Br '#22FFFFFF' })
    $t.Add_MouseLeave({ param($s, $e) $s.Foreground = Br '#D5DEE7'; $s.Background = [Brushes]::Transparent })
    $t.Add_PreviewMouseLeftButtonDown($onClick)
    $t
}

# ---------------- зараз грає (системна панель медіа Windows: YouTube у браузері, AIMP, Spotify...) ----------------
$mdArt = [System.Windows.Controls.Image]::new(); $mdArt.Width = 44; $mdArt.Height = 44; $mdArt.Stretch = 'UniformToFill'; $mdArt.Margin = '0,0,8,0'; $mdArt.VerticalAlignment = 'Top'
$mdArt.Clip = [RectangleGeometry]::new([Rect]::new(0, 0, 44, 44), 5, 5)
$mdTitle = TB '' 11 'SemiBold'; $mdTitle.TextWrapping = 'Wrap'; $mdTitle.TextTrimming = 'CharacterEllipsis'
$mdTitle.LineStackingStrategy = 'BlockLineHeight'; $mdTitle.LineHeight = 14.5; $mdTitle.MaxHeight = 29.5   # рівно 2 рядки (емодзі в назві інакше роздуває рядок)
$mdArtist = TB '' 9.5 'Normal'; $mdArtist.Opacity = 0.85; $mdArtist.TextTrimming = 'CharacterEllipsis'
$mdApp = TB '' 9 'Normal'; $mdApp.Opacity = 0.55; $mdApp.TextTrimming = 'CharacterEllipsis'
$mdTxt = [StackPanel]::new(); $mdTxt.VerticalAlignment = 'Center'; foreach ($x in $mdTitle, $mdArtist, $mdApp) { [void]$mdTxt.Children.Add($x) }
$mdTop = [Grid]::new(); $mc0 = [ColumnDefinition]::new(); $mc0.Width = [GridLength]::Auto; [void]$mdTop.ColumnDefinitions.Add($mc0); [void]$mdTop.ColumnDefinitions.Add([ColumnDefinition]::new())
[Grid]::SetColumn($mdTxt, 1); [void]$mdTop.Children.Add($mdArt); [void]$mdTop.Children.Add($mdTxt)
# AIMP у системну медіапанель Windows не пише - для нього власний Remote API (працює і в PowerShell 7)
if (-not ('AimpRemote' -as [type])) {
    try { Add-Type -TypeDefinition @'
using System;
using System.IO.MemoryMappedFiles;
using System.Runtime.InteropServices;
// AIMP Remote API (apiRemote.h): вікно й спільна пам'ять "AIMP2_RemoteInfo"
public static class AimpRemote {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string c, string w);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr res);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    const uint WM_AIMP_COMMAND = 0x400 + 0x75, WM_AIMP_PROPERTY = 0x400 + 0x77;
    public static IntPtr Wnd() { return FindWindow("AIMP2_RemoteInfo", "AIMP2_RemoteInfo"); }
    // 0 - зупинено, 1 - пауза, 2 - грає, -1 - AIMP не запущено
    public static int State() {
        IntPtr h = Wnd(); if (h == IntPtr.Zero) return -1;
        IntPtr r; if (SendMessageTimeout(h, WM_AIMP_PROPERTY, (IntPtr)0x40, IntPtr.Zero, 2, 300, out r) == IntPtr.Zero) return -1;
        return (int)r;
    }
    // позиція відтворення, мс (-1 - не вдалося)
    public static int Position() {
        IntPtr h = Wnd(); if (h == IntPtr.Zero) return -1;
        IntPtr r; if (SendMessageTimeout(h, WM_AIMP_PROPERTY, (IntPtr)0x20, IntPtr.Zero, 2, 300, out r) == IntPtr.Zero) return -1;
        return (int)r;
    }
    // 14 - пуск/пауза, 17 - наступний, 18 - попередній
    public static void Cmd(int c) { IntPtr h = Wnd(); if (h != IntPtr.Zero) PostMessage(h, WM_AIMP_COMMAND, (IntPtr)c, IntPtr.Zero); }
    // [альбом, виконавець, дата, файл, жанр, назва, тривалість мс] або null
    public static string[] Info() {
        try {
            using (var mm = MemoryMappedFile.OpenExisting("AIMP2_RemoteInfo", MemoryMappedFileRights.Read))
            using (var v = mm.CreateViewAccessor(0, 2048, MemoryMappedFileAccess.Read)) {
                if (v.ReadInt32(4) == 0) return null;
                int dur = v.ReadInt32(16);
                var res = new string[7]; long pos = 88;
                for (int i = 0; i < 6; i++) {
                    int n = v.ReadInt32(40 + 4 * i); if (n < 0 || pos + 2L * n > 2048) return null;
                    var ch = new char[n]; v.ReadArray(pos, ch, 0, n); res[i] = new string(ch); pos += 2L * n;
                }
                res[6] = dur.ToString();
                return res;
            }
        } catch { return null; }
    }
}
'@ } catch { Log "aimp api: $($_.Exception.Message)" }
}
$mdPos = [Grid]::new(); $mdPos.Height = 3; $mdPos.Margin = '0,6,0,0'
$mdPosA = [ColumnDefinition]::new(); $mdPosB = [ColumnDefinition]::new(); [void]$mdPos.ColumnDefinitions.Add($mdPosA); [void]$mdPos.ColumnDefinitions.Add($mdPosB)
$mdTrk = [Border]::new(); $mdTrk.Background = Br '#33FFFFFF'; $mdTrk.CornerRadius = 1.5; [Grid]::SetColumnSpan($mdTrk, 2)
$mdFill = [Border]::new(); $mdFill.Background = Br '#3FA7FF'; $mdFill.CornerRadius = 1.5
[void]$mdPos.Children.Add($mdTrk); [void]$mdPos.Children.Add($mdFill); $mdPos.Visibility = 'Collapsed'
$script:mdCmdFile = Join-Path $env:TEMP "dw-media-cmd-$PID.txt"
$script:mdSrc = ''; $script:mdSmtc = $null; $script:mdCoverDir = $null
function Send-MediaCmd([string]$c) {
    if ($script:mdSrc -eq 'aimp') { [AimpRemote]::Cmd($(switch ($c) { 'toggle' { 14 } 'next' { 17 } 'prev' { 18 } })); return }
    try { [System.IO.File]::WriteAllText($script:mdCmdFile, $c) } catch { Log "media cmd: $($_.Exception.Message)" }
}
function Format-Hms([int]$ms) { $t = [TimeSpan]::FromMilliseconds([Math]::Max(0, $ms)); if ($t.TotalHours -ge 1) { '{0}:{1:00}:{2:00}' -f [int][Math]::Floor($t.TotalHours), $t.Minutes, $t.Seconds } else { '{0}:{1:00}' -f $t.Minutes, $t.Seconds } }
function Set-MediaArtFile([string]$dir) {
    if ($dir -eq $script:mdCoverDir) { return }
    $script:mdCoverDir = $dir; $mdArt.Source = $null; $mdArt.Visibility = 'Collapsed'
    if (-not $dir -or -not (Test-Path -LiteralPath $dir)) { return }
    $f = Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^(cover|folder|front|album)\.(jpe?g|png)$' } | Select-Object -First 1
    if (-not $f) { return }
    try {
        $bi = [System.Windows.Media.Imaging.BitmapImage]::new(); $bi.BeginInit(); $bi.StreamSource = [System.IO.MemoryStream]::new([System.IO.File]::ReadAllBytes($f.FullName))
        $bi.DecodePixelWidth = 88; $bi.CacheOption = 'OnLoad'; $bi.EndInit(); $bi.Freeze(); $mdArt.Source = $bi; $mdArt.Visibility = 'Visible'
    }
    catch { }
}
$mdPrev = New-IconBtn ([string][char]0xE892) 'Попередній' { param($s, $e) $e.Handled = $true; Send-MediaCmd 'prev' }
$mdPlay = New-IconBtn ([string][char]0xE768) 'Пуск / пауза' { param($s, $e) $e.Handled = $true; Send-MediaCmd 'toggle'; $mdPlay.Text = $(if ($mdPlay.Text -eq [string][char]0xE769) { [string][char]0xE768 } else { [string][char]0xE769 }) } 16
$mdNext = New-IconBtn ([string][char]0xE893) 'Наступний' { param($s, $e) $e.Handled = $true; Send-MediaCmd 'next' }
$mdBtns = [StackPanel]::new(); $mdBtns.Orientation = 'Horizontal'; $mdBtns.HorizontalAlignment = 'Center'; $mdBtns.Margin = '0,4,0,0'
foreach ($x in $mdPrev, $mdPlay, $mdNext) { [void]$mdBtns.Children.Add($x) }
$mdBody = [StackPanel]::new(); [void]$mdBody.Children.Add($mdTop); [void]$mdBody.Children.Add($mdPos); [void]$mdBody.Children.Add($mdBtns)
Add-ExtraCard 'media' 'Зараз грає' $mdBody
$script:extraCards['media'][1].Visibility = 'Collapsed'
$script:mdProc = $null; $script:mdRead = $null; $script:mdStartAt = [datetime]::MinValue; $script:mdKey = ''
function Start-MediaHelper {
    $script:mdStartAt = (Get-Date).AddSeconds(30)
    $hp = Join-Path $root 'media-helper.ps1'; if (-not (Test-Path -LiteralPath $hp)) { return }
    try {
        $psi = [System.Diagnostics.ProcessStartInfo]::new((Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'),
            "-NoProfile -ExecutionPolicy Bypass -File `"$hp`" -ParentPid $PID -CmdFile `"$($script:mdCmdFile)`"")
        $psi.UseShellExecute = $false; $psi.RedirectStandardOutput = $true; $psi.CreateNoWindow = $true; $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
        $script:mdProc = [System.Diagnostics.Process]::Start($psi)
        $script:mdRead = $script:mdProc.StandardOutput.ReadLineAsync()
    }
    catch { Log "media helper: $($_.Exception.Message)"; $script:mdProc = $null; $script:mdRead = $null }
}
function Get-AppLabel([string]$a) {
    $a = ($a -split '!')[-1] -replace '\.exe$', ''
    $a = ($a -split '\.')[-1]
    switch -regex ($a) { '^chrome$' { 'Chrome' } '^msedge$' { 'Edge' } '^firefox$' { 'Firefox' } '^spotify' { 'Spotify' } '^aimp' { 'AIMP' } default { if ($a) { $a.Substring(0, 1).ToUpper() + $a.Substring(1) } else { '' } } }
}
function Receive-Media {
    if (-not (Test-Show 'media')) { return }
    if (-not $script:mdProc -or $script:mdProc.HasExited) {
        if (-not ($script:mdRead -and -not $script:mdRead.IsCompleted) -and (Get-Date) -ge $script:mdStartAt) { Start-MediaHelper }
        Show-Media; return
    }
    $state = $null
    while ($script:mdRead -and $script:mdRead.IsCompleted) {
        $ln = $script:mdRead.Result
        if ($null -eq $ln) { $script:mdRead = $null; break }
        if ($ln.StartsWith('{"art"')) {
            try {
                $a = $ln | ConvertFrom-Json
                if ($a.key -eq $script:mdKey) {
                    $bi = [System.Windows.Media.Imaging.BitmapImage]::new(); $bi.BeginInit(); $bi.StreamSource = [System.IO.MemoryStream]::new([Convert]::FromBase64String($a.art))
                    $bi.DecodePixelWidth = 88; $bi.CacheOption = 'OnLoad'; $bi.EndInit(); $bi.Freeze()
                    $mdArt.Source = $bi; $mdArt.Visibility = 'Visible'
                }
            }
            catch { }
        }
        else { $state = $ln }
        $script:mdRead = $script:mdProc.StandardOutput.ReadLineAsync()
    }
    if ($state) { try { $o = $state | ConvertFrom-Json; if ($o.error) { Log "media: $($o.error)" } else { $script:mdSmtc = $o } } catch { } }
    Show-Media
}
# що показати: системна медіапанель, якщо там щось грає; інакше AIMP (грає або на паузі); інакше те, що на паузі в панелі
function Show-Media {
    $o = $script:mdSmtc
    $smtcOn = ($o -and $o.on -and $o.title); $smtcPlay = ($smtcOn -and $o.playing)
    $as = $(if ('AimpRemote' -as [type]) { [AimpRemote]::State() } else { -1 })
    if (-not $smtcPlay -and $as -ge 1) {
        $ai = [AimpRemote]::Info()
        if ($ai) {
            $script:mdSrc = 'aimp'
            $title = $(if ($ai[5]) { $ai[5] } else { [System.IO.Path]::GetFileNameWithoutExtension($ai[3]) })
            $k = "aimp|$title"
            if ($k -ne $script:mdKey) { $script:mdKey = $k; $script:mdCoverDir = '?' }
            Set-MediaArtFile ([System.IO.Path]::GetDirectoryName($ai[3]))
            $mdTitle.Text = $title; $mdTitle.ToolTip = $ai[3]
            $mdArtist.Text = $ai[1]; $mdArtist.Visibility = $(if ($ai[1]) { 'Visible' } else { 'Collapsed' })
            $dur = [int]$ai[6]; $pos = [AimpRemote]::Position()
            if ($dur -gt 0 -and $pos -ge 0) {
                $fr = [Math]::Min(1.0, $pos / $dur)
                $mdPosA.Width = [GridLength]::new([Math]::Max($fr, 0.001), 'Star'); $mdPosB.Width = [GridLength]::new([Math]::Max(1 - $fr, 0.001), 'Star'); $mdPos.Visibility = 'Visible'
                $mdApp.Text = "AIMP · $(Format-Hms $pos) / $(Format-Hms $dur)"
            }
            else { $mdPos.Visibility = 'Collapsed'; $mdApp.Text = 'AIMP' }
            $mdPlay.Text = $(if ($as -eq 2) { [string][char]0xE769 } else { [string][char]0xE768 })
            $mdPrev.Opacity = 1; $mdNext.Opacity = 1
            $script:extraCards['media'][2].Text = $(if ($as -eq 2) { 'Зараз грає' } else { 'На паузі' })
            Set-ExtraVisible 'media' $true
            return
        }
    }
    if (-not $smtcOn) { $script:mdSrc = ''; Set-ExtraVisible 'media' $false; return }
    $script:mdSrc = 'smtc'
    $k = "$($o.app)|$($o.title)|$($o.artist)"
    if ($k -ne $script:mdKey) { $script:mdKey = $k; $script:mdCoverDir = $null; $mdArt.Source = $null; $mdArt.Visibility = 'Collapsed' }
    $mdTitle.Text = $o.title; $mdTitle.ToolTip = $o.title
    $mdArtist.Text = $o.artist; $mdArtist.Visibility = $(if ($o.artist) { 'Visible' } else { 'Collapsed' })
    $mdApp.Text = Get-AppLabel $o.app; $mdPos.Visibility = 'Collapsed'
    $mdPlay.Text = $(if ($o.playing) { [string][char]0xE769 } else { [string][char]0xE768 })
    $mdPrev.Opacity = $(if ($o.prev) { 1 } else { 0.3 }); $mdNext.Opacity = $(if ($o.next) { 1 } else { 0.3 })
    $script:extraCards['media'][2].Text = $(if ($o.playing) { 'Зараз грає' } else { 'На паузі' })
    Set-ExtraVisible 'media' $true
}

# ---------------- телевізор Samsung (Tizen): стан і пульт через tv.ps1 (див. D:\Programs\Utility\SamsungTV) ----------------
# Картка є, лише якщо в config.json задано tvIp; видно її, поки телевізор увімкнений.
$script:tvScript = [string]$cfg.tvScript
if (-not $script:tvScript) { $script:tvScript = Join-Path (Split-Path $root) 'SamsungTV\tv.ps1' }
$script:tvOn = ([string]$cfg.tvIp) -and (Test-Path -LiteralPath $script:tvScript)
if ($script:tvOn) {
    $tvName = TB 'Телевізор' 11 'SemiBold'; $tvName.TextTrimming = 'CharacterEllipsis'
    $tvInfo = TB '' 9.5 'Normal'; $tvInfo.Opacity = 0.75; $tvInfo.TextTrimming = 'CharacterEllipsis'
    $script:tvPend = @{ key = $null; n = 0 }
    $script:tvTimer = [System.Windows.Threading.DispatcherTimer]::new(); $script:tvTimer.Interval = [TimeSpan]::FromMilliseconds(450)
    function Invoke-TvSend($p) {
        if (-not $p.key) { return }
        try {
            $th = $(if ((Get-Process -Id $PID).Name -match '^pwsh') { (Get-Process -Id $PID).Path } else { $pc = Get-Command pwsh.exe -ErrorAction SilentlyContinue; if ($pc) { $pc.Source } else { (Get-Process -Id $PID).Path } })   # tv.ps1 надійно працює лише в PowerShell 7 (у 5.1 ТВ мовчить)
            $tvIp = [string]$cfg['tvIp']; $tvLog = Join-Path $env:TEMP 'dw-tv.log'; Start-Process $th -WindowStyle Hidden -RedirectStandardOutput $tvLog -RedirectStandardError ($tvLog + '.err') -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$($script:tvScript)`"", '-Ip', $tvIp, '-Keys', $p.key, '-Repeat', $p.n, '-DelayMs', 150
            Log "tv: $($p.key) x$($p.n)"
        }
        catch { Log "tv send: $($_.Exception.Message)" }
        if ($p.key -eq 'KEY_POWER') { $script:extraNext['tv'] = (Get-Date).AddSeconds(6) }
    }
    $script:tvTimer.Add_Tick({ $script:tvTimer.Stop(); $p = $script:tvPend; $script:tvPend = @{ key = $null; n = 0 }; Invoke-TvSend $p })
    # кілька натискань поспіль (гучність) збираються в один виклик: tv.ps1 щоразу заново під'єднується до ТВ
    function Send-TvKey([string]$k) {
        $script:tvTimer.Stop()
        if ($script:tvPend.key -eq $k) { $script:tvPend.n++ }
        else { Invoke-TvSend $script:tvPend; $script:tvPend = @{ key = $k; n = 1 } }
        $script:tvTimer.Start()
    }
    $tvBtns = [StackPanel]::new(); $tvBtns.Orientation = 'Horizontal'; $tvBtns.HorizontalAlignment = 'Center'; $tvBtns.Margin = '0,4,0,0'
    foreach ($b in @(
            @([char]0xE738, 'Тихіше', 'KEY_VOLDOWN'), @([char]0xE710, 'Гучніше', 'KEY_VOLUP'), @([char]0xE74F, 'Без звуку', 'KEY_MUTE'),
            @([char]0xE80F, 'Головний екран', 'KEY_HOME'), @([char]0xE7E8, 'Вимкнути телевізор', 'KEY_POWER'))) {
        $bt = New-IconBtn ([string]$b[0]) $b[1] { param($s, $e) $e.Handled = $true; Send-TvKey ([string]$s.Tag) }
        $bt.Tag = $b[2]; [void]$tvBtns.Children.Add($bt)
    }
    $tvBody = [StackPanel]::new(); foreach ($x in $tvName, $tvInfo, $tvBtns) { [void]$tvBody.Children.Add($x) }
    Add-ExtraCard 'tv' 'Телевізор' $tvBody
    $script:extraCards['tv'][1].Visibility = 'Collapsed'
    $script:extraStart['tv'] = {
        $script:extraNext['tv'] = (Get-Date).AddSeconds(20)
        Start-ExtraJob 'tv' { param($u) try { (Invoke-WebRequest $u -TimeoutSec 3 -UseBasicParsing).Content } catch { 'OFF' } } @("http://$($cfg.tvIp):8001/api/v2/")
    }
    $script:extraHandlers['tv'] = {
        param($t)
        $d = $null; if ($t -and $t -ne 'OFF') { try { $d = ($t | ConvertFrom-Json).device } catch { } }
        if (-not $d -or [string]$d.PowerState -ne 'on') { Set-ExtraVisible 'tv' $false; $script:extraNext['tv'] = (Get-Date).AddSeconds(30); return }
        $tvName.Text = [System.Net.WebUtility]::HtmlDecode([string]$d.name)
        $tvInfo.Text = "$($d.modelName) · увімкнений"
        Set-ExtraVisible 'tv' $true
    }
    $script:extraNext['tv'] = Get-Date
}

# ---------------- спільні: ширина, початок, тік ----------------
foreach ($k in 'alert', 'air', 'rates', 'hist', 'space') { $script:extraNext[$k] = Get-Date }
function Update-ExtraTick($now) {
    Receive-ExtraJobs
    Receive-Media
    foreach ($k in @($script:extraNext.Keys)) {
        if (-not (Test-Show $k)) { continue }
        if ($now -ge $script:extraNext[$k]) { $stt = $script:extraStart[$k]; & $stt }
    }
    if ($script:extraCards['net'][1].Visibility -eq 'Visible') { Update-Net }
    if ($script:tick % 30 -eq 0 -and $script:extraCards['moon'][1].Visibility -eq 'Visible') { Update-Moon }
    if ($script:tick % 10 -eq 0 -and $script:extraCards['procs'][1].Visibility -eq 'Visible') { Update-Procs }
    if ($script:tick % 25 -eq 0 -and $script:extraCards['hist'][1].Visibility -eq 'Visible') { Step-History $true }
}
