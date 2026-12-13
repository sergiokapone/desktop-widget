using namespace System.Windows
using namespace System.Windows.Controls
using namespace System.Windows.Media
using namespace System.Windows.Shapes

# DesktopWidget: стовпчик віджетів на робочому столі (годинник, погода, календар, батарея, CPU/RAM, диски).
# Портативно: усе поруч (config.json, last-weather.json, widget.log). Запуск: DesktopWidget.cmd
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase, System.Windows.Forms, System.Drawing

$root = $PSScriptRoot
$cfgPath = Join-Path $root 'config.json'
$wxCache = Join-Path $root 'last-weather.json'
$logPath = Join-Path $root 'widget.log'
Set-Content $logPath "$(Get-Date -Format s) start" -Encoding utf8
function Log($m) { Add-Content $logPath "$(Get-Date -Format s) $m" -Encoding utf8 }
# Windows PowerShell 5.1 не має Start-ThreadJob (модуль ThreadJob): підміняємо на Start-Job
if (-not (Get-Command Start-ThreadJob -ErrorAction SilentlyContinue)) {
    function Start-ThreadJob { param([scriptblock]$ScriptBlock, [object[]]$ArgumentList) Start-Job -ScriptBlock $ScriptBlock -ArgumentList $ArgumentList }
}

# одна копія
$script:mutex = [System.Threading.Mutex]::new($false, 'Local\DesktopWidgetSP')
if (-not $script:mutex.WaitOne(0)) { exit }

# ---------- конфіг ----------
$cfg = [ordered]@{
    city = 'Київ'; lat = 50.4501; lon = 30.5234
    width = 150; right = 14; top = 8
    opacity = 1.0; pinToDesktop = $false; weatherMinutes = 5
    layout = 'vertical'; columns = 0; grid = 10; snap = 12; locked = $false; mirror = $false
    batWarn = 50; batLow = 20
    diskLeds = 'all'; ledMaxHz = 3; drivesShow = 'all'
    calendars = @(); eventsDays = 7; eventsMax = 0; eventsMinutes = 15
    lightRegion = 'kyiv-region'; lightQueue = '5.1'; lightMinutes = 5; lightChannel = 'svitlobot_fot_svitlo'; lightChannelSeconds = 300
    alertRegion = 'м. Київ'; alertSeconds = 60; airMinutes = 30; rates = @('USD', 'EUR'); ratesMinutes = 60; pingHost = '1.1.1.1'
    adbPath = ''; phoneName = ''; phoneIp = ''; phoneMinutes = 2; tvIp = ''; tvScript = ''
    show = [ordered]@{ clock = $true; weather = $true; calendar = $true; date = $true; battery = $true; light = $true; gauges = $true; drives = $true }
}
if (Test-Path $cfgPath) {
    $u = Get-Content $cfgPath -Raw -Encoding utf8 | ConvertFrom-Json
    foreach ($p in $u.PSObject.Properties) { $cfg[$p.Name] = $p.Value }
}
else { $cfg | ConvertTo-Json -Depth 6 | Set-Content $cfgPath -Encoding utf8 }

# які віджети показувати (відсутній ключ = показувати)
function Test-Show([string]$n) { $s = $cfg['show']; if ($null -eq $s) { return $true }; $v = $s.$n; if ($null -eq $v) { $true } else { [bool]$v } }
function Save-Cfg { $cfg | ConvertTo-Json -Depth 6 | Set-Content $cfgPath -Encoding utf8; $script:cfgStamp = (Get-Item $cfgPath).LastWriteTimeUtc }
$script:cfgStamp = (Get-Item $cfgPath).LastWriteTimeUtc
# змінили "city" у config.json -> знаходимо координати (Open-Meteo geocoding, надсилається лише назва міста)
if ($cfg.city -ne $cfg['geoCity']) {
    try {
        $gq = Invoke-RestMethod ('https://geocoding-api.open-meteo.com/v1/search?count=1&language=uk&name=' + [uri]::EscapeDataString([string]$cfg.city)) -TimeoutSec 8
        if ($gq.results) {
            $r0 = $gq.results[0]
            $cfg.lat = $r0.latitude; $cfg.lon = $r0.longitude; $cfg.city = $r0.name; $cfg['geoCity'] = $r0.name
            Save-Cfg
        }
        else { Log "geocode: не знайдено '$($cfg.city)'" }
    }
    catch { Log "geocode fail: $($_.Exception.Message)" }
}

# ---------- Win32 ----------
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class DW {
  [DllImport("user32.dll")] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t);
  [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint t, out IntPtr r);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr SetParent(IntPtr c, IntPtr p);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern int SetWindowLong(IntPtr h, int i, int v);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint f);
  [DllImport("kernel32.dll")] public static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
  [StructLayout(LayoutKind.Sequential)] public struct MEM { public uint len; public uint load; public ulong totPhys, availPhys, totPage, availPage, totVirt, availVirt, availExt; }
  [DllImport("kernel32.dll")] public static extern bool GlobalMemoryStatusEx(ref MEM m);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, System.Text.StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  // чи є під вікном хоч одне видиме чуже вікно, крім робочого столу (тоді його треба опустити на дно; інакше SetWindowPos лише змушує перемалювати вікно - видно як блимання)
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  public static bool HasVisibleBelow(IntPtr h) {
    uint me; GetWindowThreadProcessId(h, out me);
    var sb = new System.Text.StringBuilder(64);
    for (IntPtr n = GetWindow(h, 2); n != IntPtr.Zero; n = GetWindow(n, 2)) {
      if (!IsWindowVisible(n)) continue;
      uint p; GetWindowThreadProcessId(n, out p); if (p == me) continue;          // власні вікна (дублікати)
      sb.Length = 0; GetClassName(n, sb, 64); string c = sb.ToString();
      if (c == "WorkerW" || c == "Progman") continue;                              // сам робочий стіл
      return true;
    }
    return false;
  }
  public static bool DesktopShown() {
    var sb = new System.Text.StringBuilder(64); GetClassName(GetForegroundWindow(), sb, 64);
    string c = sb.ToString(); return c == "WorkerW" || c == "Progman";
  }
  public static IntPtr FindWorkerW() {
    IntPtr prog = FindWindow("Progman", null); IntPtr r;
    SendMessageTimeout(prog, 0x052C, IntPtr.Zero, IntPtr.Zero, 0, 1000, out r);
    IntPtr worker = IntPtr.Zero;
    EnumWindows((h, l) => {
      if (FindWindowEx(h, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero)
        worker = FindWindowEx(IntPtr.Zero, h, "WorkerW", null);
      return true; }, IntPtr.Zero);
    return worker;
  }
}
'@

# безпечне вилучення зовнішніх дисків, які Windows бачить як фіксовані (USB SSD/HDD): оболонка для них не має команди Eject
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class PnpEject {
  [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)] static extern int CM_Locate_DevNodeW(out uint dev, string id, uint flags);
  [DllImport("cfgmgr32.dll")] static extern int CM_Get_Parent(out uint parent, uint dev, uint flags);
  [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)] static extern int CM_Get_DevNode_Registry_PropertyW(uint dev, uint prop, out uint regType, out uint buf, ref uint len, uint flags);
  [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)] static extern int CM_Request_Device_EjectW(uint dev, out int vetoType, StringBuilder vetoName, int len, uint flags);
  // повертає "" при успіху, інакше опис перешкоди
  public static string Eject(string pnpId) {
    uint dev;
    if (CM_Locate_DevNodeW(out dev, pnpId, 0) != 0) return "пристрій не знайдено";
    for (int i = 0; i < 8; i++) {
      uint t, caps = 0, len = 4;
      if (CM_Get_DevNode_Registry_PropertyW(dev, 0x10, out t, out caps, ref len, 0) == 0 && (caps & 0x4) != 0) {
        int vt; var sb = new StringBuilder(260);
        int r = CM_Request_Device_EjectW(dev, out vt, sb, 260, 0);
        if (r == 0) return "";
        return sb.Length > 0 ? ("зайнятий: " + sb.ToString()) : ("відмова, код " + r);
      }
      uint par; if (CM_Get_Parent(out par, dev, 0) != 0) break; dev = par;
    }
    return "для цього диска немає безпечного вилучення";
  }
}
'@
function Invoke-SafeEject([string]$root) {
    $letter = $root.Substring(0, 2)
    $ld = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$letter'"
    if ($ld.DriveType -eq 2) { (New-Object -ComObject Shell.Application).Namespace(17).ParseName($root).InvokeVerb('Eject'); return '' }
    $dk = Get-CimInstance -Query "ASSOCIATORS OF {Win32_LogicalDisk.DeviceID='$letter'} WHERE AssocClass=Win32_LogicalDiskToPartition" | ForEach-Object { Get-CimInstance -Query "ASSOCIATORS OF {Win32_DiskPartition.DeviceID='$($_.DeviceID)'} WHERE AssocClass=Win32_DiskDriveToDiskPartition" } | Select-Object -First 1
    if (-not $dk) { return 'не знайдено фізичний диск' }
    [PnpEject]::Eject([string]$dk.PNPDeviceID)
}

# ---------- допоміжні ----------
$uk = [System.Globalization.CultureInfo]::GetCultureInfo('uk-UA')
# пензлі кешуються й заморожуються: на кожне оновлення не створюються нові об'єкти, а WPF малює заморожені швидше
$script:brCache = @{}
function Br([string]$hex) { $b = $script:brCache[$hex]; if (-not $b) { $b = [SolidColorBrush]::new([Color][ColorConverter]::ConvertFromString($hex)); $b.Freeze(); $script:brCache[$hex] = $b }; $b }
function Cap([string]$s) { if ($s.Length) { $s.Substring(0, 1).ToUpper($uk) + $s.Substring(1) } else { $s } }
function TB($text, $size = 11, $weight = 'Normal', $hex = $null, $align = 'Left') {
    $t = [TextBlock]::new(); $t.Text = $text; $t.FontSize = $size
    $t.FontWeight = [FontWeights]::$weight; $t.HorizontalAlignment = [HorizontalAlignment]::$align
    if ($hex) { $t.Foreground = Br $hex }
    $t
}

# ---------- вікно ----------
$xaml = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
        xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
        WindowStyle="None" AllowsTransparency="True" Background="Transparent"
        ShowInTaskbar="False" ResizeMode="NoResize" ShowActivated="False" Topmost="False"
        SizeToContent="Height" Width="150" UseLayoutRounding="True">
 <Window.Resources>
  <Style TargetType="TextBlock">
   <Setter Property="Foreground" Value="#F2F5F8"/>
   <Setter Property="FontFamily" Value="Segoe UI"/>
  </Style>
  <Style x:Key="Card" TargetType="Border">
   <Setter Property="Background" Value="#C0121C27"/>
   <Setter Property="CornerRadius" Value="10"/>
   <Setter Property="Margin" Value="0,0,0,8"/>
   <Setter Property="Padding" Value="8,6"/>
   <Setter Property="BorderBrush" Value="#30FFFFFF"/>
   <Setter Property="BorderThickness" Value="1"/>
  </Style>
 </Window.Resources>
 <StackPanel x:Name="RootPanel" Orientation="Horizontal">
  <StackPanel x:Name="Stack2" VerticalAlignment="Top"/>
  <WrapPanel x:Name="Stack" VerticalAlignment="Top">
  <Border Style="{StaticResource Card}" Padding="0,6" x:Name="ClockCard">
   <Canvas x:Name="ClockCanvas" Width="120" Height="120" HorizontalAlignment="Center"/>
  </Border>

  <Border Style="{StaticResource Card}" x:Name="WxCard">
   <Grid x:Name="WxGrid">
    <Grid.ColumnDefinitions><ColumnDefinition Width="*"/><ColumnDefinition x:Name="WxCol2" Width="0"/></Grid.ColumnDefinitions>
    <Grid.RowDefinitions><RowDefinition Height="Auto"/><RowDefinition Height="Auto"/></Grid.RowDefinitions>
    <Border x:Name="WxVSep" Grid.Column="1" Width="1" Background="#30FFFFFF" HorizontalAlignment="Left" Visibility="Collapsed" Margin="0,2,0,2"/>
    <StackPanel x:Name="WxMain">
    <Grid>
     <Grid.ColumnDefinitions><ColumnDefinition Width="Auto"/><ColumnDefinition/></Grid.ColumnDefinitions>
     <StackPanel VerticalAlignment="Center" HorizontalAlignment="Left">
      <TextBlock x:Name="WxIcon" FontFamily="Segoe UI Symbol" FontSize="34" HorizontalAlignment="Left" Margin="2,0,0,0"/>
      <TextBlock x:Name="WxDesc" FontSize="10.5" TextAlignment="Left" TextWrapping="Wrap" MaxWidth="76" HorizontalAlignment="Left" Margin="0,-2,0,0"/>
     </StackPanel>
     <StackPanel Grid.Column="1" HorizontalAlignment="Right" VerticalAlignment="Center">
      <TextBlock x:Name="WxTemp" FontSize="24" FontWeight="Light" HorizontalAlignment="Right"/>
      <TextBlock x:Name="WxRange" FontSize="10.5" Opacity=".8" HorizontalAlignment="Right"/>
      <TextBlock x:Name="WxCity" FontSize="11" FontWeight="SemiBold" HorizontalAlignment="Right"/>
     </StackPanel>
    </Grid>
    <TextBlock x:Name="WxDetails" FontSize="10" Opacity=".8" TextWrapping="Wrap" Margin="0,2,0,3"/>
    <Grid>
     <Grid.ColumnDefinitions><ColumnDefinition/><ColumnDefinition/></Grid.ColumnDefinitions>
     <TextBlock x:Name="WxRise" FontSize="10" Foreground="#FFC845"/>
     <TextBlock x:Name="WxSet" Grid.Column="1" FontSize="10" Foreground="#FF9A6A" HorizontalAlignment="Right"/>
    </Grid>
    </StackPanel>
    <StackPanel x:Name="WxFc" Grid.Row="1">
     <Rectangle x:Name="WxHSep" Height="1" Fill="#30FFFFFF" Margin="0,4,0,3"/>
     <StackPanel x:Name="WxForecast"/>
    </StackPanel>
   </Grid>
  </Border>

  <Border Style="{StaticResource Card}" Padding="6,4" x:Name="CalCard" Background="#C0121C27">
   <StackPanel>
    <Grid Margin="0,0,0,2">
     <Grid.ColumnDefinitions><ColumnDefinition Width="24"/><ColumnDefinition/><ColumnDefinition Width="24"/></Grid.ColumnDefinitions>
     <TextBlock x:Name="CalPrev" Text="‹" FontSize="17" FontWeight="Bold" TextAlignment="Center" Background="Transparent" Foreground="#7FB4E8" Cursor="Hand" ToolTip="Попередній місяць (Shift: рік)" Margin="0,-4,0,-2"/>
     <TextBlock x:Name="CalHead" Grid.Column="1" FontSize="11" FontWeight="SemiBold" TextAlignment="Center" Background="Transparent" VerticalAlignment="Center" Cursor="Hand" ToolTip="Повернутись до сьогодні"/>
     <TextBlock x:Name="CalNext" Grid.Column="2" Text="›" FontSize="17" FontWeight="Bold" TextAlignment="Center" Background="Transparent" Foreground="#7FB4E8" Cursor="Hand" ToolTip="Наступний місяць (Shift: рік)" Margin="0,-4,0,-2"/>
    </Grid>
    <UniformGrid x:Name="CalGrid" Rows="7" Columns="7"/>
   </StackPanel>
  </Border>

  <Grid Margin="0,0,0,8" x:Name="DateCard">
   <Grid.RowDefinitions><RowDefinition Height="Auto"/><RowDefinition/></Grid.RowDefinitions>
   <Border Background="#F4F7FA" CornerRadius="10,10,0,0" Padding="0,4">
    <TextBlock x:Name="DayName" Foreground="#C0392B" FontSize="13" FontWeight="SemiBold" HorizontalAlignment="Center"/>
   </Border>
   <Border Grid.Row="1" CornerRadius="0,0,10,10" Padding="0,0,0,5">
    <Border.Background>
     <LinearGradientBrush StartPoint="0,0" EndPoint="0,1">
      <GradientStop Color="#3C97EA" Offset="0"/><GradientStop Color="#1F6BC0" Offset="1"/>
     </LinearGradientBrush>
    </Border.Background>
    <StackPanel>
     <TextBlock x:Name="DayNum" FontSize="50" FontWeight="Light" HorizontalAlignment="Center" Margin="0,-2,0,-4"/>
     <TextBlock x:Name="MonthYear" FontSize="11" HorizontalAlignment="Center"/>
     <Rectangle x:Name="EvSep" Height="1" Fill="#40FFFFFF" Margin="10,5,10,3"/>
     <StackPanel x:Name="EventList" Margin="8,0,8,0"/>
    </StackPanel>
   </Border>
  </Grid>

  <Border Style="{StaticResource Card}" x:Name="BatCard">
   <Grid>
    <Grid.ColumnDefinitions><ColumnDefinition Width="Auto"/><ColumnDefinition/></Grid.ColumnDefinitions>
    <Grid.RowDefinitions><RowDefinition Height="Auto"/><RowDefinition Height="Auto"/></Grid.RowDefinitions>
    <Grid Width="40" Height="22" VerticalAlignment="Center">
     <Border BorderBrush="#E6EDF3" BorderThickness="1.5" CornerRadius="3" Margin="0,0,3,0"/>
     <Border Width="3" Height="9" Background="#E6EDF3" HorizontalAlignment="Right" CornerRadius="0,2,2,0"/>
     <Grid Margin="3,3,6,3"><Border x:Name="BatFill" Background="#47C97A" CornerRadius="1.5" HorizontalAlignment="Left" Width="20"/></Grid>
     <Path x:Name="BatBolt" Data="M 7,0 L 0,9 L 4.5,9 L 3,16 L 11,6 L 6.5,6 L 9,0 Z" Fill="#FFFFFF" Stroke="#1B2733" StrokeThickness="0.8" StrokeLineJoin="Round" Stretch="Fill" Width="9" Height="16" HorizontalAlignment="Center" VerticalAlignment="Center" Margin="0,0,3,0" Visibility="Collapsed"/>
    </Grid>
    <StackPanel Grid.Column="1" HorizontalAlignment="Right">
     <TextBlock x:Name="BatPct" FontSize="22" FontWeight="Light" HorizontalAlignment="Right"/>
     <TextBlock x:Name="BatText" FontSize="10" Opacity=".8" HorizontalAlignment="Right"/>
    </StackPanel>
    <TextBlock x:Name="BatInfo" Grid.Row="1" Grid.ColumnSpan="2" FontSize="10" Opacity=".85" Margin="0,6,0,0" Visibility="Collapsed"/>
   </Grid>
  </Border>

  <Border Style="{StaticResource Card}" Padding="0,6,0,4" x:Name="LightCard">
   <StackPanel>
    <Grid Width="120" Height="120" HorizontalAlignment="Center">
     <Canvas x:Name="LightRing" Width="120" Height="120"/>
     <StackPanel VerticalAlignment="Center" HorizontalAlignment="Center" Margin="0,-2,0,0">
      <TextBlock x:Name="LightIcon" Text="&#x1F4A1;" FontFamily="Segoe UI Emoji" FontSize="24" Foreground="#8A97A6" HorizontalAlignment="Center" Visibility="Collapsed"/>
      <TextBlock x:Name="LightState" FontSize="9" FontWeight="SemiBold" Text="Світло…" TextAlignment="Center" TextWrapping="Wrap" MaxWidth="70" HorizontalAlignment="Center"/>
      <TextBlock x:Name="LightBig" FontSize="15" FontWeight="SemiBold" TextAlignment="Center" TextWrapping="Wrap" MaxWidth="72" HorizontalAlignment="Center" Margin="0,1,0,0"/>
      <TextBlock x:Name="LightNext" TextWrapping="Wrap" MaxWidth="76" FontSize="8.5" Opacity=".85" TextAlignment="Center" HorizontalAlignment="Center"/>
     </StackPanel>
    </Grid>
    <TextBlock x:Name="LightInfo" FontSize="9.5" Opacity=".7" Margin="6,2,6,0" TextAlignment="Center" TextWrapping="Wrap"/>
   </StackPanel>
  </Border>

  <Border Style="{StaticResource Card}" Padding="2,6,2,4" x:Name="GaugesCard">
   <UniformGrid x:Name="Gauges" Columns="2"/>
  </Border>

  <Border Style="{StaticResource Card}" x:Name="DrivesCard">
   <StackPanel>
    <UniformGrid x:Name="Drives" Columns="1"/>
   </StackPanel>
  </Border>
  </WrapPanel>
 </StackPanel>
