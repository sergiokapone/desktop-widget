# ExtraWidgets.ps1 - додаткові віджети (друга колонка зліва). Підключається з DesktopWidget.ps1 (dot-source),
# тож бачить ті самі змінні ($win, $cfg, $root, $isH) і функції (Br, TB, Log, Format-Span, Test-Show).
# Віджети: alert (повітряна тривога), air (повітря й УФ), rates (курс НБУ), net (мережа), moon (Місяць і день),
#          phone (заряд телефона через ADB), quick (швидкий запуск).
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
        $alState.Text = 'ПОВІТРЯНА ТРИВОГА'; $alState.Foreground = Br '#FF6A5C'; $card.Background = Br '#C0551515'
        $alSince.Text = "з $($ch.ToString('HH:mm'))" + $(if ($sp) { " · $sp" } else { '' })
    }
    else {
        $alState.Text = 'Тривоги немає'; $alState.Foreground = Br '#47C97A'; $card.ClearValue([Border]::BackgroundProperty)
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
    $date = ''
    foreach ($cc in @($cfg.rates)) {
        $cur = @($curAll) | Where-Object { $_.cc -eq $cc } | Select-Object -First 1
        if (-not $cur) { continue }
        $date = ([string]$cur.exchangedate).Substring(0, 5)
        $pv = @($prevAll) | Where-Object { $_.cc -eq $cc } | Select-Object -First 1
        $g = [Grid]::new(); $g.Margin = '0,1,0,1'
        foreach ($w in [GridLength]::Auto, [GridLength]::new(1, 'Star'), [GridLength]::Auto) { $cd = [ColumnDefinition]::new(); $cd.Width = $w; $g.ColumnDefinitions.Add($cd) }
        $n = TB $cc 11 'SemiBold' '#9FB6CC'; $n.Width = 34
        $r = TB (Fmt $cur.rate '0.00') 13 'SemiBold'; $r.HorizontalAlignment = 'Right'; $r.Margin = '0,0,5,0'; [Grid]::SetColumn($r, 1)
        [void]$g.Children.Add($n); [void]$g.Children.Add($r)
        if ($pv) {
            $dl = [double]$cur.rate - [double]$pv.rate
            if ([Math]::Abs($dl) -ge 0.005) {
                $ar = TB ($(if ($dl -gt 0) { '▲' } else { '▼' }) + (Fmt ([Math]::Abs($dl)) '0.00')) 9 'Normal' $(if ($dl -gt 0) { '#FF8A7A' } else { '#7FD39A' }); $ar.VerticalAlignment = 'Center'; $ar.Width = 44
                [Grid]::SetColumn($ar, 2); [void]$g.Children.Add($ar)
            }
        }
        [void]$rtList.Children.Add($g)
    }
    $script:extraCards['rates'][2].Text = 'Курс НБУ' + $(if ($date) { " · $date" } else { '' })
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

# ---------------- телефон через ADB ----------------
$script:adb = ''
foreach ($cand in @([string]$cfg.adbPath, (Join-Path $root 'platform-tools\adb.exe'))) { if ($cand -and (Test-Path $cand)) { $script:adb = $cand; break } }
if (-not $script:adb) { $gc = Get-Command adb.exe -ErrorAction SilentlyContinue; if ($gc) { $script:adb = $gc.Source } }
$phBar = [Border]::new(); $phBar.Width = 36; $phBar.Height = 14; $phBar.BorderBrush = Br '#A9B7C6'; $phBar.BorderThickness = 1.5; $phBar.CornerRadius = 3; $phBar.Margin = '0,0,8,0'; $phBar.VerticalAlignment = 'Center'
$phFill = [Border]::new(); $phFill.HorizontalAlignment = 'Left'; $phFill.Width = 1; $phFill.CornerRadius = 1.5; $phFill.Margin = '1'; $phBar.Child = $phFill
$phPct = TB '--' 18 'Light'; $phTxt = TB 'Телефон' 9.5 'Normal'; $phTxt.Opacity = 0.85
$phSt = [StackPanel]::new(); $phSt.VerticalAlignment = 'Center'; [void]$phSt.Children.Add($phPct); [void]$phSt.Children.Add($phTxt)
$phBody = [StackPanel]::new(); $phBody.Orientation = 'Horizontal'; [void]$phBody.Children.Add($phBar); [void]$phBody.Children.Add($phSt)
Add-ExtraCard 'phone' $(if ([string]$cfg.phoneName) { "Телефон · $($cfg.phoneName)" } else { 'Телефон' }) $phBody
if (-not $script:adb) { $script:extraCards['phone'][1].Visibility = 'Collapsed' }
$script:extraStart['phone'] = {
    $script:extraNext['phone'] = (Get-Date).AddMinutes([Math]::Max(1, [int]$cfg.phoneMinutes))
    Start-ExtraJob 'phone' {
        param($adb)
        $devs = @(& $adb devices 2>$null | Select-Object -Skip 1 | Where-Object { $_ -match '\sdevice$' } | ForEach-Object { ($_ -split '\s+')[0] })
        foreach ($s in $devs) { $o = (& $adb -s $s shell dumpsys battery 2>$null) -join "`n"; if ($o -match 'level:\s*\d+') { return $o } }
        'NODEV'
    } @($script:adb)
}
$script:extraHandlers['phone'] = {
    param($t)
    if ($t -notmatch 'level:\s*(\d+)') { $phPct.Text = '--'; $phTxt.Text = 'Не підключено'; $phFill.Width = 1; return }
    $lv = [int]$Matches[1]
    $stc = $(if ($t -match 'status:\s*(\d+)') { [int]$Matches[1] } else { 0 })
    $plug = ($t -match '(AC|USB|Wireless) powered:\s*true')
    $tp = $(if ($t -match 'temperature:\s*(\d+)') { [int]$Matches[1] / 10 } else { $null })
    $phPct.Text = "$lv%"
    $phFill.Width = [Math]::Max(1, 31 * $lv / 100)
    $phFill.Background = Br $(if ($stc -eq 2 -or $plug) { '#47A8FF' } elseif ($lv -le [int]$cfg.batLow) { '#FF5A4D' } elseif ($lv -le [int]$cfg.batWarn) { '#FFB547' } else { '#47C97A' })
    $phTxt.Text = $(if ($stc -eq 5) { 'Заряджено' } elseif ($stc -eq 2 -or $plug) { 'Заряджається' } else { 'Від батареї' }) + $(if ($null -ne $tp) { " · $(Fmt $tp '0.#')°" } else { '' })
}

# ---------------- швидкий запуск ----------------
$qkGrid = [System.Windows.Controls.Primitives.UniformGrid]::new(); $qkGrid.Columns = 4
Add-ExtraCard 'quick' 'Швидкий запуск' $qkGrid
function Get-QuickIcon([string]$path) {
    try {
        $p = $path; if (-not [System.IO.Path]::IsPathRooted($p)) { $gc = Get-Command $p -ErrorAction SilentlyContinue; if ($gc) { $p = $gc.Source } }
        $ic = [System.Drawing.Icon]::ExtractAssociatedIcon($p)
        $bs = [System.Windows.Interop.Imaging]::CreateBitmapSourceFromHIcon($ic.Handle, [System.Windows.Int32Rect]::Empty, [System.Windows.Media.Imaging.BitmapSizeOptions]::FromEmptyOptions())
        $bs.Freeze(); $ic.Dispose(); $bs
    }
    catch { $null }
}
foreach ($q in @($cfg.quick)) {
    if (-not $q -or -not $q.path) { continue }
    $bd = [Border]::new(); $bd.Width = 30; $bd.Height = 30; $bd.CornerRadius = 6; $bd.Margin = '1'; $bd.Background = Br '#20FFFFFF'; $bd.Cursor = [System.Windows.Input.Cursors]::Hand
    $bd.ToolTip = $(if ($q.name) { [string]$q.name } else { [string]$q.path }); $bd.Tag = $q
    $src = Get-QuickIcon ([string]$q.path)
    if ($src) { $im = [System.Windows.Controls.Image]::new(); $im.Source = $src; $im.Width = 20; $im.Height = 20; $bd.Child = $im }
    else { $bd.Child = TB '▶' 13 'Bold' '#9FB6CC' 'Center'; $bd.Child.VerticalAlignment = 'Center' }
    $bd.Add_MouseEnter({ param($s, $e) $s.Background = Br '#40FFFFFF' }); $bd.Add_MouseLeave({ param($s, $e) $s.Background = Br '#20FFFFFF' })
    $bd.Add_PreviewMouseLeftButtonDown({
            param($s, $e)
            $e.Handled = $true
            try { $q2 = $s.Tag; if ($q2.args) { Start-Process ([string]$q2.path) -ArgumentList ([string]$q2.args) } else { Start-Process ([string]$q2.path) } }
            catch { Log "quick: $($_.Exception.Message)" }
        })
    [void]$qkGrid.Children.Add($bd)
}
if (-not $qkGrid.Children.Count) { $script:extraCards['quick'][1].Visibility = 'Collapsed' }

# ---------------- спільні: ширина, початок, тік ----------------
foreach ($k in 'alert', 'air', 'rates', 'phone') { $script:extraNext[$k] = Get-Date }
function Update-ExtraTick($now) {
    Receive-ExtraJobs
    foreach ($k in @($script:extraNext.Keys)) {
        if ($script:extraCards[$k][1].Visibility -ne 'Visible') { continue }
        if ($now -ge $script:extraNext[$k]) { $stt = $script:extraStart[$k]; & $stt }
    }
    if ($script:extraCards['net'][1].Visibility -eq 'Visible') { Update-Net }
    if ($script:tick % 30 -eq 0 -and $script:extraCards['moon'][1].Visibility -eq 'Visible') { Update-Moon }
}