</Window>
'@
$win = [System.Windows.Markup.XamlReader]::Parse($xaml)
$isH = ([string]$cfg.layout -like 'h*')
$win.Opacity = [double]$cfg.opacity
$Stack = $win.FindName('Stack')
$cols = if ($isH) { if ([int]$cfg.columns -gt 0) { [int]$cfg.columns } else { $Stack.Children.Count + 2 } } else { 1 }
foreach ($c in $Stack.Children) { $c.Width = [double]$cfg.width; $c.Margin = [Thickness]::new(0, 0, 8, 6) }
$win.Width = $cols * ([double]$cfg.width + 8)
foreach ($n in 'Stack', 'ClockCanvas', 'WxCard', 'WxGrid', 'WxMain', 'WxCol2', 'WxVSep', 'WxFc', 'WxHSep', 'WxRise', 'WxSet', 'WxIcon', 'WxTemp', 'WxRange', 'WxCity', 'WxDesc', 'WxDetails', 'WxForecast',
    'CalHead', 'CalGrid', 'CalCard', 'CalPrev', 'CalNext', 'DayName', 'DayNum', 'MonthYear', 'BatCard', 'BatInfo', 'BatBolt', 'EventList', 'EvSep', 'DrivesCard', 'DiskAct', 'DiskRead', 'DiskWrite', 'DiskCanvas', 'BatFill', 'BatPct', 'BatText', 'Gauges', 'Drives', 'ClockCard', 'DateCard', 'GaugesCard', 'LightCard', 'LightIcon', 'LightState', 'LightNext', 'LightRing', 'LightInfo', 'LightBig', 'RootPanel', 'Stack2') {
    Set-Variable -Name $n -Value $win.FindName($n) -Scope Script
}
# горизонтальний режим: два ряди - основні картки (праворуч у вертикальному режимі) зверху, додаткові (ліва колонка) знизу
if ($isH) {
    $RootPanel.Orientation = 'Vertical'; $RootPanel.Children.Clear()
    $w2 = [WrapPanel]::new(); $w2.VerticalAlignment = 'Top'
    [void]$RootPanel.Children.Add($Stack); [void]$RootPanel.Children.Add($w2)
    Set-Variable -Name Stack2 -Value $w2 -Scope Script
}
# "лампочка на панелі": рамка картки червона (2) / жовта (1) / звичайна (0). Товщина 2 px, відступ зменшується на 1, тож розмір картки не міняється
$script:warnOrig = @{}; $script:warnLvl = @{}; $script:warnWant = @{}
function Set-CardWarn($card, [int]$lvl) {
    if (-not $card) { return }
    if ($card -isnot [Border]) { return }
    $script:warnWant[$card] = $lvl
    if ($script:editMode -and $lvl -eq 0) { $lvl = 3 }   # 3 = синя рамка режиму редагування
    if (-not $script:warnOrig.ContainsKey($card)) { $script:warnOrig[$card] = $card.Padding; $script:warnLvl[$card] = 0 }
    if ($script:warnLvl[$card] -eq $lvl) { return }
    $script:warnLvl[$card] = $lvl
    $o = $script:warnOrig[$card]
    if ($lvl -le 0) { $card.ClearValue([Border]::BorderBrushProperty); $card.BorderThickness = [Thickness]::new(1); $card.Padding = $o; return }
    $card.BorderBrush = Br $(if ($lvl -ge 3) { '#4DA3FF' } elseif ($lvl -eq 2) { '#FF5A4D' } else { '#FFB547' })
    $card.BorderThickness = [Thickness]::new(2)
    $card.Padding = [Thickness]::new([Math]::Max(0, $o.Left - 1), [Math]::Max(0, $o.Top - 1), [Math]::Max(0, $o.Right - 1), [Math]::Max(0, $o.Bottom - 1))
}
function Get-BatWarn([int]$pct, [bool]$charging) { if ($charging) { return 0 }; if ($pct -le [int]$cfg.batLow) { return 2 }; if ($pct -le [int]$cfg.batLow * 1.5) { return 1 }; 0 }
. (Join-Path $root 'ExtraWidgets.ps1')
$script:cardMap = [ordered]@{ clock = @('Годинник', $ClockCard); light = @('Наявність світла', $LightCard); weather = @('Погода', $WxCard); calendar = @('Календар', $CalCard); date = @('Дата й події', $DateCard)
    battery = @('Батарея', $BatCard); gauges = @('Процесор і RAM', $GaugesCard); drives = @('Диски', $DrivesCard) }
foreach ($k in $script:extraCards.Keys) { $script:cardMap[$k] = @($script:extraCards[$k][0], $script:extraCards[$k][1]) }
foreach ($k in $script:cardMap.Keys) { if (-not (Test-Show $k)) { $script:cardMap[$k][1].Visibility = 'Collapsed' } }
# порядок і колонки: у config.json ключ "placement": {"right": [...], "left": [...]} (картки зверху вниз у кожній колонці;
# у горизонтальному режимі right = верхній ряд, left = нижній). Старі ключі order/side читаються й переписуються в placement.
$script:order = [System.Collections.ArrayList]::new(); $script:sideMap = @{}
$pl = $cfg['placement']
if ($pl) {
    foreach ($sd in 'right', 'left') { foreach ($k in @($pl.$sd)) { if ($k -and $script:cardMap.Contains([string]$k) -and -not $script:order.Contains([string]$k)) { [void]$script:order.Add([string]$k); $script:sideMap[[string]$k] = $sd } } }
}
else {
    foreach ($k in @($cfg['order'])) { if ($k -and $script:cardMap.Contains([string]$k) -and -not $script:order.Contains([string]$k)) { [void]$script:order.Add([string]$k) } }
    $oldSide = $cfg['side']; if ($oldSide) { foreach ($k in $script:cardMap.Keys) { $v = [string]$oldSide.$k; if ($v -eq 'left' -or $v -eq 'right') { $script:sideMap[$k] = $v } } }
}
foreach ($k in $script:cardMap.Keys) { if (-not $script:order.Contains($k)) { [void]$script:order.Add($k) } }
function Get-CardCol([string]$k) {
    $v = [string]$script:sideMap[$k]
    if ($v -eq 'left') { return 'c2' }
    if ($v -eq 'right') { return 'c1' }
    if ($script:extraCards.Contains($k)) { 'c2' } else { 'c1' }
}
# записати порядок і колонки в config.json (після змін з меню й при старті)
function Save-Placement {
    $r = [System.Collections.ArrayList]::new(); $l = [System.Collections.ArrayList]::new()
    foreach ($k in $script:order) { if ((Get-CardCol $k) -eq 'c2') { [void]$l.Add($k) } else { [void]$r.Add($k) } }
    $cfg['placement'] = [ordered]@{ right = @($r); left = @($l) }
    $cfg.Remove('order'); $cfg.Remove('side'); Save-Cfg
}
Save-Placement
function Set-CardOrder {
    foreach ($k in $script:order) {
        $c = $script:cardMap[$k][1]; $tgt = $(if ((Get-CardCol $k) -eq 'c2') { $Stack2 } else { $Stack })
        if ($c.Parent) { $c.Parent.Children.Remove($c) }
        [void]$tgt.Children.Add($c)
    }
}
function Get-WinWidth {
    $n = $cols
    if (-not $isH) { foreach ($k in $script:cardMap.Keys) { if ((Get-CardCol $k) -eq 'c2' -and $script:cardMap[$k][1].Visibility -eq 'Visible') { $n++; break } } }
    $n * ([double]$cfg.width + 8)
}
Set-CardOrder
$Stack.Width = $cols * ([double]$cfg.width + 8)   # у горизонтальній панелі WrapPanel інакше отримав би нескінченну ширину
$win.Width = Get-WinWidth
# у горизонтальному режимі картки рівні за висотою: вміст вузьких центруємо
$ClockCanvas.VerticalAlignment = 'Center'; $BatCard.Child.VerticalAlignment = 'Center'; $Gauges.VerticalAlignment = 'Center'; $DayNum.Parent.VerticalAlignment = 'Center'
if ($isH) {
    # широкі картки: погода (поточна + прогноз збоку) і диски (у дві колонки)
    $wide = 2 * [double]$cfg.width + 8
    $WxCard.Width = $wide
    $WxCol2.Width = [GridLength]::new(1, 'Star'); [Grid]::SetRow($WxFc, 0); [Grid]::SetColumn($WxFc, 1)
    $WxFc.Margin = '10,0,0,0'; $WxHSep.Visibility = 'Collapsed'; $WxVSep.Visibility = 'Visible'
    $WxMain.Margin = '0,0,10,0'
    $ClockCanvas.LayoutTransform = [ScaleTransform]::new(1.12, 1.12)
    $DayNum.FontSize = 38; $DayNum.Margin = '0,0,0,0'
    # ширина ряду = більший з двох рядів у «одиницях» картки (широкі - по дві); решта переноситься
    if ([int]$cfg.columns -le 0) {
        $uMax = 1
        foreach ($pn in $Stack, $Stack2) { $u = 0; foreach ($c in $pn.Children) { if ($c.Visibility -eq 'Visible') { $u += $(if ($c.Width -gt [double]$cfg.width + 1) { 2 } else { 1 }) } }; if ($u -gt $uMax) { $uMax = $u } }
        $cols = $uMax
    }
    $Stack.Width = $cols * ([double]$cfg.width + 8); $Stack2.Width = $Stack.Width; $win.Width = Get-WinWidth
}

# ---------- годинник ----------
$faceDark = '#1B2733'
$face = [Ellipse]::new(); $face.Width = 116; $face.Height = 116
$face.Fill = Br '#F2F6FA'; $face.Stroke = Br '#7F95A8'; $face.StrokeThickness = 2
[Canvas]::SetLeft($face, 2); [Canvas]::SetTop($face, 2); $ClockCanvas.Children.Add($face) | Out-Null
for ($i = 0; $i -lt 60; $i++) {
    $a = $i * 6 * [Math]::PI / 180; $big = ($i % 5 -eq 0)
    $r1 = if ($big) { 49 } else { 52 }
    $l = [Line]::new()
    $l.X1 = 60 + 55 * [Math]::Sin($a); $l.Y1 = 60 - 55 * [Math]::Cos($a)
    $l.X2 = 60 + $r1 * [Math]::Sin($a); $l.Y2 = 60 - $r1 * [Math]::Cos($a)
    $l.Stroke = Br $faceDark; $l.StrokeThickness = $(if ($big) { 1.6 } else { 0.7 })
    $ClockCanvas.Children.Add($l) | Out-Null
}
for ($h = 1; $h -le 12; $h++) {
    $a = $h * 30 * [Math]::PI / 180
    $t = TB "$h" 11 'SemiBold' $faceDark 'Center'
    $t.Foreground = Br $faceDark; $t.Width = 18; $t.TextAlignment = 'Center'
    [Canvas]::SetLeft($t, 60 + 39 * [Math]::Sin($a) - 9); [Canvas]::SetTop($t, 60 - 39 * [Math]::Cos($a) - 9)
    $ClockCanvas.Children.Add($t) | Out-Null
}
function New-Hand($len, $thick, $hex) {
    $l = [Line]::new(); $l.X1 = 60; $l.Y1 = 60 + $len * 0.18; $l.X2 = 60; $l.Y2 = 60 - $len
    $l.Stroke = Br $hex; $l.StrokeThickness = $thick; $l.StrokeStartLineCap = 'Round'; $l.StrokeEndLineCap = 'Round'
    $rot = [RotateTransform]::new(0, 60, 60); $l.RenderTransform = $rot
    $ClockCanvas.Children.Add($l) | Out-Null
    $rot
}
$rotH = New-Hand 28 3.6 $faceDark
$rotM = New-Hand 40 2.6 $faceDark
$rotS = New-Hand 44 1.2 '#E5402D'
$dot = [Ellipse]::new(); $dot.Width = 7; $dot.Height = 7; $dot.Fill = Br '#E5402D'
[Canvas]::SetLeft($dot, 56.5); [Canvas]::SetTop($dot, 56.5); $ClockCanvas.Children.Add($dot) | Out-Null

# ---------- календар ----------
$script:calDay = $null
$script:calOffset = 0; $script:calTouched = Get-Date
function Update-Calendar {
    $now = Get-Date
    $script:calDay = $now.Date
    $view = (Get-Date -Day 1).Date.AddMonths($script:calOffset)
    $CalHead.Text = (Cap $uk.DateTimeFormat.GetMonthName($view.Month)) + ' ' + $view.Year
    $CalGrid.Children.Clear()
    foreach ($d in 'Пн', 'Вт', 'Ср', 'Чт', 'Пт', 'Сб', 'Нд') {
        $t = TB $d 9 'SemiBold' '#7FB4E8' 'Center'; $t.Margin = $(if ($isH) { '0' } else { '0,0,0,1' }); $CalGrid.Children.Add($t) | Out-Null
    }
    $first = $view
    $start = $first.Date.AddDays( - ((([int]$first.DayOfWeek) + 6) % 7))
    for ($i = 0; $i -lt 42; $i++) {
        $d = $start.AddDays($i)
        $inMonth = $d.Month -eq $view.Month
        $isToday = $d.Date -eq $now.Date
        $hex = if ($isToday) { '#FFFFFF' } elseif (-not $inMonth) { '#5D6C7A' } elseif ($d.DayOfWeek -in 'Saturday', 'Sunday') { '#FF8A7A' } else { '#E6EDF3' }
        $t = TB "$($d.Day)" $(if ($isH) { 9.5 } else { 10 }) $(if ($isToday) { 'Bold' } else { 'Normal' }) $hex 'Center'
        $t.VerticalAlignment = 'Center'
        $b = [Border]::new(); $b.Child = $t; $b.CornerRadius = 4; $b.Margin = $(if ($isH) { '1,0' } else { '1' }); $b.Padding = $(if ($isH) { '0' } else { '0,1' })
        if ($isToday) { $b.Background = Br '#2B7FD8' }
        $CalGrid.Children.Add($b) | Out-Null
    }
    $DayName.Text = $uk.DateTimeFormat.GetDayName($now.DayOfWeek)
    $DayNum.Text = "$($now.Day)"
    $MonthYear.Text = (Cap $uk.DateTimeFormat.GetMonthName($now.Month)) + ' ' + $now.Year
}

function Move-Calendar([int]$months) {
    $script:calOffset += $months; $script:calTouched = Get-Date; Update-Calendar
}
function Get-Step { if ([System.Windows.Input.Keyboard]::Modifiers -band [System.Windows.Input.ModifierKeys]::Shift) { 12 } else { 1 } }
$CalPrev.Add_PreviewMouseLeftButtonDown({ param($s, $e) $e.Handled = $true; Move-Calendar (-(Get-Step)) })
$CalNext.Add_PreviewMouseLeftButtonDown({ param($s, $e) $e.Handled = $true; Move-Calendar (Get-Step) })
$CalHead.Add_PreviewMouseLeftButtonDown({ param($s, $e) $e.Handled = $true; $script:calOffset = 0; Update-Calendar })
$CalCard.Add_MouseWheel({ param($s, $e) $e.Handled = $true; Move-Calendar $(if ($e.Delta -gt 0) { -(Get-Step) } else { Get-Step }) })

# ---------- погода ----------
function Get-WxInfo([int]$code, [int]$isDay = 1) {
    switch ($code) {
        0 { if ($isDay) { return @{g = [string][char]0x2600; c = '#FFC845'; t = 'ясно' } } else { return @{g = [string][char]0x263E; c = '#CFE0F5'; t = 'ясно' } } }
        1 { return @{g = [string][char]0x2600; c = '#FFC845'; t = 'переважно ясно' } }
        2 { return @{g = [string][char]0x26C5; c = '#C9D6E3'; t = 'мінлива хмарність' } }
        3 { return @{g = [string][char]0x2601; c = '#AFC0D0'; t = 'хмарно' } }
        { $_ -in 45, 48 } { return @{g = [string][char]0x2261; c = '#B8C4CF'; t = 'туман' } }
        { $_ -in 51, 53, 55, 56, 57 } { return @{g = [string][char]0x2602; c = '#7EC3FF'; t = 'мряка' } }
        { $_ -in 61, 63, 65, 66, 67 } { return @{g = [string][char]0x2614; c = '#5AAEFF'; t = 'дощ' } }
        { $_ -in 71, 73, 75, 77 } { return @{g = [string][char]0x2744; c = '#E8F4FF'; t = 'сніг' } }
        { $_ -in 80, 81, 82 } { return @{g = [string][char]0x2614; c = '#3E9BFF'; t = 'злива' } }
        { $_ -in 85, 86 } { return @{g = [string][char]0x2744; c = '#E8F4FF'; t = 'снігопад' } }
        { $_ -ge 95 } { return @{g = [string][char]0x26A1; c = '#FFD23F'; t = 'гроза' } }
        default { return @{g = '?'; c = '#FFFFFF'; t = '' } }
    }
}
function Get-Compass([double]$deg) {
    $n = 'Пн', 'ПнСх', 'Сх', 'ПдСх', 'Пд', 'ПдЗх', 'Зх', 'ПнЗх'
    $n[[int]([Math]::Round($deg / 45)) % 8]
}
function Show-Weather($j) {
    $cur = $j.current; $dly = $j.daily; $script:wxDaily = $dly
    if (Get-Command Update-Moon -ErrorAction SilentlyContinue) { Update-Moon }
    $info = Get-WxInfo $cur.weather_code $cur.is_day
    $WxIcon.Text = $info.g; $WxIcon.Foreground = Br $info.c
    $WxTemp.Text = "{0}°C" -f [int][Math]::Round($cur.temperature_2m)
    $WxRange.Text = "{0}° / {1}°" -f [int][Math]::Round($dly.temperature_2m_max[0]), [int][Math]::Round($dly.temperature_2m_min[0])
    $WxCity.Text = $cfg.city
    $WxDesc.Text = Cap $info.t
    $WxDetails.Text = "Відчувається {0}°`nВологість {1}%`nВітер {2} км/год {3}" -f [int][Math]::Round($cur.apparent_temperature), [int]$cur.relative_humidity_2m, [int][Math]::Round($cur.wind_speed_10m), (Get-Compass $cur.wind_direction_10m)
    if ($dly.sunrise) {
        $inv = [System.Globalization.CultureInfo]::InvariantCulture
        $WxRise.Text = 'Схід ' + $dly.sunrise[0].Substring(11, 5); $WxSet.Text = 'Захід ' + $dly.sunset[0].Substring(11, 5)
        $span = [datetime]::Parse($dly.sunset[0], $inv) - [datetime]::Parse($dly.sunrise[0], $inv)
        $WxRise.ToolTip = $WxSet.ToolTip = ('Тривалість дня: {0} год {1:00} хв' -f [int][Math]::Floor($span.TotalHours), $span.Minutes)
    }
    $WxForecast.Children.Clear()
    $maxD = [Math]::Min($(if ($isH) { 5 } else { 3 }), $dly.time.Count - 1)
    for ($i = 1; $i -le $maxD; $i++) {
        $d = [datetime]::Parse($dly.time[$i], [System.Globalization.CultureInfo]::InvariantCulture)
        $fi = Get-WxInfo $dly.weather_code[$i]
        $g = [Grid]::new()
        foreach ($w in @(@(1, 'Star'), @(22, 'Pixel'), @(56, 'Pixel'))) {
            $cd = [ColumnDefinition]::new(); $cd.Width = [GridLength]::new($w[0], [GridUnitType]::($w[1])); $g.ColumnDefinitions.Add($cd)
        }
        $n = TB $uk.DateTimeFormat.GetDayName($d.DayOfWeek) 10.5; $n.VerticalAlignment = 'Center'
        $ic = TB $fi.g 14 'Normal' $fi.c 'Center'; $ic.FontFamily = 'Segoe UI Symbol'
        $r = TB ("{0}° / {1}°" -f [int][Math]::Round($dly.temperature_2m_max[$i]), [int][Math]::Round($dly.temperature_2m_min[$i])) 10 'Normal' $null 'Right'
        $r.VerticalAlignment = 'Center'
        [Grid]::SetColumn($ic, 1); [Grid]::SetColumn($r, 2)
        $g.Children.Add($n) | Out-Null; $g.Children.Add($ic) | Out-Null; $g.Children.Add($r) | Out-Null
        $WxForecast.Children.Add($g) | Out-Null
    }
}
function Update-Weather {
    $url = "https://api.open-meteo.com/v1/forecast?latitude=$($cfg.lat)&longitude=$($cfg.lon)&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m,wind_direction_10m,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,sunrise,sunset&timezone=auto&forecast_days=6"
    try {
        $j = Invoke-RestMethod $url -TimeoutSec 8
        $j | ConvertTo-Json -Depth 8 | Set-Content $wxCache -Encoding utf8
        Show-Weather $j
        $script:wxNext = (Get-Date).AddMinutes([double]$cfg.weatherMinutes)
        Log 'weather ok'
    }
    catch {
        Log "weather fail: $($_.Exception.Message)"
        $script:wxNext = (Get-Date).AddMinutes(2)
    }
}

# ---------- датчики ----------
function New-Gauge([string]$label) {
    $sp = [StackPanel]::new(); $sp.HorizontalAlignment = 'Center'
    $cv = [Canvas]::new(); $cv.Width = 60; $cv.Height = 56
    $track = [Path]::new(); $track.Stroke = Br '#33FFFFFF'; $track.StrokeThickness = 6; $track.StrokeStartLineCap = 'Round'; $track.StrokeEndLineCap = 'Round'
    $val = [Path]::new(); $val.StrokeThickness = 6; $val.StrokeStartLineCap = 'Round'; $val.StrokeEndLineCap = 'Round'
    $txt = TB '0%' 12 'SemiBold' $null 'Center'; $txt.Width = 60; $txt.TextAlignment = 'Center'
    [Canvas]::SetTop($txt, 19)
    $cv.Children.Add($track) | Out-Null; $cv.Children.Add($val) | Out-Null; $cv.Children.Add($txt) | Out-Null
    $sp.Children.Add($cv) | Out-Null
    $sp.Children.Add((TB $label 10 'Normal' '#9FB2C4' 'Center')) | Out-Null
    $Gauges.Children.Add($sp) | Out-Null
    $g = @{ track = $track; val = $val; txt = $txt }
    Set-Arc $track 30 30 24 1.0
    $g
}
function Set-Arc($path, [double]$cx, [double]$cy, [double]$r, [double]$frac) {
    $frac = [Math]::Max(0.002, [Math]::Min(0.999, $frac))
    $sweep = 270 * $frac
    $a0 = 135 * [Math]::PI / 180; $a1 = (135 + $sweep) * [Math]::PI / 180
    $fig = [PathFigure]::new()
    $fig.StartPoint = [Point]::new($cx + $r * [Math]::Cos($a0), $cy + $r * [Math]::Sin($a0))
    $seg = [ArcSegment]::new([Point]::new($cx + $r * [Math]::Cos($a1), $cy + $r * [Math]::Sin($a1)), [Size]::new($r, $r), 0, ($sweep -gt 180), [SweepDirection]::Clockwise, $true)
    $fig.Segments.Add($seg)
    $geo = [PathGeometry]::new(); $geo.Figures.Add($fig); $path.Data = $geo
}
function Set-Gauge($g, [double]$pct) {
    Set-Arc $g.val 30 30 24 ($pct / 100)
    $g.val.Stroke = Br $(if ($pct -ge 90) { '#FF5A4D' } elseif ($pct -ge 70) { '#FFB547' } else { '#47C97A' })
    $g.txt.Text = "{0:0}%" -f $pct
}
$gCpu = New-Gauge 'CPU'
$gRam = New-Gauge 'RAM'
$script:lastIdle = 0L; $script:lastKern = 0L; $script:lastUser = 0L
function Update-Stats {
    $i = 0L; $k = 0L; $u = 0L
    [void][DW]::GetSystemTimes([ref]$i, [ref]$k, [ref]$u)
    $di = $i - $script:lastIdle; $dt = ($k - $script:lastKern) + ($u - $script:lastUser)
    if ($script:lastKern -ne 0 -and $dt -gt 0) { Set-Gauge $gCpu (100.0 * (1 - $di / $dt)) }
    $script:lastIdle = $i; $script:lastKern = $k; $script:lastUser = $u
    $m = [DW+MEM]::new(); $m.len = [uint32][System.Runtime.InteropServices.Marshal]::SizeOf($m)
    if ([DW]::GlobalMemoryStatusEx([ref]$m)) { Set-Gauge $gRam $m.load }
}

$script:batStaticAt = [datetime]::MinValue; $script:batFull = 0; $script:batWmiOk = $true
function Format-Span([double]$mins) { if ($mins -lt 1 -or $mins -gt 6000) { return $null }; $m = [int][Math]::Round($mins); '{0} год {1:00} хв' -f [int][Math]::Floor($m / 60), ($m % 60) }
function Get-BatteryInfoText {
    if (-not $script:batWmiOk) { return $null }
    try {
        if ((Get-Date) -ge $script:batStaticAt) {
            $script:batFull = (Get-CimInstance -Namespace root\wmi -ClassName BatteryFullChargedCapacity -ErrorAction Stop | Select-Object -First 1).FullChargedCapacity
            $script:batStaticAt = (Get-Date).AddMinutes(10)
        }
        $b = Get-CimInstance -Namespace root\wmi -ClassName BatteryStatus -ErrorAction Stop | Select-Object -First 1
    }
    catch { $script:batWmiOk = $false; Log "battery wmi: $($_.Exception.Message)"; return $null }
    $rem = [double]$b.RemainingCapacity; $full = [double]$script:batFull
    $rate = if ($b.Charging) { [double]$b.ChargeRate } elseif ($b.Discharging) { [double]$b.DischargeRate } else { 0 }
    $lines = @()
    if ($rate -gt 0) {
        if ($b.Charging -and $full -gt 0) { $s = Format-Span (($full - $rem) / $rate * 60); if ($s) { $lines += "До повного: $s" } }
        elseif ($b.Discharging) { $s = Format-Span ($rem / $rate * 60); if ($s) { $lines += "Залишилось: $s" } }
        $lines += ('{0}: {1:0.0} Вт' -f $(if ($b.Charging) { 'Заряд' } else { 'Витрата' }), ($rate / 1000))
    }
    if ($full -gt 0) { $lines += ('Ємність: {0:0.0} / {1:0.0} Вт·год' -f ($rem / 1000), ($full / 1000)) }
    if ($b.Voltage) { $lines += ('Напруга: {0:0.0} В' -f ($b.Voltage / 1000)) }
    $lines -join "`n"
}
function Update-Battery {
    if (-not (Test-Show 'battery')) { return }
    $ps = [System.Windows.Forms.SystemInformation]::PowerStatus
    if ($ps.BatteryChargeStatus -band [System.Windows.Forms.BatteryChargeStatus]::NoSystemBattery) { $BatCard.Visibility = 'Collapsed'; return }
    if (Test-Show 'battery') { $BatCard.Visibility = 'Visible' } else { return }
    $p = [Math]::Round($ps.BatteryLifePercent * 100)
    $BatPct.Text = "$p%"
    $BatFill.Width = [Math]::Max(1, 31 * [Math]::Min(1.0, $ps.BatteryLifePercent))   # 31 = внутрішня ширина значка (40 - поля 3 і 6)
    $charging = [bool]($ps.BatteryChargeStatus -band [System.Windows.Forms.BatteryChargeStatus]::Charging)
    $BatFill.Background = Br $(if ($charging) { '#47A8FF' } elseif ($p -le [int]$cfg.batLow) { '#FF5A4D' } elseif ($p -le [int]$cfg.batWarn) { '#FFB547' } else { '#47C97A' })
    Set-CardWarn $BatCard (Get-BatWarn $p ($charging -or $ps.PowerLineStatus -eq 'Online'))
    $BatBolt.Visibility = $(if ($ps.PowerLineStatus -eq 'Online' -or $charging) { 'Visible' } else { 'Collapsed' })
    $BatText.Text = if ($charging) { 'Заряджається' }
    elseif ($ps.PowerLineStatus -eq 'Online') { 'Від мережі' }
    elseif ($ps.BatteryLifeRemaining -gt 0) { 'Від батареї · {0} год {1:00} хв' -f [int][Math]::Floor($ps.BatteryLifeRemaining / 3600), [int][Math]::Floor(($ps.BatteryLifeRemaining % 3600) / 60) }
    else { 'Від батареї' }
    if ($isH) { $bi = Get-BatteryInfoText; if ($bi) { $BatInfo.Text = $bi; $BatInfo.Visibility = 'Visible' } }
}

# зовнішні диски (USB, SD) за типом шини: USB-SSD/HDD Windows видає за "Fixed", тож лише DriveType мало
$script:extSig = $null; $script:extLetters = @{}
function Get-ExternalLetters([string]$sig) {
    if ($sig -ne $script:extSig) {
        $h = @{}
        try {
            foreach ($dk in Get-Disk -ErrorAction Stop | Where-Object { $_.BusType -in 'USB', 'SD', 'MMC' }) {
                foreach ($pt in Get-Partition -DiskNumber $dk.Number -ErrorAction SilentlyContinue | Where-Object DriveLetter) { $h["$($pt.DriveLetter):\"] = $true }
            }
        }
        catch { Log "extletters: $($_.Exception.Message)" }
        $script:extLetters = $h; $script:extSig = $sig; Log "ext: $($h.Keys -join ',')  sig=$sig"
    }
    $script:extLetters
}
$script:drvSig = $null; $script:drvRows = $null
function Update-Drives {
    $all = [System.IO.DriveInfo]::GetDrives()
    $names = ($all | ForEach-Object { $_.Name }) -join ','
    $ext = Get-ExternalLetters $names
    Update-DiskInstances $names
    $ledMode = Get-LedMode; $listMode = ([string]$cfg.drivesShow).ToLower(); $maxUsed = 0.0
    $vis = @(foreach ($d in $all) {
            if (-not $d.IsReady -or $d.DriveType -notin 'Fixed', 'Removable') { continue }
            if ($listMode -eq 'removable' -and -not ($d.DriveType -eq 'Removable' -or $ext.ContainsKey($d.Name))) { continue }
            $d
        })
    # склад дисків той самий: лише оновити числа й смужки (без перебудови елементів - не смикає картку й дублікати)
    $sig = "$ledMode|$listMode|$($script:diskInstSig)|" + (($vis | ForEach-Object { "$($_.Name)=$($_.VolumeLabel)" }) -join ';')
    if ($sig -eq $script:drvSig -and $script:drvRows -and $script:drvRows.Count -eq $vis.Count) {
        for ($i = 0; $i -lt $vis.Count; $i++) {
            $d = $vis[$i]; $r = $script:drvRows[$i]
            $used = 1 - $d.AvailableFreeSpace / $d.TotalSize; if ($used -gt $maxUsed) { $maxUsed = $used }
            $ft = "{0:0} ГБ" -f ($d.AvailableFreeSpace / 1GB); if ($r.free.Text -ne $ft) { $r.free.Text = $ft }
            $u3 = [Math]::Round($used, 3)
            if ($r.u -ne $u3) {
                $r.u = $u3
                $r.x1.Width = [GridLength]::new([Math]::Max($used, 0.01), 'Star'); $r.x2.Width = [GridLength]::new([Math]::Max(1 - $used, 0.01), 'Star')
                $r.fill.Background = Br $(if ($used -ge 0.95) { '#FF5A4D' } elseif ($used -ge 0.85) { '#FFB547' } else { '#3FA7FF' })
            }
        }
        Set-CardWarn $DrivesCard $(if ($maxUsed -ge 0.97) { 2 } elseif ($maxUsed -ge 0.90) { 1 } else { 0 })
        return
    }
    $script:drvSig = $sig; $script:drvRows = [System.Collections.ArrayList]::new()
    $Drives.Children.Clear(); $script:leds.Clear()
    foreach ($d in $vis) {
        $used = 1 - $d.AvailableFreeSpace / $d.TotalSize; if ($used -gt $maxUsed) { $maxUsed = $used }
        $name = if ($d.VolumeLabel) { $d.VolumeLabel } else { 'Диск' }
        $sp = [StackPanel]::new(); $sp.Margin = $(if ($isH) { '0,2,10,2' } else { '0,3,0,3' })
        $row = [Grid]::new()
        $c1 = [ColumnDefinition]::new(); $c2 = [ColumnDefinition]::new(); $c2.Width = [GridLength]::Auto
        $row.ColumnDefinitions.Add($c1); $row.ColumnDefinitions.Add($c2)
        if ($d.DriveType -eq 'Removable' -or $ext.ContainsKey($d.Name)) {
            $c3 = [ColumnDefinition]::new(); $c3.Width = [GridLength]::Auto; $row.ColumnDefinitions.Add($c3)
            $ej = TB ([string][char]0x23CF) 13 'Bold' '#7FB4E8' 'Right'
            $ej.FontFamily = 'Segoe UI Symbol'; $ej.Margin = '6,-2,0,0'; $ej.Cursor = [System.Windows.Input.Cursors]::Hand
            $ej.ToolTip = 'Безпечно витягнути ' + $d.Name
            $dn = $d.Name
            $ej.Add_PreviewMouseLeftButtonDown({
                    param($s, $e)
                    $e.Handled = $true
                    try {
                        $er = Invoke-SafeEject ([string]$s.Tag)
                        Log "eject $($s.Tag): $(if ($er) { $er } else { 'ok' })"
                        if ($script:ni) { try { $script:ni.ShowBalloonTip(4000, $(if ($er) { 'Диск не вилучено' } else { 'Диск можна витягти' }), "$($s.Tag) $er", $(if ($er) { 'Warning' } else { 'Info' })) } catch { } }
                    }
                    catch { Log "eject fail: $($_.Exception.Message)" }
                    $script:tick = 4  # оновити список дисків за кілька секунд
                })
            $ej.Tag = $dn
            [Grid]::SetColumn($ej, 2); $row.Children.Add($ej) | Out-Null
        }
        $a = TB "$name ($($d.Name.Substring(0,2)))" 10.5 'SemiBold'; $a.TextTrimming = 'CharacterEllipsis'
        $ng = [Grid]::new(); $nc1 = [ColumnDefinition]::new(); $nc1.Width = [GridLength]::Auto; $nc2 = [ColumnDefinition]::new()
        $ng.ColumnDefinitions.Add($nc1); $ng.ColumnDefinitions.Add($nc2)
        $led = [System.Windows.Shapes.Ellipse]::new(); $led.Width = 8; $led.Height = 8; $led.Margin = '0,0,5,0'; $led.StrokeThickness = 1
        $led.Fill = $script:ledOff; $led.Stroke = $script:ledRingOff; $led.VerticalAlignment = 'Center'
        $inst = Get-DiskInstance $d.Name.Substring(0, 2)
        $isRem = ($d.DriveType -eq 'Removable' -or $ext.ContainsKey($d.Name))
        $showLed = ($ledMode -eq 'all') -or ($ledMode -eq 'removable' -and $isRem)
        if ($inst -and $showLed) { [void]$script:leds.Add(@{ el = $led; inst = $inst; on = $false }) } else { $led.Opacity = 0.25 }
        [Grid]::SetColumn($a, 1); if ($showLed) { $ng.Children.Add($led) | Out-Null }; $ng.Children.Add($a) | Out-Null
        $b = TB ("{0:0} ГБ" -f ($d.AvailableFreeSpace / 1GB)) 9.5 'Normal' '#9FB2C4' 'Right'; $b.VerticalAlignment = 'Center'; $b.ToolTip = 'вільно'
        [Grid]::SetColumn($b, 1); $row.Children.Add($ng) | Out-Null; $row.Children.Add($b) | Out-Null
        $bar = [Grid]::new(); $bar.Height = 6; $bar.Margin = '0,2,0,0'
        $x1 = [ColumnDefinition]::new(); $x1.Width = [GridLength]::new([Math]::Max($used, 0.01), 'Star')
        $x2 = [ColumnDefinition]::new(); $x2.Width = [GridLength]::new([Math]::Max(1 - $used, 0.01), 'Star')
        $bar.ColumnDefinitions.Add($x1); $bar.ColumnDefinitions.Add($x2)
        $trk = [Border]::new(); $trk.Background = Br '#33FFFFFF'; $trk.CornerRadius = 3; [Grid]::SetColumnSpan($trk, 2)
        $fill = [Border]::new(); $fill.CornerRadius = 3
        $fill.Background = Br $(if ($used -ge 0.95) { '#FF5A4D' } elseif ($used -ge 0.85) { '#FFB547' } else { '#3FA7FF' })
        $bar.Children.Add($trk) | Out-Null; $bar.Children.Add($fill) | Out-Null
        $sp.Children.Add($row) | Out-Null; $sp.Children.Add($bar) | Out-Null
        $Drives.Children.Add($sp) | Out-Null
        [void]$script:drvRows.Add(@{ free = $b; x1 = $x1; x2 = $x2; fill = $fill; u = [Math]::Round($used, 3) })
    }
    Set-CardWarn $DrivesCard $(if ($maxUsed -ge 0.97) { 2 } elseif ($maxUsed -ge 0.90) { 1 } else { 0 })
    if ($Drives.Children.Count -eq 0) { $n = TB 'Змінних дисків немає' 10 'Normal' '#9FB2C4' 'Center'; $n.Margin = '0,4,0,4'; $Drives.Children.Add($n) | Out-Null }
}

# ---------- події (iCal-посилання Google Календаря / .ics-файли + локальний events.txt) ----------
$script:inv = [System.Globalization.CultureInfo]::InvariantCulture
$script:evTexts = @{}; $script:evJobs = @{}; $script:evNext = Get-Date; $script:evEvents = @()
$evTxtPath = Join-Path $root 'events.txt'
function Get-CacheName([string]$src) {
    $h = [System.BitConverter]::ToString([System.Security.Cryptography.MD5]::Create().ComputeHash([System.Text.Encoding]::UTF8.GetBytes($src))).Replace('-', '').Substring(0, 10)
    Join-Path $root "events-cache-$h.ics"
}
function Read-EventCache {
    foreach ($src in @($cfg.calendars)) {
        if (-not $src) { continue }
        if ($src -match '^https?://') { $c = Get-CacheName $src; if (Test-Path $c) { $script:evTexts[$src] = Get-Content $c -Raw -Encoding utf8 } }
    }
}
function Start-EventFetch {
    foreach ($src in @($cfg.calendars)) {
        if (-not $src) { continue }
        if ($src -match '^https?://') {
            if (-not $script:evJobs.ContainsKey($src)) {
                $script:evJobs[$src] = Start-ThreadJob -ArgumentList $src -ScriptBlock { param($u) $r = Invoke-WebRequest $u -TimeoutSec 20 -UseBasicParsing; if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content } }
            }
        }
        elseif (Test-Path $src) { $script:evTexts[$src] = Get-Content $src -Raw -Encoding utf8 }
    }
    $script:evNext = (Get-Date).AddMinutes([double]$cfg.eventsMinutes)
    Update-Events
}
function Receive-EventFetch {
    if ($script:evJobs.Count -eq 0) { return }
    $changed = $false
    foreach ($k in @($script:evJobs.Keys)) {
        $j = $script:evJobs[$k]
        if ($j.State -notin 'Completed', 'Failed', 'Stopped') { continue }
        try {
            if ($j.State -eq 'Completed') {
                $txt = [string](Receive-Job $j)
                if ($txt -match 'BEGIN:VCALENDAR') { $script:evTexts[$k] = $txt; Set-Content (Get-CacheName $k) $txt -Encoding utf8; $changed = $true }
                else { Log 'events: відповідь не схожа на iCal (перевірте посилання)' }
            }
            else { Log 'events: не вдалося завантажити календар (використано кеш)' }
        }
        catch { Log 'events: помилка обробки відповіді' }
        Remove-Job $j -Force; $script:evJobs.Remove($k)
    }
    if ($changed) { Update-Events }
}
function Convert-IcsDate([string]$params, [string]$v) {
    $v = $v.Trim()
    if ($v -match '^\d{8}$') { return @{ Dt = [datetime]::ParseExact($v, 'yyyyMMdd', $script:inv); AllDay = $true } }
    if ($v -match '^(\d{8}T\d{6})(Z?)$') {
        $raw = $Matches[1]; $z = $Matches[2]
        $dt = [datetime]::ParseExact($raw, 'yyyyMMdd\THHmmss', $script:inv)
        if ($z -eq 'Z') { $dt = [datetime]::SpecifyKind($dt, 'Utc').ToLocalTime() }
        elseif ($params -match 'TZID=([^;:]+)') {
            try { $tz = [TimeZoneInfo]::FindSystemTimeZoneById($Matches[1].Trim('"')); $dt = [TimeZoneInfo]::ConvertTime($dt, $tz, [TimeZoneInfo]::Local) } catch { }
        }
        return @{ Dt = $dt; AllDay = $false }
    }
    $null
}
function Test-RuleBase($start, $rule, [datetime]$d) {
    if ($d.Date -lt $start.Date) { return $false }
    if ($rule['UNTIL']) { $u = Convert-IcsDate '' $rule['UNTIL']; if ($u -and $d.Date -gt $u.Dt.Date) { return $false } }
    $int = if ($rule['INTERVAL']) { [int]$rule['INTERVAL'] } else { 1 }
    $codes = 'SU', 'MO', 'TU', 'WE', 'TH', 'FR', 'SA'
    switch ($rule['FREQ']) {
        'DAILY' { return ((($d.Date - $start.Date).Days % $int) -eq 0) }
        'WEEKLY' {
            $days = if ($rule['BYDAY']) { @($rule['BYDAY'] -split ',' | ForEach-Object { $_ -replace '[^A-Z]', '' }) } else { @($codes[[int]$start.DayOfWeek]) }
            $w0 = $start.Date.AddDays( - (([int]$start.DayOfWeek + 6) % 7)); $w1 = $d.Date.AddDays( - (([int]$d.DayOfWeek + 6) % 7))
            return (((($w1 - $w0).Days / 7) % $int) -eq 0) -and ($days -contains $codes[[int]$d.DayOfWeek])
        }
        'MONTHLY' { return (((($d.Year - $start.Year) * 12 + $d.Month - $start.Month) % $int) -eq 0) -and ($d.Day -eq $start.Day) }
        'YEARLY' { return ((($d.Year - $start.Year) % $int) -eq 0) -and ($d.Month -eq $start.Month) -and ($d.Day -eq $start.Day) }
    }
    $false
}
function Test-RuleDay($start, $rule, [datetime]$d) {
    if (-not (Test-RuleBase $start $rule $d)) { return $false }
    if ($rule['COUNT']) {
        $n = 0; $x = $start.Date
        for ($i = 0; $i -lt 4000 -and $x -le $d.Date; $i++) { if (Test-RuleBase $start $rule $x) { $n++ }; $x = $x.AddDays(1) }
        return ($n -le [int]$rule['COUNT'])
    }
    $true
}
function Get-IcsEvents([string]$text, [datetime]$from, [int]$days) {
    $res = [System.Collections.Generic.List[object]]::new()
    $lines = ($text -replace "\r?\n[ \t]", '') -split "\r?\n"
    $ev = $null
    foreach ($line in $lines) {
        if ($line -eq 'BEGIN:VEVENT') { $ev = @{ ex = @{} }; continue }
        if ($line -eq 'END:VEVENT') {
            if ($ev -and $ev.start -and $ev.summary -and $ev.status -ne 'CANCELLED') {
                for ($i = 0; $i -lt $days; $i++) {
                    $d = $from.Date.AddDays($i); $hit = $false
                    if ($ev.rule) { $hit = (Test-RuleDay $ev.start.Dt $ev.rule $d) -and -not $ev.ex.ContainsKey($d.ToString('yyyyMMdd')) }
                    elseif ($ev.start.AllDay) {
                        $endD = if ($ev.end -and $ev.end.AllDay) { $ev.end.Dt.Date } else { $ev.start.Dt.Date.AddDays(1) }
                        $hit = ($d -ge $ev.start.Dt.Date -and $d -lt $endD)
                    }
                    else { $hit = ($d -eq $ev.start.Dt.Date) }
                    if ($hit) { $res.Add([pscustomobject]@{ Date = $d; Time = $(if ($ev.start.AllDay) { $null } else { $ev.start.Dt.TimeOfDay }); Text = $ev.summary }) }
                }
            }
            $ev = $null; continue
        }
        if (-not $ev) { continue }
        $m = [regex]::Match($line, '^([^:;]+)((?:;[^:]*)?):(.*)$')
        if (-not $m.Success) { continue }
        $name = $m.Groups[1].Value.ToUpper(); $pr = $m.Groups[2].Value; $val = $m.Groups[3].Value
        switch ($name) {
            'DTSTART' { $ev.start = Convert-IcsDate $pr $val }
            'DTEND' { $ev.end = Convert-IcsDate $pr $val }
            'SUMMARY' { $ev.summary = ($val -replace '\\[nN]', ' ' -replace '\\([,;\\])', '$1').Trim() }
            'STATUS' { $ev.status = $val.Trim() }
            'RRULE' { $r = @{}; foreach ($p in $val -split ';') { $kv = $p -split '=', 2; if ($kv.Count -eq 2) { $r[$kv[0].ToUpper()] = $kv[1] } }; $ev.rule = $r }
            'EXDATE' { foreach ($x in $val -split ',') { $c = Convert-IcsDate $pr $x; if ($c) { $ev.ex[$c.Dt.ToString('yyyyMMdd')] = $true } } }
        }
    }
    $res
}
function Get-TxtEvents([string]$text, [datetime]$from, [int]$days) {
    $res = [System.Collections.Generic.List[object]]::new()
    $wd = @{ 'Нд' = 0; 'Пн' = 1; 'Вт' = 2; 'Ср' = 3; 'Чт' = 4; 'Пт' = 5; 'Сб' = 6; 'Sun' = 0; 'Mon' = 1; 'Tue' = 2; 'Wed' = 3; 'Thu' = 4; 'Fri' = 5; 'Sat' = 6 }
    foreach ($raw in $text -split "\r?\n") {
        $line = ($raw -replace '^\s*#.*$', '').Trim(); if (-not $line) { continue }
        $time = $null; $txt = $null; $match = $null
        if ($line -match '^(?:(\d{4})-)?(\d{2})-(\d{2})(?:\s+(\d{1,2}:\d{2}))?\s+(.+)$') {
            $y = $Matches[1]; $mo = [int]$Matches[2]; $dd = [int]$Matches[3]; $tm = $Matches[4]; $txt = $Matches[5]
            if ($tm) { $time = [TimeSpan]::Parse($tm) }
            $match = { param($d) $d.Month -eq $mo -and $d.Day -eq $dd -and (-not $y -or $d.Year -eq [int]$y) }.GetNewClosure()
        }
        elseif ($line -match '^(Пн|Вт|Ср|Чт|Пт|Сб|Нд|Mon|Tue|Wed|Thu|Fri|Sat|Sun)\s+(?:(\d{1,2}:\d{2})\s+)?(.+)$') {
            $dow = $wd[$Matches[1]]; $tm = $Matches[2]; $txt = $Matches[3]
            if ($tm) { $time = [TimeSpan]::Parse($tm) }
            $match = { param($d) [int]$d.DayOfWeek -eq $dow }.GetNewClosure()
        }
        else { continue }
        for ($i = 0; $i -lt $days; $i++) {
            $d = $from.Date.AddDays($i)
            if (& $match $d) { $res.Add([pscustomobject]@{ Date = $d; Time = $time; Text = $txt }) }
        }
    }
    $res
}
function Update-Events {
    try {
        $now = Get-Date; $days = [Math]::Max(1, [int]$cfg.eventsDays)
        $all = [System.Collections.Generic.List[object]]::new()
        foreach ($k in @($script:evTexts.Keys)) { try { foreach ($e in (Get-IcsEvents $script:evTexts[$k] $now $days)) { $all.Add($e) } } catch { Log "events parse: $($_.Exception.Message)" } }
        if (Test-Path $evTxtPath) { try { foreach ($e in (Get-TxtEvents (Get-Content $evTxtPath -Raw -Encoding utf8) $now $days)) { $all.Add($e) } } catch { Log "events.txt: $($_.Exception.Message)" } }
        # сьогоднішні події, що закінчилися понад годину тому, ховаємо
        $list = @($all | Where-Object { -not ($_.Date -eq $now.Date -and $_.Time -and ($now.TimeOfDay - $_.Time).TotalMinutes -gt 60) } | Sort-Object Date, @{ Expression = { if ($_.Time) { $_.Time.TotalMinutes } else { -1 } } })
        $max = if ([int]$cfg.eventsMax -gt 0) { [int]$cfg.eventsMax } elseif ($isH) { 3 } else { 4 }
        $EventList.Children.Clear()
        $tip = [System.Collections.Generic.List[string]]::new()
        $mk = {
            param($e)
            $dl = if ($e.Date -eq $now.Date) { '' } elseif ($e.Date -eq $now.Date.AddDays(1)) { 'завтра' } else { $uk.DateTimeFormat.GetAbbreviatedDayName($e.Date.DayOfWeek) + ' ' + $e.Date.ToString('dd.MM') }
            $tm = if ($e.Time) { '{0:00}:{1:00}' -f [int]$e.Time.Hours, [int]$e.Time.Minutes } else { '' }
            (@($dl, $tm) | Where-Object { $_ }) -join ' '
        }
        foreach ($e in $list) { $tip.Add(((& $mk $e) + ' ' + $e.Text).Trim()) }
        if ($list.Count -eq 0) {
            $n = TB 'Подій немає' 10 'Normal' '#CFE6FF' 'Center'; $n.Opacity = 0.7; $EventList.Children.Add($n) | Out-Null
        }
        else {
            foreach ($e in ($list | Select-Object -First $max)) {
                $tb = [TextBlock]::new(); $tb.FontSize = 10; $tb.TextTrimming = 'CharacterEllipsis'; $tb.TextWrapping = 'NoWrap'
                $lbl = (& $mk $e)
                if ($lbl) { $r1 = [System.Windows.Documents.Run]::new($lbl + ' '); $r1.Foreground = Br '#BFE0FF'; $r1.FontWeight = [FontWeights]::SemiBold; $tb.Inlines.Add($r1) }
                else { $r0 = [System.Windows.Documents.Run]::new([string][char]0x2022 + ' '); $r0.Foreground = Br '#BFE0FF'; $tb.Inlines.Add($r0) }
                $tb.Inlines.Add([System.Windows.Documents.Run]::new($e.Text))
                $EventList.Children.Add($tb) | Out-Null
            }
            if ($list.Count -gt $max) { $more = TB ("ще {0}" -f ($list.Count - $max)) 9 'Normal' '#BFE0FF' 'Right'; $more.Opacity = 0.7; $EventList.Children.Add($more) | Out-Null }
        }
        $EventList.ToolTip = $(if ($tip.Count) { ($tip | Select-Object -First 20) -join "`n" } else { 'Додайте події в events.txt або iCal-посилання в config.json ("calendars")' })
    }
    catch { Log "events: $($_.Exception.Message)" }
}

# ---------- світлодіоди активності дисків (як на старих дисководах: частота блимання ~ швидкість) ----------
$script:diskInst = @(); $script:diskInstSig = $null
$script:diskPc = @{}; $script:diskRate = @{}; $script:leds = [System.Collections.ArrayList]::new()
$script:ledOn = Br '#46FF7F'; $script:ledOff = Br '#1C3B27'
$script:ledRingOn = Br '#B5FFD0'; $script:ledRingOff = Br '#2E6144'
function Update-DiskInstances([string]$sig) {
    if ((Get-LedMode) -eq 'off') { return }
    if ($sig -eq $script:diskInstSig) { return }
    $script:diskInstSig = $sig
    try {
        $script:diskInst = @([System.Diagnostics.PerformanceCounterCategory]::new('PhysicalDisk').GetInstanceNames() | Where-Object { $_ -ne '_Total' })
        foreach ($k in @($script:diskPc.Keys)) { if ($script:diskInst -notcontains $k) { $script:diskPc[$k].Dispose(); $script:diskPc.Remove($k); $script:diskRate.Remove($k) } }
        foreach ($i in $script:diskInst) {
            if (-not $script:diskPc.ContainsKey($i)) {
                $pc = [System.Diagnostics.PerformanceCounter]::new('PhysicalDisk', 'Disk Bytes/sec', $i); [void]$pc.NextValue()
                $script:diskPc[$i] = $pc; $script:diskRate[$i] = 0.0
            }
        }
    }
    catch { Log "disk instances: $($_.Exception.Message)" }
}
function Get-DiskInstance([string]$letter) {
    foreach ($i in $script:diskInst) { if ($i -match ('(^|\s)' + [regex]::Escape($letter) + '(\s|$)')) { return $i } }
    $null
}
function Update-DiskRates {
    foreach ($k in @($script:diskPc.Keys)) { try { $script:diskRate[$k] = [double]$script:diskPc[$k].NextValue() } catch { $script:diskRate[$k] = 0.0 } }
}
function Format-Rate([double]$b) {
    if ($b -ge 1MB) { '{0:0.0} МБ/с' -f ($b / 1MB) } elseif ($b -ge 1KB) { '{0:0} КБ/с' -f ($b / 1KB) } else { '0 КБ/с' }
}
$ledTimer = [System.Windows.Threading.DispatcherTimer]::new()
$ledTimer.Interval = [TimeSpan]::FromMilliseconds(50)
$ledTimer.Add_Tick({
        $sec = [Environment]::TickCount64 / 1000.0
        foreach ($l in $script:leds) {
            $kb = [double]$script:diskRate[$l.inst] / 1024
            $on = $false
            if ($kb -ge 0.5) {
                $hz = [Math]::Min([double]$cfg.ledMaxHz, 0.8 + 0.55 * [Math]::Log10([Math]::Max($kb, 1.0)))   # 1 КБ/с ~0,8 Гц, стеля = ledMaxHz
                $on = (($sec * $hz) % 1.0) -lt 0.5
            }
            if ($on -ne $l.on) {
                $l.on = $on
                $l.el.Fill = $(if ($on) { $script:ledOn } else { $script:ledOff }); $l.el.Stroke = $(if ($on) { $script:ledRingOn } else { $script:ledRingOff })
                $l.el.ToolTip = 'Активність: ' + (Format-Rate ([double]$script:diskRate[$l.inst]))
            }
        }
    })
function Get-LedMode {
    $v = $cfg['diskLeds']
    if ($v -is [bool]) { return $(if ($v) { 'all' } else { 'off' }) }
    switch (([string]$v).ToLower()) { 'removable' { 'removable' } 'off' { 'off' } 'false' { 'off' } default { 'all' } }
}
function Set-DiskLeds {
    if ((Get-LedMode) -eq 'off') {
        $ledTimer.Stop()
        foreach ($k in @($script:diskPc.Keys)) { $script:diskPc[$k].Dispose() }
        $script:diskPc.Clear(); $script:diskRate.Clear(); $script:diskInst = @(); $script:leds.Clear()
    }
    else { $script:diskInstSig = $null; $ledTimer.Start() }
    Update-Drives
}
if ((Get-LedMode) -ne 'off') { $ledTimer.Start() }
# ---------- наявність світла: кружок-циферблат на 24 год (графік Baskerville42/outage-data-ua) ----------
$lightCache = Join-Path $root 'last-light.json'; $lightRealCache = Join-Path $root 'last-light-real.json'
$script:lightData = $null; $script:lightJob = $null; $script:lightFetchAt = Get-Date
$script:lightSegs = @()
for ($i = 0; $i -lt 48; $i++) {
    $a1 = ($i * 7.5 + 0.6) * [Math]::PI / 180; $a2 = (($i + 1) * 7.5 - 0.6) * [Math]::PI / 180
    $pg = [Polygon]::new()
    foreach ($pt in @(@(57, $a1), @(57, $a2), @(47, $a2), @(47, $a1))) { $pg.Points.Add([Point]::new(60 + $pt[0] * [Math]::Sin($pt[1]), 60 - $pt[0] * [Math]::Cos($pt[1]))) }
    $pg.Fill = Br '#3A4654'; $LightRing.Children.Add($pg) | Out-Null; $script:lightSegs += $pg
}
foreach ($hh in 0, 6, 12, 18) {
    $lb = [TextBlock]::new(); $lb.Text = "$hh"; $lb.FontSize = 8.5; $lb.Opacity = 0.75; $lb.Width = 16; $lb.TextAlignment = 'Center'
    $la = $hh / 24 * 2 * [Math]::PI
    [Canvas]::SetLeft($lb, 60 + 40 * [Math]::Sin($la) - 8); [Canvas]::SetTop($lb, 60 - 40 * [Math]::Cos($la) - 7)
    $LightRing.Children.Add($lb) | Out-Null
}
$LightDot = [Ellipse]::new(); $LightDot.Width = 7; $LightDot.Height = 7; $LightDot.Fill = Br '#FFFFFF'; $LightDot.Stroke = Br '#1B2733'; $LightDot.StrokeThickness = 1
$LightRing.Children.Add($LightDot) | Out-Null
$lightColor = @{ on = '#47C97A'; off = '#FF5A4D'; mb = '#FFB547'; na = '#3A4654' }
function Read-LightText([string]$txt) {
    try { $script:lightData = ($txt | ConvertFrom-Json).fact.data } catch { Log "light parse: $($_.Exception.Message)"; return $false }
    $true
}
function Get-LightSlots([long]$dayStart) {
    if (-not $script:lightData) { return $null }
    $dp = $script:lightData.PSObject.Properties[[string]$dayStart]; if (-not $dp) { return $null }
    $qp = $dp.Value.PSObject.Properties["GPV$($cfg.lightQueue)"]; if (-not $qp) { return $null }
    $res = [string[]]::new(48)
    for ($h = 1; $h -le 24; $h++) {
        $hp = $qp.Value.PSObject.Properties["$h"]; $v = if ($hp) { [string]$hp.Value } else { '' }
        $pair = switch ($v) { 'yes' { 'on', 'on' } 'no' { 'off', 'off' } 'maybe' { 'mb', 'mb' } 'first' { 'off', 'on' } 'second' { 'on', 'off' } 'mfirst' { 'mb', 'on' } 'msecond' { 'on', 'mb' } default { 'na', 'na' } }
        $res[2 * ($h - 1)] = $pair[0]; $res[2 * ($h - 1) + 1] = $pair[1]
    }
    , $res
}
$script:lightReal = $null; $script:lightChJob = $null; $script:lightChAt = Get-Date
# фактичний стан: останнє "світло зникло/з'явилося" у публічному Telegram-каналі (t.me/s/<канал>, токен не потрібен)
function Read-LightChannel([string]$html) {
    $last = $null
    foreach ($m in [regex]::Matches($html, '(?s)<div class="tgme_widget_message_text[^>]*>(.*?)</div>')) {
        $tx = [System.Net.WebUtility]::HtmlDecode(([regex]::Replace($m.Groups[1].Value, '<[^>]+>', ' ') -replace '\s+', ' ').Trim())
        # формати каналів: "🔴 08:11 Світло зникло / 🟢 01:30 Світло з'явилося" і "⚡️ 2026.12.13 08:12:02 🪫 Світло вимкнулось / 🔋 Увімкнулось світло"
        $st = if ($tx -match '(?i)світло\s+(зникло|вимкнулось|відключилось)|^\s*\uD83D\uDD34') { 'off' } elseif ($tx -match '(?i)увімкнулось\s+світло|світло\s+(з.явилося|увімкнулось|повернулось)|^\s*\uD83D\uDFE2') { 'on' } else { $null }
        if ($st -and $tx -match '(\d{1,2}:\d{2})') { $last = @{ state = $st; since = $Matches[1] } }
    }
    if ($last) { $script:lightReal = $last }
}
$script:regionNames = @{ 'kyiv-region' = 'Київщина'; 'kyiv' = 'Київ'; 'dnipro' = 'Дніпро'; 'odesa' = 'Одеса' }
function Update-Light {
    if (-not (Test-Show 'light')) { return }
    $now = Get-Date; $d0 = $now.Date
    $ang = $now.TimeOfDay.TotalMinutes / 1440 * 2 * [Math]::PI
    [Canvas]::SetLeft($LightDot, 60 + 52 * [Math]::Sin($ang) - 3.5); [Canvas]::SetTop($LightDot, 60 - 52 * [Math]::Cos($ang) - 3.5)
    $today = Get-LightSlots ([DateTimeOffset]::new($d0).ToUnixTimeSeconds())
    $ps = [System.Windows.Forms.SystemInformation]::PowerStatus
    $batNote = if (-not ($ps.BatteryChargeStatus -band [System.Windows.Forms.BatteryChargeStatus]::NoSystemBattery) -and $ps.PowerLineStatus -eq 'Offline') { ' · ПК на батареї' } else { '' }
    $rn = $script:regionNames[[string]$cfg.lightRegion]; if (-not $rn) { $rn = [string]$cfg.lightRegion }
    $who = "$($cfg.lightQueue) · $rn"
    $real = $script:lightReal
    $stText = @{ on = 'Світло є'; off = 'Світла немає'; mb = 'Можливе відключення' }
    if (-not $today) {
        foreach ($sg in $script:lightSegs) { $sg.Fill = Br $lightColor.na; $sg.Opacity = 1 }
        Set-CardWarn $LightCard $(if ($real -and $real.state -eq 'off') { 2 } elseif ($real -and $real.state -eq 'mb') { 1 } else { 0 })
        if ($real) {
            $c = $lightColor[$real.state]; $LightState.Text = $stText[$real.state]; $LightState.Foreground = Br $c
            $LightBig.FontSize = 15; $LightBig.Text = "з $($real.since)"; $LightBig.Foreground = Br '#F2F5F8'; $LightNext.Text = ''
            $LightInfo.Text = "$who · стан із каналу$batNote"
        }
        else {
            $LightState.Text = 'Немає даних'; $LightState.Foreground = Br '#8A97A6'; $LightBig.Text = ''; $LightNext.Text = ''
            $LightInfo.Text = $(if ($script:lightData) { "Для черги $($cfg.lightQueue) на сьогодні графіка немає" } else { 'Графік ще не завантажено' })
        }
        return
    }
    $tom = Get-LightSlots ([DateTimeOffset]::new($d0.AddDays(1)).ToUnixTimeSeconds())
    $all = if ($tom) { @($today) + @($tom) } else { @($today) }
    $idx = [int][Math]::Floor($now.TimeOfDay.TotalMinutes / 30); $cur = $today[$idx]
    $es = if ($real) { $real.state } else { $cur }
    Set-CardWarn $LightCard $(if ($es -eq 'off') { 2 } elseif ($es -eq 'mb') { 1 } else { 0 })
    $big = ''; $small = ''; $endI = -1
    if ($es -eq 'on') {
        # до початку найближчого відключення (якщо зараз за графіком відключення, то наступного блоку)
        for ($i = $idx + 1; $i -lt $all.Count; $i++) { if ($all[$i] -eq 'off' -and $all[$i - 1] -ne 'off') { $endI = $i; break } }
        if ($endI -lt 0) { $big = 'без відключень'; $small = 'до кінця доби' }
    }
    elseif ($es -eq 'off') {
        if ($real -and $cur -eq 'on') { $big = "з $($real.since)"; $small = 'поза графіком' }
        else {
            for ($i = $idx + 1; $i -lt $all.Count; $i++) { if ($all[$i] -eq 'on') { $endI = $i; break } }
            if ($endI -lt 0) { $big = 'до кінця доби'; $small = 'далі за графіком' }
        }
    }
    else { for ($i = $idx + 1; $i -lt $all.Count; $i++) { if ($all[$i] -ne 'mb') { $endI = $i; break } } }
    if ($endI -ge 0) {
        $at = $d0.AddMinutes(30 * $endI); $mins = ($at - $now).TotalMinutes
        $sp = Format-Span $mins; if (-not $sp) { $sp = $(if ($mins -lt 1) { 'менше хвилини' } else { '' }) }
        $big = "до $($at.ToString('HH:mm'))"
        $small = $(if ($sp) { "ще $sp" } else { '' }); if ($endI -ge 48) { $small = ("завтра " + $small).Trim() }
    }
    $LightBig.FontSize = $(if ($big -match '^(до|з)\s\d') { 15 } else { 11 })
    $c = $lightColor[$es]
    $LightState.Text = $stText[$es]; $LightState.Foreground = Br $c
    $LightBig.Text = $big; $LightBig.Foreground = Br '#F2F5F8'; $LightNext.Text = $small
    $LightInfo.Text = "$who" + $(if ($real) { ' · стан із каналу' } else { ' · за графіком' }) + $batNote
    for ($i = 0; $i -lt 48; $i++) { $sg = $script:lightSegs[$i]; $sg.Fill = Br $lightColor[$today[$i]]; $sg.Opacity = $(if ($i -lt $idx) { 0.4 } else { 1 }) }
}function Start-LightChannelFetch {
    $script:lightChAt = (Get-Date).AddSeconds([Math]::Max(20, [int]$cfg.lightChannelSeconds))
    if (-not [string]$cfg.lightChannel -or $script:lightChJob) { return }
    $script:lightChJob = Start-ThreadJob -ArgumentList ("https://t.me/s/" + [string]$cfg.lightChannel) -ScriptBlock { param($u) $r = Invoke-WebRequest $u -TimeoutSec 20 -UseBasicParsing; if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content } }
}
function Start-LightFetch {
    if ($script:lightJob) { return }
    $script:lightFetchAt = (Get-Date).AddMinutes([Math]::Max(5, [int]$cfg.lightMinutes))
    $url = "https://raw.githubusercontent.com/Baskerville42/outage-data-ua/main/data/$($cfg.lightRegion).json"
    $script:lightJob = Start-ThreadJob -ArgumentList $url -ScriptBlock { param($u) $r = Invoke-WebRequest $u -TimeoutSec 20 -UseBasicParsing; if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content } }
}
function Receive-LightChannel {
    $jb = $script:lightChJob; if (-not $jb -or $jb.State -eq 'Running') { return }
    $script:lightChJob = $null
    try {
        if ($jb.State -eq 'Completed') { $h = (Receive-Job $jb) -join ''; Read-LightChannel $h; if ($script:lightReal) { ($script:lightReal | ConvertTo-Json -Compress) | Set-Content $lightRealCache -Encoding utf8 }; Update-Light }
        else { Log "light channel: $($jb.State)"; $script:lightChAt = (Get-Date).AddSeconds(60) }
    }
    catch { Log "light channel: $($_.Exception.Message)"; $script:lightChAt = (Get-Date).AddSeconds(60) }
    finally { Remove-Job $jb -Force -ErrorAction SilentlyContinue }
}
function Receive-LightFetch {
    $jb = $script:lightJob; if (-not $jb -or $jb.State -eq 'Running') { return }
    $script:lightJob = $null
    try {
        if ($jb.State -eq 'Completed') {
            $txt = (Receive-Job $jb) -join ''
            if ((Read-LightText $txt)) { Set-Content $lightCache $txt -Encoding utf8; Update-Light }
        }
        else { Log "light fetch: $($jb.State)"; $script:lightFetchAt = (Get-Date).AddSeconds(60) }
    }
    catch { Log "light fetch: $($_.Exception.Message)"; $script:lightFetchAt = (Get-Date).AddSeconds(60) }
    finally { Remove-Job $jb -Force -ErrorAction SilentlyContinue }
}
if ((Test-Show 'light') -and (Test-Path $lightRealCache)) { try { $rr = Get-Content $lightRealCache -Raw -Encoding utf8 | ConvertFrom-Json; $script:lightReal = @{ state = $rr.state; since = $rr.since } } catch {} }
if ((Test-Show 'light') -and (Test-Path $lightCache)) { if (Read-LightText (Get-Content $lightCache -Raw -Encoding utf8)) { Update-Light } }
# ---------- таймер ----------
$script:tick = 0
$script:wxNext = Get-Date
$timer = [System.Windows.Threading.DispatcherTimer]::new()
$timer.Interval = [TimeSpan]::FromSeconds(1)
$timer.Add_Tick({
        try {
            $now = Get-Date
            $rotS.Angle = $now.Second * 6
            $rotM.Angle = ($now.Minute + $now.Second / 60) * 6
            $rotH.Angle = (($now.Hour % 12) + $now.Minute / 60) * 30
            $script:tick++
            Update-DiskRates
            Receive-EventFetch
            if ($now -ge $script:evNext) { Start-EventFetch }
            elseif ($script:tick % 60 -eq 0) { Update-Events }
            if ($now.Date -ne $script:calDay) { $script:calOffset = 0; Update-Calendar }
            elseif ($script:calOffset -ne 0 -and ($now - $script:calTouched).TotalSeconds -gt 45) { $script:calOffset = 0; Update-Calendar }
            if ($script:tick % 2 -eq 0 -and (Test-Show 'gauges')) { Update-Stats }
            if (Test-Show 'light') { Receive-LightFetch; Receive-LightChannel; if ($now -ge $script:lightChAt) { Start-LightChannelFetch }; if ($now -ge $script:lightFetchAt) { Start-LightFetch }; if ($script:tick % 20 -eq 0) { Update-Light } }
            if ($script:editMode -and (Get-Date) -gt $script:editUntil) { $editItem.Checked = $false; Set-EditMode $false }
            if ($script:tick % 3 -eq 0 -and (Test-Path $cfgPath) -and (Get-Item $cfgPath).LastWriteTimeUtc -ne $script:cfgStamp) { Log 'config змінено, перезапуск'; Restart-Widget }
            # Win+D піднімає вікно робочого столу над усіма, що лежать знизу: на цей час віджет стає поверх усього
            if (-not $cfg.pinToDesktop -and $script:hwnd) {
                $ds = [DW]::DesktopShown()
                if ($ds -ne $script:deskUp) {
                    $script:deskUp = $ds; $za = $(if ($ds) { [IntPtr](-1) } else { [IntPtr]1 })
                    [void][DW]::SetWindowPos($script:hwnd, $za, 0, 0, 0, 0, 0x13)
                    foreach ($mh in $script:mirrorHandles) { [void][DW]::SetWindowPos($mh, $za, 0, 0, 0, 0, 0x13) }
                }
            }
            if ($script:tick % 10 -eq 0) {
                Update-Battery
                # страховка: віджет має лежати під усіма вікнами; опускаємо лише якщо під ним справді є видиме вікно
                if (-not $cfg.pinToDesktop -and $script:hwnd -and -not $script:deskUp) { foreach ($zh in @($script:hwnd) + @($script:mirrorHandles)) { if ([DW]::HasVisibleBelow($zh)) { [void][DW]::SetWindowPos($zh, [IntPtr]1, 0, 0, 0, 0, 0x13) } } }
            }
            if ($script:tick % 5 -eq 0) { Update-Drives }
            if ($now -ge $script:wxNext -and (Test-Show 'weather')) { Update-Weather }
            Update-ExtraTick $now
        }
        catch { Log "tick: $($_.Exception.Message)" }
    })

# ---------- дублювання на інших моніторах (жива копія тієї ж картинки; її теж можна тягати) ----------
$script:mirrors = [System.Collections.ArrayList]::new(); $script:mirrorHandles = @()
function Update-Mirrors {
    try {
        foreach ($m in $script:mirrors) { $m.Close() }
        $script:mirrors.Clear(); $script:mirrorHandles = @()
        if (-not [bool]$cfg.mirror -or -not $script:hwnd -or $script:editMode) { return }
        $dpi = [VisualTreeHelper]::GetDpi($win).DpiScaleX
        $cur = [System.Windows.Forms.Screen]::FromHandle($script:hwnd)
        $relX = [int]($win.Left * $dpi) - $cur.WorkingArea.Left; $relY = [int]($win.Top * $dpi) - $cur.WorkingArea.Top
        $wpx = [int]($win.ActualWidth * $dpi); $hpx = [int]($win.ActualHeight * $dpi)
        foreach ($scr in [System.Windows.Forms.Screen]::AllScreens) {
            if ($scr.DeviceName -eq $cur.DeviceName) { continue }
            $wa = $scr.WorkingArea
            $x = [int][Math]::Max($wa.Left, [Math]::Min($wa.Left + $relX, $wa.Right - $wpx)); $y = [int][Math]::Max($wa.Top, [Math]::Min($wa.Top + $relY, $wa.Bottom - $hpx))
            $mw = [Window]::new()
            $mw.WindowStyle = 'None'; $mw.AllowsTransparency = $true; $mw.Background = [Brushes]::Transparent
            $mw.ShowInTaskbar = $false; $mw.ShowActivated = $false; $mw.ResizeMode = 'NoResize'
            $mw.WindowStartupLocation = 'Manual'; $mw.Left = $x / $dpi; $mw.Top = $y / $dpi
            $mw.Width = $win.ActualWidth; $mw.Height = $win.ActualHeight; $mw.Opacity = $win.Opacity
            $rect = [System.Windows.Shapes.Rectangle]::new(); $rect.Width = $RootPanel.ActualWidth; $rect.Height = $RootPanel.ActualHeight
            $rect.HorizontalAlignment = 'Left'; $rect.VerticalAlignment = 'Top'; $rect.LayoutTransform = $RootPanel.LayoutTransform
            $vb = [VisualBrush]::new($RootPanel); $vb.Stretch = 'None'; $vb.AlignmentX = 'Left'; $vb.AlignmentY = 'Top'
            $rect.Fill = $vb; $mw.Content = $rect
            $mw.Show()
            $h = [System.Windows.Interop.WindowInteropHelper]::new($mw).Handle
            [void][DW]::SetWindowLong($h, -20, ([DW]::GetWindowLong($h, -20) -bor 0x80 -bor 0x08000000))
            [void][DW]::SetWindowPos($h, [IntPtr]1, $x, $y, $wpx, $hpx, 0x10)
            $mw.Tag = $h
            $mw.add_MouseLeftButtonDown({ param($s, $e) Start-Drag $s ([IntPtr]$s.Tag) })
            $mw.add_MouseMove({ Move-Drag })
            $mw.add_MouseLeftButtonUp({ End-Drag })
            [void]$script:mirrors.Add($mw); $script:mirrorHandles += $h
        }
        Log "mirrors: $($script:mirrors.Count)"
    }
    catch { Log "mirror: $($_.Exception.Message)" }
}
function Move-ToMonitor($target) {
    $cur = [System.Windows.Forms.Screen]::FromHandle($script:hwnd)
    if ($target.DeviceName -eq $cur.DeviceName) { return }
    $dpi = [VisualTreeHelper]::GetDpi($win).DpiScaleX
    $cfg['left'] = [int][Math]::Round((($win.Left * $dpi) - $cur.WorkingArea.Left) / $dpi)
    $cfg['top'] = [int][Math]::Round((($win.Top * $dpi) - $cur.WorkingArea.Top) / $dpi)
    $cfg['monitor'] = $target.DeviceName
    Save-Cfg; Restart-Widget
}

# перерахунок масштабу під висоту екрана після зміни складу віджетів (вертикальний режим)
# коротша колонка добирає висоти: її остання картка розтягується до низу (висоту задає вища колонка).
# Рахуємо природні висоти через Measure без скидання й повторного компонування; $true, якщо щось змінилось.
function Get-ColNat($panel) {
    # природна висота без зміни MinHeight (інакше кожен виклик скидає компонування і це зациклюється):
    # висота вмісту картки + рамка + внутрішні й зовнішні відступи
    $sum = 0.0; $last = $null
    foreach ($c in $panel.Children) {
        if ($c.Visibility -ne 'Visible') { continue }
        $h = $(if ($c.Child) { $c.Child.DesiredSize.Height + $c.Padding.Top + $c.Padding.Bottom + $c.BorderThickness.Top + $c.BorderThickness.Bottom + $c.Margin.Top + $c.Margin.Bottom } else { $c.DesiredSize.Height })
        $sum += $h; $last = @($c, $h)
    }
    @($sum, $last)
}function Update-ColFill {
    if ($isH) { return $false }
    $changed = $false
    $a = Get-ColNat $Stack; $b = Get-ColNat $Stack2
    $short = $null; $diff = 0
    if ($a[0] -lt $b[0] - 1) { $short = $Stack; $diff = $b[0] - $a[0]; $lastInfo = $a[1] }
    elseif ($b[0] -lt $a[0] - 1) { $short = $Stack2; $diff = $a[0] - $b[0]; $lastInfo = $b[1] }
    foreach ($p in $Stack, $Stack2) {
        foreach ($c in $p.Children) {
            $want = 0.0
            if ($p -eq $short -and $lastInfo -and $c -eq $lastInfo[0]) { $want = $lastInfo[1] - $c.Margin.Top - $c.Margin.Bottom + $diff }
            if ([Math]::Abs($c.MinHeight - $want) -gt 0.5) { $c.MinHeight = $want; $changed = $true }
        }
    }
        $changed
}
function Update-Fit {
    if ($isH -or -not $script:hwnd) { return }
    foreach ($c in $Stack2.Children) { $c.MinHeight = 0 }
    foreach ($c in $Stack.Children) { $c.MinHeight = 0 }
    $script:inFit = $true   # зміни розміру, які викликає сама підгонка, не повинні запускати її знову
    $dpi = [VisualTreeHelper]::GetDpi($win).DpiScaleX
    $wa = [System.Windows.Forms.Screen]::FromHandle($script:hwnd).WorkingArea
    $RootPanel.LayoutTransform = [Transform]::Identity
    $win.Width = Get-WinWidth; $win.UpdateLayout()
    $script:fitH = $RootPanel.ActualHeight
    $hpx = [int]($win.ActualHeight * $dpi)
    $availH = $wa.Bottom - [int]($win.Top * $dpi) - [int](14 * $dpi)
    if ($hpx -gt $availH -and $availH -gt 300) {
        $sc = $availH / $hpx
        $RootPanel.LayoutTransform = [ScaleTransform]::new($sc, $sc)
        $win.Width = $win.Width * $sc; $win.UpdateLayout()
        $script:fitH = $RootPanel.ActualHeight   # висота ПІСЛЯ масштабу, інакше SizeChanged зациклює підгонку
        Log "refit: scale=$([Math]::Round($sc,2))"
    }
    $script:fitH = $RootPanel.ActualHeight
    $script:inFit = $false
    [void](Update-ColFill)
}
# висота вмісту змінилась (диски, події, віджети, підключили флешку...) - підганяємо масштаб заново
$script:fitH = 0
# зміна висоти лише лівої колонки (прийшов новий текст тощо): перерахувати заповнення
$script:fillBusy = $false
$colFillHandler = { if ($script:placed -and -not $isH -and -not $script:fillBusy) { $script:fillBusy = $true; [void]$win.Dispatcher.BeginInvoke([Action] { try { if (Update-ColFill) { Update-Mirrors } } finally { $script:fillBusy = $false } }) } }
$Stack2.add_SizeChanged($colFillHandler); $Stack.add_SizeChanged($colFillHandler)
$RootPanel.add_SizeChanged({ if ($script:placed -and -not $script:inFit -and [Math]::Abs($RootPanel.ActualHeight - $script:fitH) -gt 1) { [void]$win.Dispatcher.BeginInvoke([Action] { Update-Fit; Update-Mirrors }) } })
# ---------- посадка на робочий стіл ----------
$script:placed = $false
$win.Add_ContentRendered({
        if ($script:placed) { return }
        $script:placed = $true
        try {
            $hwnd = [System.Windows.Interop.WindowInteropHelper]::new($win).Handle; $script:hwnd = $hwnd
            $dpi = [VisualTreeHelper]::GetDpi($win).DpiScaleX
            $scr = [System.Windows.Forms.Screen]::AllScreens | Where-Object { $_.DeviceName -eq $cfg['monitor'] } | Select-Object -First 1
            if (-not $scr) { $scr = [System.Windows.Forms.Screen]::PrimaryScreen }
            $wa = $scr.WorkingArea
            $wpx = [int]($win.ActualWidth * $dpi); $hpx = [int]($win.ActualHeight * $dpi)
            # вертикальний режим: не вилазити за низ екрана (малий монітор) - стискаємо весь стовпчик, лишаємо ~14 px знизу
            if (-not $isH) {
                $availH = ($wa.Bottom - $wa.Top) - [int]($cfg.top * $dpi) - [int](14 * $dpi)
                if ($hpx -gt $availH -and $availH -gt 300) {
                    $sc = $availH / $hpx
                    $RootPanel.LayoutTransform = [ScaleTransform]::new($sc, $sc)
                    $win.Width = $win.Width * $sc; $win.UpdateLayout()
                    $wpx = [int]($win.ActualWidth * $dpi); $hpx = [int]($win.ActualHeight * $dpi)
                    Log "fit: scale=$([Math]::Round($sc,2))"
                }
            }
            $x = $wa.Right - $wpx - [int]($cfg.right * $dpi); $y = $wa.Top + [int]($cfg.top * $dpi)
            if ($null -ne $cfg.left) { $x = $wa.Left + [int]($cfg.left * $dpi) }
            $x = [Math]::Max($wa.Left, [Math]::Min($x, $wa.Right - $wpx)); $y = [Math]::Max($wa.Top, [Math]::Min($y, $wa.Bottom - $hpx))
            # не показувати в Alt+Tab, не брати фокус
            $ex = [DW]::GetWindowLong($hwnd, -20)
            [void][DW]::SetWindowLong($hwnd, -20, ($ex -bor 0x80 -bor 0x08000000))
            $pinned = $false
            if ($cfg.pinToDesktop) {
                $ww = [DW]::FindWorkerW()
                if ($ww -ne [IntPtr]::Zero) {
                    $st = [DW]::GetWindowLong($hwnd, -16)
                    [void][DW]::SetWindowLong($hwnd, -16, (($st -band (-bnot 0x80000000)) -bor 0x40000000))
                    [void][DW]::SetParent($hwnd, $ww)
                    [void][DW]::SetWindowPos($hwnd, [IntPtr]::Zero, $x, $y, $wpx, $hpx, 0x10 -bor 0x40)
                    $pinned = $true
                }
            }
            if (-not $pinned) { [void][DW]::SetWindowPos($hwnd, [IntPtr]1, $x, $y, $wpx, $hpx, 0x10 -bor 0x40) }
            $script:fitH = $RootPanel.ActualHeight
            [void](Update-ColFill)
            Log "placed x=$x y=$y w=$wpx h=$hpx dpi=$dpi pinned=$pinned"
            Update-Mirrors
        }
        catch { Log "place: $($_.Exception.Message)" }
    })

# ---------- перетягування мишею з прилипанням до сітки і країв екрана ----------
$script:drag = $null
function Start-Drag($src, [IntPtr]$hw) {
    if ([bool]$cfg.locked) { return }
    try {
        $dpi = [VisualTreeHelper]::GetDpi($win).DpiScaleX
        $p = [System.Windows.Forms.Cursor]::Position
        $scrN = [System.Windows.Forms.Screen]::FromHandle($hw)
        $script:drag = @{ cx = $p.X; cy = $p.Y; x = [int]($src.Left * $dpi); y = [int]($src.Top * $dpi); w = [int]($win.ActualWidth * $dpi); h = [int]($win.ActualHeight * $dpi); dpi = $dpi
            wa = $scrN.WorkingArea; hwnd = $hw; src = $src; mirror = ($src -ne $win) }
        $script:drag.nx = $script:drag.x; $script:drag.ny = $script:drag.y; $script:drag.scr = $scrN.DeviceName
        [void]$src.CaptureMouse()
    }
    catch { Log "dragstart: $($_.Exception.Message)" }
}
function Move-Drag {
    if (-not $script:drag) { return }
    try {
        $d = $script:drag; $p = [System.Windows.Forms.Cursor]::Position
        $scr = [System.Windows.Forms.Screen]::FromPoint($p); $wa = $scr.WorkingArea; $d.wa = $wa; $d.scr = $scr.DeviceName
        $nx = $d.x + $p.X - $d.cx; $ny = $d.y + $p.Y - $d.cy
        $g = [double]$cfg.grid * $d.dpi; $th = [double]$cfg.snap * $d.dpi
        if ($g -gt 0) { $nx = $wa.Left + [Math]::Round(($nx - $wa.Left) / $g) * $g; $ny = $wa.Top + [Math]::Round(($ny - $wa.Top) / $g) * $g }
        if ($th -gt 0) {
            if ([Math]::Abs($nx - $wa.Left) -lt $th) { $nx = $wa.Left }
            if ([Math]::Abs($nx + $d.w - $wa.Right) -lt $th) { $nx = $wa.Right - $d.w }
            if ([Math]::Abs($ny - $wa.Top) -lt $th) { $ny = $wa.Top }
            if ([Math]::Abs($ny + $d.h - $wa.Bottom) -lt $th) { $ny = $wa.Bottom - $d.h }
        }
        $nx = [int][Math]::Max($wa.Left, [Math]::Min($nx, $wa.Right - $d.w)); $ny = [int][Math]::Max($wa.Top, [Math]::Min($ny, $wa.Bottom - $d.h))
        $d.nx = $nx; $d.ny = $ny
        [void][DW]::SetWindowPos($d.hwnd, [IntPtr]::Zero, $nx, $ny, 0, 0, 0x15)
    }
    catch { Log "dragmove: $($_.Exception.Message)" }
}
function End-Drag {
    if (-not $script:drag) { return }
    try {
        $d = $script:drag; $script:drag = $null; $d.src.ReleaseMouseCapture()
        Log "drag$(if ($d.mirror) { '(mirror)' }) start=($($d.x),$($d.y)) end=($($d.nx),$($d.ny)) screen=$($d.scr)"
        # дублікат перетягнули: справжнє вікно їде на те саме місце
        if ($d.mirror) { [void][DW]::SetWindowPos($script:hwnd, [IntPtr]::Zero, $d.nx, $d.ny, 0, 0, 0x15) }
        $cfg['monitor'] = $d.scr
        $cfg['left'] = [int][Math]::Round(($d.nx - $d.wa.Left) / $d.dpi)
        $cfg['top'] = [int][Math]::Round(($d.ny - $d.wa.Top) / $d.dpi)
        Save-Cfg
        if (-not $cfg.pinToDesktop) { [void][DW]::SetWindowPos($script:hwnd, [IntPtr]1, 0, 0, 0, 0, 0x13) }
        if ($d.mirror) { [void]$win.Dispatcher.BeginInvoke([Action] { Update-Mirrors }) } else { Update-Mirrors }
    }
    catch { Log "dragend: $($_.Exception.Message)" }
}
$win.Add_MouseLeftButtonDown({ Start-Drag $win $script:hwnd })
$win.Add_MouseMove({ Move-Drag })
$win.Add_MouseLeftButtonUp({ End-Drag })# ---------- режим редагування: перетягування карток мишею ----------
# Вмикається в меню «Вигляд» > «Перетягувати картки». Дублікати на інших моніторах на цей час закриваються;
# тягни картку на іншу: синя половинка показує, куди вона стане (до / після). Кинути в порожню колонку - у кінець.
# Само вимикається через 2 хв без дій.
$script:editMode = $false; $script:cdrag = $null; $script:editUntil = [datetime]::MinValue
$script:cardKeys = @{}
foreach ($k in $script:cardMap.Keys) { $script:cardKeys[$script:cardMap[$k][1]] = $k }
function Clear-DropHl {
    $d = $script:cdrag; if (-not $d -or -not $d.hl) { return }
    if ($null -ne $d.hlBg) { $d.hl.Background = $d.hlBg } else { $d.hl.ClearValue($(if ($d.hl -is [Border]) { [Border]::BackgroundProperty } else { [System.Windows.Controls.Panel]::BackgroundProperty })) }
    $d.hl = $null; $d.hlBg = $null
}
function Set-DropHl($card, [bool]$before) {
    $d = $script:cdrag
    if ($d.hl -ne $card) { Clear-DropHl; $d.hl = $card; $d.hlBg = $card.Background }
    $base = $(if ($d.hlBg -is [SolidColorBrush]) { $d.hlBg.Color } else { [Color]::FromArgb(0xC0, 0x12, 0x1C, 0x27) })
    $acc = [Color]::FromArgb(0xB0, 0x4D, 0xA3, 0xFF)
    $gb = [LinearGradientBrush]::new(); $gb.StartPoint = [Point]::new(0, 0); $gb.EndPoint = $(if ($isH) { [Point]::new(1, 0) } else { [Point]::new(0, 1) })
    $ca = $(if ($before) { $acc } else { $base }); $cb = $(if ($before) { $base } else { $acc })
    foreach ($st in @(@($ca, 0.0), @($ca, 0.5), @($cb, 0.5), @($cb, 1.0))) { [void]$gb.GradientStops.Add([GradientStop]::new($st[0], $st[1])) }
    $card.Background = $gb
}
# що під мишею: картка (до/після) або порожня колонка
function Get-DropTarget {
    $pt = [System.Windows.Input.Mouse]::GetPosition($RootPanel)
    foreach ($k in $script:order) {
        if ($k -eq $script:cdrag.key) { continue }
        $c = $script:cardMap[$k][1]; if ($c.Visibility -ne 'Visible' -or $c.ActualWidth -le 0) { continue }
        $r = $c.TransformToVisual($RootPanel).TransformBounds([Rect]::new(0, 0, $c.ActualWidth, $c.ActualHeight))
        if ($r.Contains($pt)) { return @{ key = $k; card = $c; before = $(if ($isH) { $pt.X -lt $r.Left + $r.Width / 2 } else { $pt.Y -lt $r.Top + $r.Height / 2 }) } }
    }
    foreach ($pn in @(@($Stack2, 'c2'), @($Stack, 'c1'))) {
        $p = $pn[0]; if ($p.ActualWidth -le 0 -or $p.ActualHeight -le 0) { continue }
        $r = $p.TransformToVisual($RootPanel).TransformBounds([Rect]::new(0, 0, $p.ActualWidth, $p.ActualHeight))
        if ($r.Contains($pt)) { return @{ key = $null; col = $pn[1] } }
    }
    $null
}
function Test-HasLeftCol { foreach ($q in $script:cardMap.Keys) { if ((Get-CardCol $q) -eq 'c2' -and $script:cardMap[$q][1].Visibility -eq 'Visible') { return $true } }; $false }
function Complete-CardDrop($t) {
    $k = $script:cdrag.key; $hadLeft = Test-HasLeftCol
    $script:order.Remove($k)
    if ($t.key) {
        $ti = $script:order.IndexOf($t.key); $ins = $(if ($t.before) { $ti } else { $ti + 1 })
        $script:sideMap[$k] = $(if ((Get-CardCol $t.key) -eq 'c2') { 'left' } else { 'right' })
    }
    else {
        $script:sideMap[$k] = $(if ($t.col -eq 'c2') { 'left' } else { 'right' })
        $ins = 0; for ($i = 0; $i -lt $script:order.Count; $i++) { if ((Get-CardCol $script:order[$i]) -eq $t.col) { $ins = $i + 1 } }
    }
    $script:order.Insert($ins, $k)
    foreach ($q in $script:cardMap.Keys) { if (-not $script:sideMap.ContainsKey($q)) { $script:sideMap[$q] = $(if ((Get-CardCol $q) -eq 'c2') { 'left' } else { 'right' }) } }
    Save-Placement
    foreach ($q in $script:sideItems.Keys) { $it = $script:sideItems[$q]; $it.Checked = ((Get-CardCol ($q.Split('|')[0])) -eq $(if ($q.Split('|')[1] -eq 'left') { 'c2' } else { 'c1' })) }
    if ($hadLeft -ne (Test-HasLeftCol)) { Restart-Widget; return }
    Set-CardOrder; $win.UpdateLayout(); Update-Fit; Update-OrdMenu $null
}
function Set-EditMode([bool]$on) {
    $script:editMode = $on; $script:cdrag = $null
    $script:editUntil = (Get-Date).AddMinutes(2)
    foreach ($k in $script:cardMap.Keys) { $c = $script:cardMap[$k][1]; $c.Opacity = 1; Set-CardWarn $c ([int]$script:warnWant[$c]) }
    Update-Mirrors
    Log "edit mode: $on"
}
foreach ($k in $script:cardMap.Keys) {
    $cd = $script:cardMap[$k][1]
    $cd.add_PreviewMouseLeftButtonDown({ param($s, $e)
            if (-not $script:editMode) { return }
            $e.Handled = $true; $script:editUntil = (Get-Date).AddMinutes(2)
            $script:cdrag = @{ key = $script:cardKeys[$s]; hl = $null; hlBg = $null; src = $s }
            $s.Opacity = 0.5; [void]$s.CaptureMouse()
        })
    $cd.add_MouseMove({ param($s, $e)
            if (-not $script:cdrag -or $script:cdrag.src -ne $s) { return }
            try {
                $t = Get-DropTarget
                if ($t -and $t.key) { Set-DropHl $t.card $t.before } else { Clear-DropHl }
            }
            catch { Log "cardmove: $($_.Exception.Message)" }
        })
    $cd.add_MouseLeftButtonUp({ param($s, $e)
            if (-not $script:cdrag -or $script:cdrag.src -ne $s) { return }
            try {
                $t = Get-DropTarget
                Clear-DropHl; $s.ReleaseMouseCapture(); $s.Opacity = 1
                if ($t) { Complete-CardDrop $t }
                $script:cdrag = $null
            }
            catch { Log "carddrop: $($_.Exception.Message)"; $script:cdrag = $null; $s.Opacity = 1 }
        })
}

# ---------- значок у треї ----------
$ni = [System.Windows.Forms.NotifyIcon]::new()
$iconPath = Join-Path $root 'icon.ico'
$ni.Icon = if (Test-Path $iconPath) { $sz = [System.Windows.Forms.SystemInformation]::SmallIconSize; [System.Drawing.Icon]::new($iconPath, $sz.Width, $sz.Height) } else { [System.Drawing.SystemIcons]::Application }
$ni.Text = 'Віджети на робочому столі'; $ni.Visible = $true
$menu = [System.Windows.Forms.ContextMenuStrip]::new()
# «Оновити все»: погода, події календаря, світло (графік і стан з каналу), усі додаткові картки, диски й батарея
$menu.Items.Add('Оновити все').add_Click({
        $nw = Get-Date
        $script:wxNext = $nw; $script:evNext = $nw; $script:lightFetchAt = $nw; $script:lightChAt = $nw
        foreach ($k in @($script:extraNext.Keys)) { $script:extraNext[$k] = $nw }
        foreach ($fn in 'Update-Light', 'Update-Battery', 'Update-Stats', 'Update-Drives', 'Update-Calendar') { try { & $fn } catch { Log "refresh ${fn}: $($_.Exception.Message)" } }
        Log 'refresh all'
    }) | Out-Null
$cfgItem = [System.Windows.Forms.ToolStripMenuItem]::new('Відкрити config.json'); $cfgItem.add_Click({ Start-Process notepad.exe $cfgPath })
function Restart-Widget {
    $script:mutex.ReleaseMutex(); $ni.Visible = $false
    Start-Process (Get-Process -Id $PID).Path -ArgumentList '-STA', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', "`"$PSCommandPath`""
    [Application]::Current.Shutdown()
}
$script:allScr = @([System.Windows.Forms.Screen]::AllScreens)
if ($script:allScr.Count -gt 1) {
    $monMenu = [System.Windows.Forms.ToolStripMenuItem]::new('Монітор')
    $monSubs = [System.Collections.ArrayList]::new()
    $dupItem = [System.Windows.Forms.ToolStripMenuItem]::new('Дублювати'); $dupItem.Tag = ''
    [void]$monMenu.DropDownItems.Add($dupItem); [void]$monSubs.Add($dupItem)
    $curDev = [string]$cfg['monitor']; if (-not ($script:allScr | Where-Object { $_.DeviceName -eq $curDev })) { $curDev = [System.Windows.Forms.Screen]::PrimaryScreen.DeviceName }
    $names = @('Основний', 'Другий', 'Третій', 'Четвертий')
    $ordered = @($script:allScr | Where-Object { $_.Primary }) + @($script:allScr | Where-Object { -not $_.Primary })
    for ($k = 0; $k -lt $ordered.Count; $k++) {
        $mi = [System.Windows.Forms.ToolStripMenuItem]::new($(if ($k -lt $names.Count) { $names[$k] } else { "Монітор $($k + 1)" }))
        $mi.Tag = $ordered[$k].DeviceName
        [void]$monMenu.DropDownItems.Add($mi); [void]$monSubs.Add($mi)
    }
    $script:monSubs = $monSubs
    foreach ($mi in $monSubs) {
        $mi.Checked = $(if ($cfg.mirror) { $mi.Tag -eq '' } else { $mi.Tag -eq $curDev })
        $mi.add_Click({ param($s, $e)
            $dev = [string]$s.Tag
            if ($dev -eq '') { $cfg['mirror'] = $true; Save-Cfg; Update-Mirrors }
            else {
                $cfg['mirror'] = $false; Save-Cfg
                $tg = $script:allScr | Where-Object { $_.DeviceName -eq $dev } | Select-Object -First 1
                if ($tg) { Move-ToMonitor $tg }
                Update-Mirrors
            }
            foreach ($x in $script:monSubs) { $x.Checked = ($x.Tag -eq $s.Tag) }
        })
    }
    }
$listMenu = [System.Windows.Forms.ToolStripMenuItem]::new('Які диски показувати')
$listSubs = @{}
foreach ($opt in @(@('all', 'Усі диски'), @('removable', 'Лише змінні (USB, SD)'))) {
    $si = [System.Windows.Forms.ToolStripMenuItem]::new($opt[1]); $si.Tag = $opt[0]; $si.Checked = (([string]$cfg.drivesShow).ToLower() -eq $opt[0]) -or ($opt[0] -eq 'all' -and ([string]$cfg.drivesShow).ToLower() -ne 'removable')
    $si.add_Click({ param($s, $e) $cfg['drivesShow'] = [string]$s.Tag; Save-Cfg; foreach ($x in $script:listSubs.Values) { $x.Checked = ($x.Tag -eq $s.Tag) }; Update-Drives })
    [void]$listMenu.DropDownItems.Add($si); $listSubs[$opt[0]] = $si
}
$script:listSubs = $listSubs
$ledMenu = [System.Windows.Forms.ToolStripMenuItem]::new('Лампочки активності')
$ledSubs = @{}
foreach ($opt in @(@('all', 'Усі диски'), @('removable', 'Лише змінні (USB, SD)'), @('off', 'Вимкнено'))) {
    $si = [System.Windows.Forms.ToolStripMenuItem]::new($opt[1]); $si.Tag = $opt[0]; $si.Checked = ((Get-LedMode) -eq $opt[0])
    $si.add_Click({ param($s, $e) $cfg['diskLeds'] = [string]$s.Tag; Save-Cfg; foreach ($x in $script:ledSubs.Values) { $x.Checked = ($x.Tag -eq $s.Tag) }; Set-DiskLeds })
    [void]$ledMenu.DropDownItems.Add($si); $ledSubs[$opt[0]] = $si
}
$script:ledSubs = $ledSubs
# клік по картці: вмикає/вимикає її (галочка), підменю - порядок і колонка
$showHandler = { param($s, $e)
    $k = [string]$s.Tag
    $sh = [ordered]@{}; foreach ($kk in $script:cardMap.Keys) { $sh[$kk] = (Test-Show $kk) }
    $sh[$k] = [bool]$s.Checked; $cfg['show'] = $sh; Save-Cfg
    $script:cardMap[$k][1].Visibility = $(if ($s.Checked) { 'Visible' } else { 'Collapsed' })
    if ($s.Checked) {
        switch ($k) { 'weather' { $script:wxNext = Get-Date } 'light' { $script:lightFetchAt = Get-Date; Update-Light } 'battery' { Update-Battery } 'gauges' { Update-Stats } }
        if ($script:extraNext.ContainsKey($k)) { $script:extraNext[$k] = Get-Date }
    }
    $win.UpdateLayout(); Update-Fit; Update-Mirrors
}
$ordMenu = [System.Windows.Forms.ToolStripMenuItem]::new('Віджети')
$script:sideItems = @{}; $script:ordItems = @{}
function Update-OrdMenu($reopen) {
    # порядок пунктів як на екрані: спершу головна (права колонка / верхній ряд), лінія, потім другорядна (ліва / нижній ряд)
    $dd = $ordMenu.DropDownItems
    while ($dd.Count -gt 0) { $dd.RemoveAt($dd.Count - 1) }
    $cols = @('c1', 'c2')
    $all = @($script:order) + @($script:cardMap.Keys | Where-Object { $script:order -notcontains $_ })
    $n = 0
    foreach ($cc in $cols) {
        $part = @($all | Where-Object { $script:ordItems.ContainsKey($_) -and (Get-CardCol $_) -eq $cc })
        if ($part.Count -gt 0 -and $n -gt 0) { [void]$dd.Add([System.Windows.Forms.ToolStripSeparator]::new()) }
        foreach ($k2 in $part) { [void]$dd.Add($script:ordItems[$k2]); $n++ }
    }
    if ($reopen -and $script:ordItems.ContainsKey($reopen)) { $script:ordItems[$reopen].ShowDropDown() }
}
foreach ($k in $script:cardMap.Keys) {
    $oi = [System.Windows.Forms.ToolStripMenuItem]::new($script:cardMap[$k][0]); $oi.Tag = $k; $script:ordItems[$k] = $oi
    foreach ($dir in @(@(-1, [string][char]0x25B2 + ' Вище'), @(1, [string][char]0x25BC + ' Нижче'))) {
        $di = [System.Windows.Forms.ToolStripMenuItem]::new($dir[1]); $di.Tag = "$k|$($dir[0])"
        $di.add_Click({ param($s, $e)
                $kk, $dd = ([string]$s.Tag).Split('|'); $i = $script:order.IndexOf($kk); $j = $i + [int]$dd
                while ($j -ge 0 -and $j -lt $script:order.Count -and (Get-CardCol $script:order[$j]) -ne (Get-CardCol $kk)) { $j += [int]$dd }
                if ($j -lt 0 -or $j -ge $script:order.Count) { return }
                $script:order.RemoveAt($i); $script:order.Insert($j, $kk)
                Save-Placement
                Set-CardOrder; $win.UpdateLayout(); Update-Fit; Update-Mirrors; Update-OrdMenu $kk
            })
        [void]$oi.DropDownItems.Add($di)
    }
    if ($true) {
        [void]$oi.DropDownItems.Add([System.Windows.Forms.ToolStripSeparator]::new())
        foreach ($sd in $(if ($isH) { @(@('right', [string][char]0x25B2 + ' У верхній ряд'), @('left', [string][char]0x25BC + ' У нижній ряд')) } else { @(@('left', [string][char]0x25C0 + ' У ліву колонку'), @('right', [string][char]0x25B6 + ' У праву колонку')) })) {
            $si2 = [System.Windows.Forms.ToolStripMenuItem]::new($sd[1]); $si2.Tag = "$k|$($sd[0])"
            $si2.Checked = ((Get-CardCol $k) -eq $(if ($sd[0] -eq 'left') { 'c2' } else { 'c1' }))
            $si2.add_Click({ param($s, $e)
                    $kk, $sv = ([string]$s.Tag).Split('|')
                    $want = $(if ($sv -eq 'left') { 'c2' } else { 'c1' })
                    if ((Get-CardCol $kk) -eq $want) { return }
                    $hadLeft = $false; foreach ($q in $script:cardMap.Keys) { if ((Get-CardCol $q) -eq 'c2' -and $script:cardMap[$q][1].Visibility -eq 'Visible') { $hadLeft = $true; break } }
                    foreach ($q in $script:cardMap.Keys) { $script:sideMap[$q] = $(if ((Get-CardCol $q) -eq 'c2') { 'left' } else { 'right' }) }
                    $script:sideMap[$kk] = $sv; Save-Placement
                    foreach ($q in $script:sideItems.Keys) { $it = $script:sideItems[$q]; $it.Checked = ((Get-CardCol ($q.Split('|')[0])) -eq $(if ($q.Split('|')[1] -eq 'left') { 'c2' } else { 'c1' })) }
                    $hasLeft = $false; foreach ($q in $script:cardMap.Keys) { if ((Get-CardCol $q) -eq 'c2' -and $script:cardMap[$q][1].Visibility -eq 'Visible') { $hasLeft = $true; break } }
                    if ($hadLeft -ne $hasLeft) { Restart-Widget; return }
                    Set-CardOrder; $win.UpdateLayout(); Update-Fit; Update-Mirrors; Update-OrdMenu $kk
                })
            $script:sideItems["$k|$($sd[0])"] = $si2
            [void]$oi.DropDownItems.Add($si2)
        }
    }
}
Update-OrdMenu $null
foreach ($oi3 in $script:ordItems.Values) { $oi3.CheckOnClick = $true; $oi3.Checked = (Test-Show ([string]$oi3.Tag)); $oi3.add_Click($showHandler) }
$lockItem = [System.Windows.Forms.ToolStripMenuItem]::new('Заблокувати позицію'); $lockItem.CheckOnClick = $true; $lockItem.Checked = [bool]$cfg.locked
$lockItem.ToolTipText = 'Вимкнути перетягування віджета мишею'
$lockItem.add_Click({ $cfg['locked'] = [bool]$lockItem.Checked; Save-Cfg })
function Switch-Layout {
    # позиція запам'ятовується окремо для кожного режиму (layoutPos), тож перемикання її не губить
    $curL = $(if ($isH) { 'horizontal' } else { 'vertical' }); $newL = $(if ($isH) { 'vertical' } else { 'horizontal' })
    $lp = [ordered]@{}; $old = $cfg['layoutPos']
    if ($old -is [System.Collections.IDictionary]) { foreach ($kk in $old.Keys) { $lp[$kk] = $old[$kk] } } elseif ($old) { foreach ($pp in $old.PSObject.Properties) { $lp[$pp.Name] = $pp.Value } }
    $lp[$curL] = [ordered]@{ left = $cfg['left']; top = $cfg['top']; monitor = $cfg['monitor'] }
    $sv = $lp[$newL]
    $cfg['layout'] = $newL
    if ($sv -and $null -ne $sv.top) {
        if ($null -ne $sv.left) { $cfg['left'] = [int]$sv.left } else { $cfg.Remove('left') }
        $cfg['top'] = [int]$sv.top
        if ($sv.monitor) { $cfg['monitor'] = [string]$sv.monitor }
    }
    else { $cfg.Remove('left'); $cfg['top'] = 8 }
    $cfg['layoutPos'] = $lp
    Save-Cfg
    Restart-Widget
}
$modeMenu = [System.Windows.Forms.ToolStripMenuItem]::new('Режим')
foreach ($mo in @(@('vertical', 'Вертикальний'), @('horizontal', 'Горизонтальний'))) {
    $mi = [System.Windows.Forms.ToolStripMenuItem]::new($mo[1]); $mi.Tag = $mo[0]; $mi.Checked = (($mo[0] -eq 'horizontal') -eq [bool]$isH)
    $mi.ToolTipText = 'Віджет перезапуститься'
    $mi.add_Click({ param($s, $e) if ((([string]$s.Tag) -eq 'horizontal') -ne [bool]$isH) { Switch-Layout } })
    [void]$modeMenu.DropDownItems.Add($mi)
}
$editItem = [System.Windows.Forms.ToolStripMenuItem]::new('Перетягувати картки'); $editItem.CheckOnClick = $true
$editItem.ToolTipText = 'Тягни картки мишею: порядок і колонки запишуться самі. Дублікати на інших моніторах на цей час вимикаються'
$editItem.add_Click({ Set-EditMode ([bool]$editItem.Checked) })
$viewMenu = [System.Windows.Forms.ToolStripMenuItem]::new('Вигляд')
[void]$viewMenu.DropDownItems.Add($modeMenu); [void]$viewMenu.DropDownItems.Add($ordMenu)
if ($monMenu) { [void]$viewMenu.DropDownItems.Add($monMenu) }
[void]$viewMenu.DropDownItems.Add([System.Windows.Forms.ToolStripSeparator]::new()); [void]$viewMenu.DropDownItems.Add($editItem)
$diskMenu = [System.Windows.Forms.ToolStripMenuItem]::new('Диски')
[void]$diskMenu.DropDownItems.Add($listMenu); [void]$diskMenu.DropDownItems.Add($ledMenu)
$restItem = [System.Windows.Forms.ToolStripMenuItem]::new('Перезапустити'); $restItem.add_Click({ Restart-Widget })
$exitItem = [System.Windows.Forms.ToolStripMenuItem]::new('Вийти'); $exitItem.add_Click({ $ni.Visible = $false; [Application]::Current.Shutdown() })
$menu.ShowItemToolTips = $true
foreach ($mit in @($viewMenu, $diskMenu, $lockItem, [System.Windows.Forms.ToolStripSeparator]::new(), $cfgItem, $restItem, [System.Windows.Forms.ToolStripSeparator]::new(), $exitItem)) { [void]$menu.Items.Add($mit) }
[void]$menu.Items.Insert(1, [System.Windows.Forms.ToolStripSeparator]::new())
# значки біля карток у меню
$script:iconMap = @{ clock = '🕒'; light = '💡'; weather = '⛅'; calendar = '📅'; date = '📜'; battery = '🔋'; gauges = '📊'; drives = '💾'
    alert = '🚨'; air = '🍃'; rates = '💰'; net = '🌐'; moon = '🌙'; phone = '📱'; space = '☀'; procs = '⚙'; hist = '🔬'; media = '🎵'; tv = '📺' }
function New-MenuIcon([string]$ch) {
    # кольорові значки Twemoji з папки icons (CC-BY 4.0); якщо файлу нема - чорно-біле емодзі через WPF
    $png = Join-Path (Join-Path $PSScriptRoot 'icons') ([char]::ConvertToUtf32($ch, 0).ToString('x') + '.png')
    if (Test-Path -LiteralPath $png) {
        try {
            $src = [System.Drawing.Bitmap]::new([System.IO.MemoryStream]::new([System.IO.File]::ReadAllBytes($png)))
            $dst = [System.Drawing.Bitmap]::new(16, 16); $gr = [System.Drawing.Graphics]::FromImage($dst)
            $gr.InterpolationMode = 'HighQualityBicubic'; $gr.SmoothingMode = 'HighQuality'; $gr.DrawImage($src, 0, 0, 16, 16); $gr.Dispose(); $src.Dispose()
            return $dst
        }
        catch { }
    }
    $tb = [System.Windows.Controls.TextBlock]::new(); $tb.Text = $ch; $tb.FontFamily = [System.Windows.Media.FontFamily]::new('Segoe UI Emoji'); $tb.FontSize = 13
    $tb.Foreground = [Brushes]::Black; $tb.Width = 18; $tb.Height = 18; $tb.TextAlignment = 'Center'
    $tb.Measure([Size]::new(18, 18)); $tb.Arrange([Rect]::new(0, 0, 18, 18)); $tb.UpdateLayout()
    $rtb = [System.Windows.Media.Imaging.RenderTargetBitmap]::new(18, 18, 96, 96, [System.Windows.Media.PixelFormats]::Pbgra32); $rtb.Render($tb)
    $enc = [System.Windows.Media.Imaging.PngBitmapEncoder]::new(); $enc.Frames.Add([System.Windows.Media.Imaging.BitmapFrame]::Create($rtb))
    $ms = [System.IO.MemoryStream]::new(); $enc.Save($ms); $ms.Position = 0
    return [System.Drawing.Bitmap]::new($ms)
}
try {
    $icoCache = @{}
    $keys = @($script:cardMap.Keys)
    $setIco = {
        param($item, $k)
        $g = $script:iconMap[$k]; if (-not $g) { $g = $script:iconMap[($k -replace '\d+$', '')] }
        if (-not $g) { return }
        if (-not $icoCache.ContainsKey($g)) { $icoCache[$g] = New-MenuIcon $g }
        $item.Image = $icoCache[$g]
    }
    foreach ($ok in $script:ordItems.Keys) { & $setIco $script:ordItems[$ok] $ok }
}
catch { Log "menu icons: $($_.Exception.Message)" }
# кроки Вище/Нижче, колонка й галочки «Показувати віджети» не закривають меню: можна клацати кілька разів поспіль
$script:keepUntil = [datetime]::MinValue
$keepHandler = { $script:keepUntil = (Get-Date).AddMilliseconds(400) }
$closingHandler = { param($s, $e) if ($e.CloseReason -eq 'ItemClicked' -and (Get-Date) -lt $script:keepUntil) { $e.Cancel = $true } }
$keepDrops = @($menu, $viewMenu.DropDown, $ordMenu.DropDown)
foreach ($oi2 in $script:ordItems.Values) {
    $keepDrops += $oi2.DropDown; $oi2.add_MouseDown($keepHandler)
    foreach ($ki in $oi2.DropDownItems) { if ($ki -is [System.Windows.Forms.ToolStripMenuItem]) { $ki.add_MouseDown($keepHandler) } }
}
foreach ($kd in $keepDrops) { $kd.add_Closing($closingHandler) }
$ni.ContextMenuStrip = $menu

# ---------- старт ----------
Update-Calendar; Update-Stats; Update-Battery; Update-Drives; Read-EventCache
if (Test-Path $wxCache) { try { Show-Weather (Get-Content $wxCache -Raw -Encoding utf8 | ConvertFrom-Json) } catch { Log "cache: $($_.Exception.Message)" } }
$timer.Start()
$app = [Application]::new()
$app.ShutdownMode = 'OnExplicitShutdown'
try { [void]$app.Run($win) } finally { $ni.Visible = $false; $ni.Dispose() }






































