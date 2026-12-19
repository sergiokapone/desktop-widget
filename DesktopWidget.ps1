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
# Windows PowerShell 5.1: вмикаємо TLS 1.2 і підміняємо відсутній Start-ThreadJob на Start-Job
try { [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.ServicePointManager]::SecurityProtocol -bor [System.Net.SecurityProtocolType]::Tls12 } catch { }
if (-not (Get-Command Start-ThreadJob -ErrorAction SilentlyContinue)) {
    function Start-ThreadJob {
        param([scriptblock]$ScriptBlock, [object[]]$ArgumentList)
        Start-Job -InitializationScript { try { [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.ServicePointManager]::SecurityProtocol -bor [System.Net.SecurityProtocolType]::Tls12 } catch { } } -ScriptBlock $ScriptBlock -ArgumentList $ArgumentList
    }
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
    alertRegion = 'м. Київ'; alertSeconds = 60; alertToken = ''; airMinutes = 30; rates = @('USD', 'EUR'); ratesMinutes = 60; pingHost = '1.1.1.1'
    adbPath = ''; scrcpyPath = ''; phoneName = ''; phoneIp = ''; phoneMinutes = 2; tvIp = ''; tvScript = ''
    show = [ordered]@{ clock = $true; weather = $true; calendar = $true; date = $true; battery = $true; light = $true; gauges = $true; drives = $true }
}
$script:cfgCorrupt = $false
if (Test-Path $cfgPath) {
    try {
        $u = Get-Content $cfgPath -Raw -Encoding utf8 | ConvertFrom-Json
        foreach ($p in $u.PSObject.Properties) { $cfg[$p.Name] = $p.Value }
    }
    catch { $script:cfgCorrupt = $true; Log "config.json помилка розбору (використано типові): $($_.Exception.Message)" }
}
else { $cfg | ConvertTo-Json -Depth 6 | Set-Content $cfgPath -Encoding utf8 }

# які віджети показувати (відсутній ключ = показувати)
function Test-Show([string]$n) { $s = $cfg['show']; if ($null -eq $s) { return $true }; $v = $s.$n; if ($null -eq $v) { $true } else { [bool]$v } }
function Save-Cfg { if ($script:cfgCorrupt) { return }; $cfg | ConvertTo-Json -Depth 6 | Set-Content $cfgPath -Encoding utf8; $script:cfgStamp = (Get-Item $cfgPath).LastWriteTimeUtc }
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

  <Border Style="{StaticResource Card}" Padding="0" BorderThickness="0" Background="Transparent" x:Name="DateCard">
   <Grid>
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
  </Border>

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
    'CalHead', 'CalGrid', 'CalCard', 'CalPrev', 'CalNext', 'DayName', 'DayNum', 'MonthYear', 'BatCard', 'BatInfo', 'BatBolt', 'EventList', 'EvSep', 'DrivesCard', 'BatFill', 'BatPct', 'BatText', 'Gauges', 'Drives', 'ClockCard', 'DateCard', 'GaugesCard', 'LightCard', 'LightIcon', 'LightState', 'LightNext', 'LightRing', 'LightInfo', 'LightBig', 'RootPanel', 'Stack2') {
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
    if (-not $script:warnOrig.ContainsKey($card)) { $script:warnOrig[$card] = @{ p = $card.Padding; bt = $card.BorderThickness }; $script:warnLvl[$card] = 0 }
    if ($script:warnLvl[$card] -eq $lvl) { return }
    $script:warnLvl[$card] = $lvl
    $o = $script:warnOrig[$card].p; $bt = $script:warnOrig[$card].bt
    if ($lvl -le 0) { $card.ClearValue([Border]::BorderBrushProperty); $card.BorderThickness = $bt; $card.Padding = $o; return }
    $card.BorderBrush = Br $(if ($lvl -ge 3) { '#4DA3FF' } elseif ($lvl -eq 2) { '#FF5A4D' } else { '#FFB547' })
    $card.BorderThickness = [Thickness]::new(2)
    $d = [Math]::Max(0, 2 - $bt.Left)
    $card.Padding = [Thickness]::new([Math]::Max(0, $o.Left - $d), [Math]::Max(0, $o.Top - $d), [Math]::Max(0, $o.Right - $d), [Math]::Max(0, $o.Bottom - $d))
}
function Get-BatWarn([int]$pct, [bool]$charging) { if ($charging) { return 0 }; if ($pct -le [int]$cfg.batLow) { return 2 }; if ($pct -le [int]$cfg.batLow * 1.5) { return 1 }; 0 }
# ================= Додаткові віджети (друга колонка зліва) =================
# Використовує змінні ($win, $cfg, $root, $isH) і функції (Br, TB, Log, Format-Span, Test-Show) з ядра вище.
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
function Start-ExtraJob([string]$key, [scriptblock]$sb, [object[]]$jobArgs) {
    if ($script:extraJobs[$key]) { return }
    $script:extraJobs[$key] = Start-ThreadJob -ScriptBlock $sb -ArgumentList $jobArgs
}
$script:httpGet = { param($u) $r = Invoke-WebRequest $u -TimeoutSec 20 -UseBasicParsing; if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content } }
function Receive-ExtraJobs {
    foreach ($k in @($script:extraJobs.Keys)) {
        $jb = $script:extraJobs[$k]; if (-not $jb -or $jb.State -in 'NotStarted', 'Running') { continue }
        $script:extraJobs.Remove($k)
        try {
            if ($jb.State -eq 'Completed') { $txt = (Receive-Job $jb) -join "`n"; $hnd = $script:extraHandlers[$k]; if ($hnd) { & $hnd $txt } }
            else { Log "$k fetch: $($jb.State)"; if ($script:extraStart.ContainsKey($k)) { $script:extraNext[$k] = (Get-Date).AddSeconds(60) } }
        }
        catch { Log "${k}: $($_.Exception.Message)"; if ($script:extraStart.ContainsKey($k)) { $script:extraNext[$k] = (Get-Date).AddSeconds(60) } }
        finally { Remove-Job $jb -Force -ErrorAction SilentlyContinue }
    }
}

# ---------------- повітряна тривога (alerts.in.ua з alertToken: червоний/жовтий рівні; інакше ubilling.net.ua без ключа) ----------------
$alState = TB 'Тривога…' 14 'SemiBold' '#8A97A6'; $alState.TextWrapping = 'Wrap'; $alSince = TB '' 9.5 'Normal'; $alSince.Opacity = 0.8; $alSince.TextWrapping = 'Wrap'
$alBody = [StackPanel]::new(); [void]$alBody.Children.Add($alState); [void]$alBody.Children.Add($alSince)
Add-ExtraCard 'alert' ('Тривога · ' + [string]$cfg.alertRegion) $alBody
$script:alertPrev = $null
$script:extraStart['alert'] = {
    $script:extraNext['alert'] = (Get-Date).AddSeconds([Math]::Max(15, [int]$cfg.alertSeconds))
    $tok = [string]$cfg.alertToken
    if ($tok) {
        Start-ExtraJob 'alert' {
            param($u, $tk)
            $r = Invoke-WebRequest $u -Headers @{ Authorization = "Bearer $tk" } -TimeoutSec 20 -UseBasicParsing
            if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content }
        } @('https://api.alerts.in.ua/v1/alerts/active.json', $tok)
    }
    else { Start-ExtraJob 'alert' $script:httpGet @('https://ubilling.net.ua/aerialalerts/') }
}
$script:extraHandlers['alert'] = {
    param($t)
    $card = $script:extraCards['alert'][1]
    $reg = ([string]$cfg.alertRegion).Trim()
    $lvl = 'none'; $ch = $null; $label = ''; $sub = ''; $tip = $null
    $typeNames = @{ air_raid = 'Повітряна тривога'; artillery_shelling = 'Загроза артобстрілу'; urban_fights = 'Вуличні бої'; chemical = 'Хімічна загроза'; nuclear = 'Радіаційна загроза' }
    if ([string]$cfg.alertToken) {
        $j = $t | ConvertFrom-Json
        $all = @($j.alerts)
        $regAlts = @($reg)
        if ($reg -eq 'Київ') { $regAlts += 'м. Київ' } elseif ($reg -eq 'м. Київ') { $regAlts += 'Київ' }
        $exact = @($all | Where-Object { $regAlts -contains ([string]$_.location_title).Trim() })
        $subHits = @()
        if (-not $exact.Count) {
            $subHits = @($all | Where-Object { $regAlts -contains ([string]$_.location_oblast).Trim() })
        }
        $hits = $(if ($exact.Count) { $exact } else { $subHits })
        if ($hits.Count) {
            $hasRed = ($hits | Where-Object { ([string]$_.alert_level).ToLower() -ne 'yellow' }).Count -gt 0
            $lvl = $(if ($exact.Count) { if ($hasRed) { 'red' } else { 'yellow' } } else { 'yellow' })
            $pick = $(if ($hasRed) { $hits | Where-Object { ([string]$_.alert_level).ToLower() -ne 'yellow' } | Select-Object -First 1 } else { $hits[0] })
            try { $ch = [datetime]::Parse([string]$pick.started_at, $invc, [System.Globalization.DateTimeStyles]::RoundtripKind).ToLocalTime() } catch { $ch = $null }
            $tn = $typeNames[[string]$pick.alert_type]; if (-not $tn) { $tn = 'Повітряна тривога' }
            if ($exact.Count) {
                $label = $(if ($lvl -eq 'red') { $tn.ToUpper($ukc) } else { 'ЖОВТА ТРИВОГА' })
                $tip = "$($pick.location_title): $tn (" + $(if ($lvl -eq 'red') { 'червоний рівень' } else { 'жовтий рівень' }) + ')'
            }
            else {
                $label = 'ЧАСТКОВА ТРИВОГА'
                $names = @($subHits | ForEach-Object { [string]$_.location_title } | Select-Object -Unique)
                $tip = "$reg (часткова): " + ($names -join ', ')
            }
            if ($ch) {
                $sp = Format-Span (((Get-Date) - $ch).TotalMinutes); if (-not $sp) { $sp = '' }
                $sub = "з $($ch.ToString('HH:mm'))" + $(if ($sp) { " · $sp" } else { '' })
            }
            if (-not $exact.Count) { $sub = $(if ($sub) { "$sub · " } else { '' }) + "$($subHits.Count) р-н/гром." }
            elseif ($lvl -eq 'yellow' -and [string]$pick.alert_type -ne 'air_raid') { $sub = "$tn · $sub" }
        }
        else { $tip = "${reg}: тривоги немає (alerts.in.ua)" }
    }
    else {
        $st = ($t | ConvertFrom-Json).states.PSObject.Properties[$reg]
        if (-not $st) { $alState.Text = 'Немає області'; $alSince.Text = "У даних немає: $reg"; return }
        if ([bool]$st.Value.alertnow) {
            $lvl = 'red'; $label = 'ПОВІТРЯНА ТРИВОГА'
            $ch = [datetime]::ParseExact([string]$st.Value.changed, 'yyyy-MM-dd HH:mm:ss', $invc)
            $sp = Format-Span (((Get-Date) - $ch).TotalMinutes); if (-not $sp) { $sp = '' }
            $sub = "з $($ch.ToString('HH:mm'))" + $(if ($sp) { " · $sp" } else { '' })
        }
    }
    $card.ToolTip = $tip
    if ($lvl -eq 'red') {
        $alState.Text = $label; $alState.FontSize = 12; $alState.Foreground = Br '#FF6A5C'; $card.Background = Br '#C0551515'; Set-CardWarn $card 2
        $alSince.Text = $sub
    }
    elseif ($lvl -eq 'yellow') {
        $alState.Text = $label; $alState.FontSize = 12; $alState.Foreground = Br '#FFD34D'; $card.Background = Br '#C04A3808'; Set-CardWarn $card 1
        $alSince.Text = $sub
    }
    else {
        $alState.Text = 'Тривоги немає'; $alState.FontSize = 14; $alState.Foreground = Br '#47C97A'; $card.ClearValue([Border]::BackgroundProperty); Set-CardWarn $card 0
        $alSince.Text = "оновлено $((Get-Date).ToString('HH:mm'))"
    }
    if ($null -ne $script:alertPrev -and $script:alertPrev -ne $lvl -and $script:ni) {
        $bt = switch ($lvl) {
            'red' { $(if ($script:alertPrev -eq 'yellow') { 'Тривога: ЧЕРВОНИЙ рівень' } else { 'Повітряна тривога' }) }
            'yellow' { $(if ($script:alertPrev -eq 'red') { 'Тривога: жовтий рівень' } else { 'Жовта тривога' }) }
            default { 'Відбій тривоги' }
        }
        $bi = $(if ($lvl -eq 'none') { 'Info' } else { 'Warning' })
        try { $script:ni.ShowBalloonTip(5000, $bt, $reg, $bi) } catch { }
    }
    $script:alertPrev = $lvl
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
    if ($null -ne $c.european_aqi) {
        $aqi = [double]$c.european_aqi
        $lv = @(@(20, 'добре', '#47C97A'), @(40, 'прийнятне', '#9BD35A'), @(60, 'помірне', '#FFD34D'), @(80, 'погане', '#FFA23D'), @(100, 'дуже погане', '#FF5A4D'), @(9999, 'небезпечне', '#C05AFF'))
        foreach ($l in $lv) { if ($aqi -le $l[0]) { $arNum.Text = "$([int][Math]::Round($aqi))"; $arNum.Foreground = Br $l[2]; $arWord.Text = $l[1]; $arWord.Foreground = Br $l[2]; break } }
    }
    if ($null -ne $c.pm2_5 -and $null -ne $c.pm10) { $arPm.Text = "PM2.5 $(Fmt $c.pm2_5 '0.#') · PM10 $(Fmt $c.pm10 '0.#') мкг/м³" }
    if ($null -ne $c.uv_index) {
        $uv = [double]$c.uv_index
        $ul = @(@(3, 'низький', '#47C97A'), @(6, 'помірний', '#FFD34D'), @(8, 'високий', '#FFA23D'), @(11, 'дуже високий', '#FF5A4D'), @(99, 'екстремальний', '#C05AFF'))
        foreach ($l in $ul) { if ($uv -lt $l[0]) { $arUv.Text = "УФ $(Fmt $uv '0.#') · $($l[1])"; $arUv.Foreground = Br $l[2]; break } }
    }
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
function Format-NetRate([double]$b) {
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
    $ntDown.Text = '↓ ' + (Format-NetRate $d); $ntUp.Text = '↑ ' + (Format-NetRate $u)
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
$script:scrcpy = ''
foreach ($cand in @([string]$cfg.scrcpyPath, (Join-Path $root 'scrcpy\scrcpy.exe'), (Join-Path (Split-Path $root) 'scrcpy\scrcpy.exe'))) { if ($cand -and (Test-Path $cand)) { $script:scrcpy = $cand; break } }
if (-not $script:scrcpy) { $gc = Get-Command scrcpy.exe -ErrorAction SilentlyContinue; if ($gc) { $script:scrcpy = $gc.Source } }
$script:phones = [ordered]@{}
function Invoke-PhoneFind([string]$key) {
    $ph = $script:phones[$key]; $ser = [string]$ph.activeSerial
    if (-not $script:adb -or -not $ser) { return }
    $title = $(if ($ph.name) { $ph.name } else { 'Телефон' })
    Log "phone find ($key / $ser)"
    if ($script:ni) { try { $script:ni.ShowBalloonTip(2500, 'Пошук телефона', "Надсилаю сигнал на $title…", 'Info') } catch { } }
    Start-ExtraJob ("find_$key") {
        param($adb, $s)
        $c = 'input keyevent KEYCODE_WAKEUP; cmd media_session volume --stream 5 --adj raise 2>/dev/null || true; cmd media_session volume --stream 5 --adj raise 2>/dev/null || true; cmd notification post -t "Пошук телефона" "dw_find_1" "Телефон тут!" 2>/dev/null || true; (cmd vibrator_manager synced oneshot 600 2>/dev/null || cmd vibrator vibrate 600 2>/dev/null || true); sleep 0.9; cmd notification post -t "Пошук телефона" "dw_find_2" "Телефон тут!" 2>/dev/null || true; (cmd vibrator_manager synced oneshot 600 2>/dev/null || cmd vibrator vibrate 600 2>/dev/null || true); sleep 0.9; (cmd vibrator_manager synced oneshot 600 2>/dev/null || cmd vibrator vibrate 600 2>/dev/null || true)'
        & $adb -s $s shell $c 2>$null | Out-Null
        'OK'
    } @($script:adb, $ser)
    $script:extraHandlers["find_$key"] = { param($t) }
}
function Start-PhoneScrcpy([string]$key) {
    $ph = $script:phones[$key]; $ser = [string]$ph.activeSerial
    if (-not $script:scrcpy -or -not $ser) { return }
    $title = $(if ($ph.name) { $ph.name } else { $ser })
    try {
        $psi = [System.Diagnostics.ProcessStartInfo]::new($script:scrcpy, "-s `"$ser`" --window-title `"$title`"")
        $psi.WorkingDirectory = Split-Path $script:scrcpy
        $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
        if ($script:adb) { $psi.EnvironmentVariables['ADB'] = $script:adb }
        $pr = [System.Diagnostics.Process]::Start($psi)
        if ($pr) { $pr.Dispose() }
        Log "phone scrcpy ($key / $ser)"
    }
    catch { Log "phone scrcpy fail: $($_.Exception.Message)" }
}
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
    $btns = [StackPanel]::new(); $btns.Orientation = 'Horizontal'; $btns.HorizontalAlignment = 'Center'; $btns.Margin = '0,4,0,0'
    $bFind = New-IconBtn ([string][char]0xEA8F) 'Знайти телефон (звук і вібрація)' { param($s, $e) $e.Handled = $true; Invoke-PhoneFind ([string]$s.Tag) } 13
    $bFind.Tag = $key; [void]$btns.Children.Add($bFind)
    if ($script:scrcpy) {
        $bScr = New-IconBtn ([string][char]0xE7F4) 'Екран телефона (scrcpy)' { param($s, $e) $e.Handled = $true; Start-PhoneScrcpy ([string]$s.Tag) } 13
        $bScr.Tag = $key; [void]$btns.Children.Add($bScr)
    }
    $wrap = [StackPanel]::new(); foreach ($c in $top, $l2, $l3, $l4, $btns) { [void]$wrap.Children.Add($c) }
    Add-ExtraCard $key $(if ($name) { "Телефон · $name" } else { 'Телефон' }) $wrap
    # картка з'являється лише коли телефон підключений (поки не відповів - прихована)
    $script:extraCards[$key][1].Visibility = 'Collapsed'
    $cacheName = $(if ($ip) { 'last-phone-port-' + ($ip -replace '[^0-9.]', '') + '.txt' } else { 'last-phone-port.txt' })
    $script:phones[$key] = @{ ip = $ip; serial = $serial; activeSerial = ''; name = $name; pct = $pct; txt = $txt; fill = $fill; bolt = $bolt; l2 = $l2; l3 = $l3; l4 = $l4; cache = (Join-Path $root $cacheName) }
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
            # записи бездротових з'єднань зі станом offline (телефон вимкнув налагодження) самі не зникають - прибираємо лише для наших IP
            foreach ($ln in @(& $adb devices 2>$null | Select-Object -Skip 1 | Where-Object { $_ -match '^(\d+\.\d+\.\d+\.\d+):\d+\s+offline' })) {
                $oh = ($ln -split ':')[0]
                if (-not $ips.Count -or ($ips -contains $oh)) { & $adb disconnect (($ln -split '\s+')[0]) 2>$null | Out-Null }
            }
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
        function Test-HostOnLan([string]$h) {
            $pg = [System.Net.NetworkInformation.Ping]::new()
            try { $r = $pg.Send($h, 400); if ($r.Status -eq 'Success') { return $true } } catch { } finally { $pg.Dispose() }
            @(Get-Arp | Where-Object { $_[0] -eq $h }).Count -gt 0
        }
        # mDNS-пошук бездротового налагодження Android (_adb-tls-connect._tcp.local):
        # знаходить точний порт і нову IP за серійником навіть коли роутер змінив IP, а телефон — рандомний MAC
        function Get-AdbMdns {
            $out = @(); $seen = @{}
            # 1) те, що вже знає сам adb (якщо mDNS-демон працює на потрібному інтерфейсі)
            foreach ($ln in @(& $adb mdns services 2>$null | Select-Object -Skip 1)) {
                if ($ln -match '^\s*(\S+)\s+_adb-tls-connect\._tcp\.?\s+(\d+\.\d+\.\d+\.\d+):(\d+)') {
                    $inst = $Matches[1]; $mip = $Matches[2]; $mpt = [int]$Matches[3]
                    $mser = $(if ($inst -match '^adb-(.+)-[^-]+$') { $Matches[1] } else { '' })
                    $k = "${mip}:$mpt"
                    if (-not $seen[$k]) { $seen[$k] = $true; $out += [pscustomobject]@{ ip = $mip; port = $mpt; serial = $mser } }
                }
            }
            # 2) прямий UDP mDNS-запит (QU) з інтерфейсу потрібної підмережі (минає віртуальні адаптери WSL/VMware)
            function Read-DnsName([byte[]]$buf, [ref]$off) {
                $o = $off.Value; $lbls = @(); $jmp = $false; $end = $o; $hops = 0
                while ($o -lt $buf.Length -and $hops -lt 16) {
                    $ln = $buf[$o]
                    if ($ln -eq 0) { if (-not $jmp) { $end = $o + 1 }; break }
                    if (($ln -band 0xC0) -eq 0xC0) {
                        if ($o + 1 -ge $buf.Length) { break }
                        if (-not $jmp) { $end = $o + 2; $jmp = $true }
                        $o = (($ln -band 0x3F) -shl 8) -bor $buf[$o + 1]; $hops++; continue
                    }
                    $o++; if ($o + $ln -gt $buf.Length) { break }
                    $lbls += [Text.Encoding]::ASCII.GetString($buf, $o, $ln); $o += $ln
                }
                $off.Value = $end
                ($lbls -join '.')
            }
            $localIps = @()
            try {
                $refIp = $(if ($ips.Count) { [System.Net.IPAddress]::Parse($ips[0]) } else { $null })
                $matched = @(); $other = @()
                foreach ($ni in [System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()) {
                    if ($ni.OperationalStatus -ne 'Up' -or $ni.NetworkInterfaceType -eq 'Loopback') { continue }
                    foreach ($ua in $ni.GetIPProperties().UnicastAddresses) {
                        if ($ua.Address.AddressFamily -ne [System.Net.Sockets.AddressFamily]::InterNetwork) { continue }
                        $a = $ua.Address.ToString()
                        if ($a -like '169.254.*') { continue }
                        if ($refIp -and $ua.IPv4Mask) {
                            $ab = $ua.Address.GetAddressBytes(); $rb = $refIp.GetAddressBytes(); $mb = $ua.IPv4Mask.GetAddressBytes()
                            $same = $true; for ($i = 0; $i -lt 4; $i++) { if (($ab[$i] -band $mb[$i]) -ne ($rb[$i] -band $mb[$i])) { $same = $false; break } }
                            if ($same) { $matched += $a; continue }
                        }
                        $other += $a
                    }
                }
                $localIps = $(if ($matched.Count) { $matched } else { $other })
            } catch { }
            $q = New-Object System.Collections.Generic.List[byte]
            $q.AddRange([byte[]](0,0, 0,0, 0,1, 0,0, 0,0, 0,0))
            foreach ($lb in @('_adb-tls-connect', '_tcp', 'local')) { $b = [Text.Encoding]::ASCII.GetBytes($lb); $q.Add([byte]$b.Length); $q.AddRange($b) }
            $q.Add(0); $q.AddRange([byte[]](0,12, 0x80,1))
            $qBytes = $q.ToArray()
            $mcast = [System.Net.IPEndPoint]::new([System.Net.IPAddress]::Parse('224.0.0.251'), 5353)
            foreach ($lip in $localIps) {
                $udp = $null
                try {
                    $udp = [System.Net.Sockets.UdpClient]::new([System.Net.IPEndPoint]::new([System.Net.IPAddress]::Parse($lip), 0))
                    $udp.Client.ReceiveTimeout = 600
                    [void]$udp.Send($qBytes, $qBytes.Length, $mcast)
                    Start-Sleep -Milliseconds 250
                    [void]$udp.Send($qBytes, $qBytes.Length, $mcast)
                    $sw = [Diagnostics.Stopwatch]::StartNew()
                    while ($sw.ElapsedMilliseconds -lt 1500) {
                        $rem = [System.Net.IPEndPoint]::new([System.Net.IPAddress]::Any, 0)
                        $pkt = try { $udp.Receive([ref]$rem) } catch { break }
                        if (-not $pkt -or $pkt.Length -lt 12) { continue }
                        $qd = ([int]$pkt[4] -shl 8) -bor $pkt[5]
                        $rrs = (([int]$pkt[6] -shl 8) -bor $pkt[7]) + (([int]$pkt[8] -shl 8) -bor $pkt[9]) + (([int]$pkt[10] -shl 8) -bor $pkt[11])
                        $off = 12
                        for ($i = 0; $i -lt $qd -and $off -lt $pkt.Length; $i++) { [void](Read-DnsName $pkt ([ref]$off)); $off += 4 }
                        $srvs = @(); $aRecs = @{}
                        for ($i = 0; $i -lt $rrs -and $off + 10 -le $pkt.Length; $i++) {
                            $rn = Read-DnsName $pkt ([ref]$off)
                            if ($off + 10 -gt $pkt.Length) { break }
                            $rt = ([int]$pkt[$off] -shl 8) -bor $pkt[$off + 1]
                            $rl = ([int]$pkt[$off + 8] -shl 8) -bor $pkt[$off + 9]
                            $off += 10; $ro = $off
                            if ($ro + $rl -gt $pkt.Length) { break }
                            if ($rt -eq 33 -and $rl -ge 7) {
                                $pt = ([int]$pkt[$ro + 4] -shl 8) -bor $pkt[$ro + 5]
                                $ho = $ro + 6; $tgt = (Read-DnsName $pkt ([ref]$ho)).ToLowerInvariant()
                                $srvs += [pscustomobject]@{ name = $rn; port = $pt; host = $tgt }
                            }
                            elseif ($rt -eq 1 -and $rl -eq 4) {
                                $aRecs[$rn.ToLowerInvariant()] = "$($pkt[$ro]).$($pkt[$ro + 1]).$($pkt[$ro + 2]).$($pkt[$ro + 3])"
                            }
                            $off += $rl
                        }
                        foreach ($sv in $srvs) {
                            $mip = $(if ($aRecs.ContainsKey($sv.host)) { $aRecs[$sv.host] } else { $rem.Address.ToString() })
                            $inst = ($sv.name -split '\.')[0]
                            $mser = $(if ($inst -match '^adb-(.+)-[^-]+$') { $Matches[1] } else { '' })
                            $k = "${mip}:$($sv.port)"
                            if (-not $seen[$k]) { $seen[$k] = $true; $out += [pscustomobject]@{ ip = $mip; port = $sv.port; serial = $mser } }
                        }
                        if ($hw -and @($out | Where-Object { $_.serial -eq $hw }).Count) { break }
                    }
                } catch { } finally { if ($udp) { try { $udp.Close(); $udp.Dispose() } catch { } } }
            }
            $out
        }
        $devs = @(Get-Dev)
        if (-not $devs.Count) {
            # спочатку швидкий mDNS-пошук: знаходить порт і нову IP за серійником без сканування портів
            $mdns = @(Get-AdbMdns)
            $cands = @()
            if ($hw) {
                $cands = @($mdns | Where-Object { $_.serial -eq $hw }) + @($mdns | Where-Object { $_.serial -ne $hw -and ($ips -contains $_.ip) })
            }
            elseif ($ips.Count) { $cands = @($mdns | Where-Object { $ips -contains $_.ip }) }
            else { $cands = $mdns }
            foreach ($mc in $cands) {
                & $adb connect "$($mc.ip):$($mc.port)" 2>$null | Out-Null
                $devs = @(Get-Dev); if ($devs.Count) { break }
            }
        }
        if (-not $devs.Count -and $ips.Count) {
            # IP змінилась? шукаємо MAC телефона в ARP; якщо нема - «простукуємо» підмережу, щоб таблиця заповнилась
            if ($mac) {
                $nip = @(Get-Arp | Where-Object { $_[1] -eq $mac } | ForEach-Object { $_[0] })
                if (-not $nip.Count) {
                    $pre = $ips[0] -replace '\.\d+$', '.'; $pgs = @(); $pts = @()
                    try {
                        foreach ($i in 1..254) { $pg = [System.Net.NetworkInformation.Ping]::new(); $pgs += $pg; $pts += $pg.SendPingAsync("$pre$i", 400) }
                        try { [void][System.Threading.Tasks.Task]::WaitAll([System.Threading.Tasks.Task[]]$pts, 1500) } catch { }
                    }
                    finally { foreach ($pg in $pgs) { try { $pg.SendAsyncCancel(); $pg.Dispose() } catch { } } }
                    $nip = @(Get-Arp | Where-Object { $_[1] -eq $mac } | ForEach-Object { $_[0] })
                }
                $ips = @(@($nip) + $ips | Select-Object -Unique)
            }
            # бездротове налагодження: порт змінюється при кожному вмиканні - пробуємо запам'ятований, потім скануємо лише якщо телефон у мережі
            :byip foreach ($x in $ips) {
                if ($port) { & $adb connect "${x}:$port" 2>$null | Out-Null; $devs = @(Get-Dev); if ($devs.Count) { break byip } }
                if (-not (Test-HostOnLan $x)) { continue }
                if (Test-Port $x 5555) { & $adb connect "${x}:5555" 2>$null | Out-Null; $devs = @(Get-Dev); if ($devs.Count) { break byip } }
                for ($sp = 30000; $sp -lt 65536; $sp += 2000) {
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
            return ($o + "`n@@SER:$s")
        }
        'NODEV'
    } @($script:adb, [string]$ph.ip, [string]$ph.cache, [string]$ph.serial)
}
function Update-PhoneCard([string]$key, [string]$t) {
    $ph = $script:phones[$key]
    if ($t -notmatch 'level:\s*(\d+)') {
        $ph.activeSerial = ''
        $ph.pct.Text = '--'; $ph.txt.Text = 'Не підключено'; $ph.fill.Width = 1; $ph.bolt.Visibility = 'Collapsed'
        if ($ph.ip) { $script:extraNext[$key] = (Get-Date).AddMinutes(5) }
        Set-CardWarn $script:extraCards[$key][1] 0; Set-PhoneVisible $key $false; return
    }
    Set-PhoneVisible $key $true
    $lv = [int]$Matches[1]
    $ph.activeSerial = $(if ($t -match '(?m)^@@SER:(.+)$') { $Matches[1].Trim() } else { '' })
    if (-not $ph.name -and $t -match '^\s*([^\r\n@][^\r\n]*)') { $script:extraCards[$key][2].Text = 'Телефон · ' + $Matches[1].Trim() }
    $stc = $(if ($t -match 'status:\s*(\d+)') { [int]$Matches[1] } else { 0 })
    $plug = ($t -match '(AC|USB|Wireless) powered:\s*true')
    $chg = ($stc -eq 2 -or $plug)
    $tp = $(if ($t -match 'temperature:\s*(-?\d+)') { [int]$Matches[1] / 10 } else { $null })
    Set-CardWarn $script:extraCards[$key][1] (Get-BatWarn $lv $chg)
    $ph.pct.Text = "$lv%"
    $ph.bolt.Visibility = $(if ($chg) { 'Visible' } else { 'Collapsed' })
    $ph.fill.Width = [Math]::Max(1, 30 * $lv / 100)   # 30 = 36 - рамка 2+2 - поля 1+1
    $ph.fill.Background = Br $(if ($chg) { '#47A8FF' } elseif ($lv -le [int]$cfg.batLow) { '#FF5A4D' } elseif ($lv -le [int]$cfg.batWarn) { '#FFB547' } else { '#47C97A' })
    # скільки лишилось / до повного заряду, напруга, макс. струм
    $vv = $(if ($t -match '(?m)^\s*voltage:\s*(\d+)') { [double]$Matches[1] / 1000 } else { 0 })
    if ($vv -gt 100) { $vv /= 1000 }
    $tr = ''
    if ($t -match '(?i)(charge|battery|discharge) time remaining:\s*\+?(?:(\d+)d)?\s*(?:(\d+)h)?\s*(?:(\d+)m)?') {
        $mins = 1440 * [int]$Matches[2] + 60 * [int]$Matches[3] + [int]$Matches[4]
        if ($mins -gt 0) { $tr = $(if ($chg) { 'до повного ' } else { 'ще ' }) + (Format-Span $mins) }
    }
    $mc = $(if ($t -match 'Max charging current:\s*(\d+)') { [double]$Matches[1] / 1e6 } else { 0 })
    $l2 = @($tr); if ($vv -gt 0) { $l2 += "$(Fmt $vv '0.00') В" }; if ($mc -gt 0.05) { $l2 += "до $(Fmt $mc '0.0') А" }
    $ph.l2.Text = (($l2 | Where-Object { $_ }) -join ' · ')
    # зв'язок: Wi-Fi і стільниковий
    $ph.l3.Text = $(if ($t -match 'SSID:\s*"([^"]+)"[^\r\n]*?RSSI:\s*(-?\d+)') { "Wi-Fi $($Matches[1]) · $($Matches[2]) дБм" } else { 'Wi-Fi не підключено' })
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
$script:sunIdx = 0; $script:sunTime = ''; $script:sunPending = $null
function Set-SunImage {
    $bd = $script:sunBands[$script:sunIdx]
    $bi = [System.Windows.Media.Imaging.BitmapImage]::new()
    $bi.BeginInit()
    $bi.UriSource = [Uri]::new("https://sdo.gsfc.nasa.gov/assets/img/latest/latest_256_$($bd[0]).jpg?t=$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())")
    $bi.CreateOptions = 'IgnoreImageCache'
    $bi.EndInit()
    $script:sunPending = $bi
    $bi.Add_DownloadCompleted({ param($s, $e) if ($s -eq $script:sunPending) { $spImg.Source = $s } })
    if (-not $bi.IsDownloading) { $spImg.Source = $bi }
    $spCap.Text = "SDO · $($bd[1])"
    $spImg.ToolTip = "NASA SDO. Клік змінює діапазон: 193 Å (корональні діри), 304 Å (протуберанці), видимий диск (плями). Оновлено $($script:sunTime)"
}
$spImg.Add_MouseLeftButtonUp({ if ($script:placed -and -not $script:editMode -and -not $script:wasDrag) { $script:sunIdx = ($script:sunIdx + 1) % $script:sunBands.Count; Set-SunImage } })
$script:extraStart['space'] = {
    $script:extraNext['space'] = (Get-Date).AddMinutes(15)
    $sb = {
        $h = { param($u) $r = Invoke-WebRequest $u -TimeoutSec 20 -UseBasicParsing; if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content } }
        $o = @{}
        try { $k = (& $h 'https://services.swpc.noaa.gov/products/noaa-planetary-k-index.json') | ConvertFrom-Json; $o.kp = @($k)[-1].Kp } catch { }
        try { $w = (& $h 'https://services.swpc.noaa.gov/products/summary/solar-wind-speed.json') | ConvertFrom-Json; $o.wind = @($w)[-1].proton_speed } catch { }
        try { $fl = (& $h 'https://services.swpc.noaa.gov/json/goes/primary/xray-flares-latest.json') | ConvertFrom-Json; $o.flare = @($fl)[-1].current_class } catch { }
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
            if ($null -ne $pv -and $dt -gt 0.5 -and $cpu -ge $pv) { $cpuBy[$n] = [double]$cpuBy[$n] + ($cpu - $pv) / $dt / $script:prcCores * 100 }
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
$hsYear = TB '' 12 'SemiBold' '#FFB547'; $hsText = TB '' 10 'Normal'; $hsText.TextWrapping = 'Wrap'; $hsText.TextTrimming = 'WordEllipsis'; $hsText.VerticalAlignment = 'Top'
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
    # висота тексту стала (за найдовшим фрагментом, максимум 6 рядків): інакше кожні 25 с картка міняє висоту, а з нею масштаб усього віджета
    try {
        $w = $(if ($hsText.ActualWidth -gt 20) { $hsText.ActualWidth } else { [double]$cfg.width - 20 })
        $hsText.Height = [double]::NaN; $hsText.Text = 'Аб'; $hsText.Measure([System.Windows.Size]::new($w, [double]::PositiveInfinity)); $lh = $hsText.DesiredSize.Height
        $mh = $lh
        foreach ($it2 in $script:histItems) { $hsText.Text = [string]$it2.short; $hsText.Measure([System.Windows.Size]::new($w, [double]::PositiveInfinity)); if ($hsText.DesiredSize.Height -gt $mh) { $mh = $hsText.DesiredSize.Height } }
        $hsText.Height = [Math]::Min($mh, $lh * 6)
    }
    catch { Log "hist height: $($_.Exception.Message)" }
    $script:extraCards['hist'][2].Text = 'Наука цього дня · ' + (Get-Date).ToString('d MMMM', $ukc)
    if ($script:histItems.Count) { Step-History $false } else { $hsYear.Text = ''; $hsText.Text = 'На цю дату в науці нічого відомого не знайшлось.' }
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
    $ms = $null
    try {
        $ms = [System.IO.MemoryStream]::new([System.IO.File]::ReadAllBytes($f.FullName))
        $bi = [System.Windows.Media.Imaging.BitmapImage]::new(); $bi.BeginInit(); $bi.StreamSource = $ms
        $bi.DecodePixelWidth = 88; $bi.CacheOption = 'OnLoad'; $bi.EndInit(); $bi.Freeze(); $mdArt.Source = $bi; $mdArt.Visibility = 'Visible'
    }
    catch { }
    finally { if ($ms) { $ms.Dispose() } }
}
$mdPrev = New-IconBtn ([string][char]0xE892) 'Попередній' { param($s, $e) $e.Handled = $true; Send-MediaCmd 'prev' }
$mdPlay = New-IconBtn ([string][char]0xE768) 'Пуск / пауза' { param($s, $e) $e.Handled = $true; Send-MediaCmd 'toggle'; $mdPlay.Text = $(if ($mdPlay.Text -eq [string][char]0xE769) { [string][char]0xE768 } else { [string][char]0xE769 }) } 16
$mdNext = New-IconBtn ([string][char]0xE893) 'Наступний' { param($s, $e) $e.Handled = $true; Send-MediaCmd 'next' }
$mdBtns = [StackPanel]::new(); $mdBtns.Orientation = 'Horizontal'; $mdBtns.HorizontalAlignment = 'Center'; $mdBtns.Margin = '0,4,0,0'
foreach ($x in $mdPrev, $mdPlay, $mdNext) { [void]$mdBtns.Children.Add($x) }
$mdBody = [StackPanel]::new(); [void]$mdBody.Children.Add($mdTop); [void]$mdBody.Children.Add($mdPos); [void]$mdBody.Children.Add($mdBtns)
Add-ExtraCard 'media' 'Зараз грає' $mdBody
$script:extraCards['media'][1].Visibility = 'Collapsed'
$script:mdProc = $null; $script:mdRead = $null; $script:mdStartAt = [datetime]::MinValue; $script:mdKey = ''; $script:mdSmtcArt = $null
function Stop-MediaHelper {
    if ($script:mdProc) {
        try { if (-not $script:mdProc.HasExited) { $script:mdProc.Kill() } } catch { }
        try { $script:mdProc.Dispose() } catch { }
        $script:mdProc = $null; $script:mdRead = $null
    }
    if ($script:mdCmdFile -and (Test-Path -LiteralPath $script:mdCmdFile)) { Remove-Item -LiteralPath $script:mdCmdFile -Force -ErrorAction SilentlyContinue }
}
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
    if (-not (Test-Show 'media')) { Stop-MediaHelper; return }
    if (-not $script:mdProc -or $script:mdProc.HasExited) {
        if (-not ($script:mdRead -and -not $script:mdRead.IsCompleted) -and (Get-Date) -ge $script:mdStartAt) { Start-MediaHelper }
        Show-Media; return
    }
    $state = $null
    while ($script:mdRead -and $script:mdRead.IsCompleted) {
        $ln = $script:mdRead.Result
        if ($null -eq $ln) { $script:mdRead = $null; break }
        if ($ln.StartsWith('{"art"')) {
            $ms = $null
            try {
                $a = $ln | ConvertFrom-Json
                $ms = [System.IO.MemoryStream]::new([Convert]::FromBase64String($a.art))
                $bi = [System.Windows.Media.Imaging.BitmapImage]::new(); $bi.BeginInit(); $bi.StreamSource = $ms
                $bi.DecodePixelWidth = 88; $bi.CacheOption = 'OnLoad'; $bi.EndInit(); $bi.Freeze()
                $script:mdSmtcArt = @{ key = [string]$a.key; img = $bi }
            }
            catch { }
            finally { if ($ms) { $ms.Dispose() } }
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
    if ($k -ne $script:mdKey) { $script:mdKey = $k; $script:mdCoverDir = $null }
    if ($script:mdSmtcArt -and $script:mdSmtcArt.key -eq $k) {
        if ($mdArt.Source -ne $script:mdSmtcArt.img) { $mdArt.Source = $script:mdSmtcArt.img; $mdArt.Visibility = 'Visible' }
    }
    else { $mdArt.Source = $null; $mdArt.Visibility = 'Collapsed' }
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
            $tvIp = [string]$cfg['tvIp']
            $psi = [System.Diagnostics.ProcessStartInfo]::new($th, "-NoProfile -ExecutionPolicy Bypass -File `"$($script:tvScript)`" -Ip $tvIp -Keys $($p.key) -Repeat $($p.n) -DelayMs 150")
            $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
            $pr = [System.Diagnostics.Process]::Start($psi)
            if ($pr) { $pr.Dispose() }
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

# ---------------- таймер / Pomodoro (5 / 15 / 25 хв, +5, колесо миші ±1 хв) ----------------
$tmDisp = TB '25:00' 24 'Light' '#8A97A6' 'Center'; $tmDisp.Margin = '0,-2,0,0'; $tmDisp.ToolTip = 'Колесо миші: ±1 хв'
$tmSub = TB 'Оберіть час' 9 'Normal' '#8FA3B5' 'Center'; $tmSub.Opacity = 0.85
$tmBar = [Grid]::new(); $tmBar.Height = 3; $tmBar.Margin = '0,4,0,4'; $tmBar.Visibility = 'Hidden'
$tmBarA = [ColumnDefinition]::new(); $tmBarB = [ColumnDefinition]::new(); [void]$tmBar.ColumnDefinitions.Add($tmBarA); [void]$tmBar.ColumnDefinitions.Add($tmBarB)
$tmTrk = [Border]::new(); $tmTrk.Background = Br '#33FFFFFF'; $tmTrk.CornerRadius = 1.5; [Grid]::SetColumnSpan($tmTrk, 2)
$tmFill = [Border]::new(); $tmFill.Background = Br '#47A8FF'; $tmFill.CornerRadius = 1.5
[void]$tmBar.Children.Add($tmTrk); [void]$tmBar.Children.Add($tmFill)
$script:tmTotal = 1500; $script:tmRem = 0; $script:tmEnd = $null; $script:tmRun = $false; $script:tmPreset = 25; $script:tmAlarm = 0; $script:tmDoneAt = [datetime]::MinValue
function Update-TimerUi {
    $sec = $(if ($script:tmRun -and $script:tmEnd) { [Math]::Max(0, [int][Math]::Ceiling(($script:tmEnd - (Get-Date)).TotalSeconds)) } else { [int]$script:tmRem })
    if (-not $script:tmRun -and $sec -le 0 -and $script:tmAlarm -le 0) {
        $tmDisp.Text = ('{0:00}:00' -f $script:tmPreset); $tmDisp.Foreground = Br '#8A97A6'
        $tmSub.Text = 'Готовий'; $tmBar.Visibility = 'Hidden'
        $tmPlay.Text = [string][char]0xE768
        Set-CardWarn $script:extraCards['timer'][1] 0
        return
    }
    $m = [int][Math]::Floor($sec / 60); $s = $sec % 60
    $tmDisp.Text = $(if ($m -ge 60) { '{0}:{1:00}:{2:00}' -f [int][Math]::Floor($m / 60), ($m % 60), $s } else { '{0:00}:{1:00}' -f $m, $s })
    $tmBar.Visibility = 'Visible'
    $fr = $(if ($script:tmTotal -gt 0) { [Math]::Max(0.0, [Math]::Min(1.0, $sec / $script:tmTotal)) } else { 0.0 })
    $tmBarA.Width = [GridLength]::new([Math]::Max($fr, 0.001), 'Star'); $tmBarB.Width = [GridLength]::new([Math]::Max(1 - $fr, 0.001), 'Star')
    if ($script:tmAlarm -gt 0) {
        $tmDisp.Foreground = Br '#FF5A4D'; $tmFill.Background = Br '#FF5A4D'; $tmSub.Text = 'Час вийшов!'
        $tmPlay.Text = [string][char]0xE768
        Set-CardWarn $script:extraCards['timer'][1] 2
    }
    elseif ($script:tmRun) {
        $c = $(if ($sec -le 60) { '#FFB547' } else { '#47A8FF' })
        $tmDisp.Foreground = Br $c; $tmFill.Background = Br $c
        $tmSub.Text = "до $($script:tmEnd.ToString('HH:mm'))"
        $tmPlay.Text = [string][char]0xE769
        Set-CardWarn $script:extraCards['timer'][1] $(if ($sec -le 30) { 1 } else { 0 })
    }
    else {
        $tmDisp.Foreground = Br '#FFB547'; $tmFill.Background = Br '#FFB547'; $tmSub.Text = 'На паузі'
        $tmPlay.Text = [string][char]0xE768
        Set-CardWarn $script:extraCards['timer'][1] 0
    }
}
function Start-TimerMin([int]$mins) {
    $script:tmPreset = $mins; $script:tmTotal = $mins * 60; $script:tmRem = $script:tmTotal
    $script:tmEnd = (Get-Date).AddSeconds($script:tmTotal); $script:tmRun = $true; $script:tmAlarm = 0
    Update-TimerUi
}
function Add-TimerSec([int]$delta) {
    $script:tmAlarm = 0
    $cur = $(if ($script:tmRun -and $script:tmEnd) { [Math]::Max(0, [int][Math]::Ceiling(($script:tmEnd - (Get-Date)).TotalSeconds)) } else { [int]$script:tmRem })
    if ($cur -le 0 -and $delta -gt 0) { Start-TimerMin ([Math]::Max(1, [int][Math]::Round($delta / 60))); return }
    $nxt = [Math]::Max(0, [Math]::Min(36000, $cur + $delta))
    if ($nxt -le 0) { Reset-Timer; return }
    if ($nxt -gt $script:tmTotal) { $script:tmTotal = $nxt }
    $script:tmRem = $nxt
    if ($script:tmRun) { $script:tmEnd = (Get-Date).AddSeconds($nxt) }
    Update-TimerUi
}
function Toggle-Timer {
    if ($script:tmAlarm -gt 0) { Reset-Timer; return }
    if ($script:tmRun) {
        $script:tmRem = [Math]::Max(1, [int][Math]::Ceiling(($script:tmEnd - (Get-Date)).TotalSeconds))
        $script:tmRun = $false; $script:tmEnd = $null
    }
    else {
        if ($script:tmRem -le 0) { Start-TimerMin $script:tmPreset; return }
        $script:tmEnd = (Get-Date).AddSeconds($script:tmRem); $script:tmRun = $true
    }
    Update-TimerUi
}
function Reset-Timer {
    $script:tmRun = $false; $script:tmRem = 0; $script:tmEnd = $null; $script:tmAlarm = 0
    Update-TimerUi
}
function Update-Timer {
    if ($script:tmRun -and $script:tmEnd) {
        if ((Get-Date) -ge $script:tmEnd) {
            $script:tmRun = $false; $script:tmRem = 0; $script:tmEnd = $null; $script:tmAlarm = 3; $script:tmDoneAt = Get-Date
            try { [System.Media.SystemSounds]::Exclamation.Play() } catch { }
            if ($script:ni) { try { $script:ni.ShowBalloonTip(6000, 'Таймер завершено', "$($script:tmPreset) хв вийшли", 'Info') } catch { } }
            Log "timer done ($($script:tmPreset)m)"
        }
        Update-TimerUi
    }
    elseif ($script:tmAlarm -gt 0) {
        if ($script:tmAlarm -gt 1) { try { [System.Media.SystemSounds]::Exclamation.Play() } catch { } }
        $script:tmAlarm = [Math]::Max(1, $script:tmAlarm - 1)
        if (((Get-Date) - $script:tmDoneAt).TotalSeconds -ge 60) { $script:tmAlarm = 0; Update-TimerUi }
    }
}
function New-PillBtn([string]$label, [string]$tip, [scriptblock]$onClick) {
    $b = [Border]::new(); $b.CornerRadius = 4; $b.Background = Br '#18FFFFFF'; $b.Padding = '5,2,5,2'; $b.Margin = '2,0,2,0'; $b.Cursor = [System.Windows.Input.Cursors]::Hand; $b.ToolTip = $tip
    $tb = TB $label 9.5 'SemiBold' '#D5DEE7' 'Center'; $tb.IsHitTestVisible = $false; $b.Child = $tb
    $b.Add_MouseEnter({ param($s, $e) $s.Background = Br '#35FFFFFF'; $s.Child.Foreground = Br '#FFFFFF' })
    $b.Add_MouseLeave({ param($s, $e) $s.Background = Br '#18FFFFFF'; $s.Child.Foreground = Br '#D5DEE7' })
    $b.Add_PreviewMouseLeftButtonDown($onClick)
    $b
}
$tmPresets = [StackPanel]::new(); $tmPresets.Orientation = 'Horizontal'; $tmPresets.HorizontalAlignment = 'Center'; $tmPresets.Margin = '0,3,0,0'
foreach ($pm in 5, 15, 25) {
    $pb = New-PillBtn "$pm" "Запустити на $pm хв" { param($s, $e) $e.Handled = $true; Start-TimerMin ([int]$s.Tag) }
    $pb.Tag = $pm; [void]$tmPresets.Children.Add($pb)
}
$pPlus = New-PillBtn '+5' 'Додати 5 хв' { param($s, $e) $e.Handled = $true; Add-TimerSec 300 }
[void]$tmPresets.Children.Add($pPlus)
$tmPlay = New-IconBtn ([string][char]0xE768) 'Пуск / пауза' { param($s, $e) $e.Handled = $true; Toggle-Timer } 14
$tmReset = New-IconBtn ([string][char]0xE72C) 'Скинути' { param($s, $e) $e.Handled = $true; Reset-Timer } 13
$tmBtns = [StackPanel]::new(); $tmBtns.Orientation = 'Horizontal'; $tmBtns.HorizontalAlignment = 'Center'; $tmBtns.Margin = '0,2,0,0'
foreach ($x in $tmPlay, $tmReset) { [void]$tmBtns.Children.Add($x) }
$tmBody = [StackPanel]::new()
foreach ($x in $tmDisp, $tmSub, $tmBar, $tmPresets, $tmBtns) { [void]$tmBody.Children.Add($x) }
Add-ExtraCard 'timer' 'Таймер' $tmBody
$script:extraCards['timer'][1].Add_MouseWheel({ param($s, $e) $e.Handled = $true; Add-TimerSec $(if ($e.Delta -gt 0) { 60 } else { -60 }) })
Update-TimerUi

# ---------------- спільні: ширина, початок, тік ----------------
foreach ($k in 'alert', 'air', 'rates', 'hist', 'space') { $script:extraNext[$k] = Get-Date }
function Update-ExtraTick($now) {
    Receive-ExtraJobs
    Receive-Media
    Update-Timer
    foreach ($k in @($script:extraNext.Keys)) {
        if (-not (Test-Show $k)) { continue }
        if ($now -ge $script:extraNext[$k]) { $stt = $script:extraStart[$k]; & $stt }
    }
    if ($script:extraCards['net'][1].Visibility -eq 'Visible') { Update-Net }
    if ($script:tick % 30 -eq 0 -and $script:extraCards['moon'][1].Visibility -eq 'Visible') { Update-Moon }
    if ($script:tick % 10 -eq 0 -and $script:extraCards['procs'][1].Visibility -eq 'Visible') { Update-Procs }
    if ($script:tick % 25 -eq 0 -and $script:extraCards['hist'][1].Visibility -eq 'Visible') { Step-History $true }
}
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
# записуємо placement при старті лише якщо мігрували старі order/side або склад карток змінився
$needSavePl = (-not $pl) -or ($null -ne $cfg['order']) -or ($null -ne $cfg['side'])
if (-not $needSavePl) {
    $curR = (@($script:order | Where-Object { (Get-CardCol $_) -eq 'c1' }) -join ',')
    $curL = (@($script:order | Where-Object { (Get-CardCol $_) -eq 'c2' }) -join ',')
    $oldR = (@($pl.right) -join ','); $oldL = (@($pl.left) -join ',')
    if ($curR -ne $oldR -or $curL -ne $oldL) { $needSavePl = $true }
}
if ($needSavePl) { Save-Placement }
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
    $view = [datetime]::new($now.Year, $now.Month, 1).AddMonths($script:calOffset)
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
    $pp0 = $(if ($dly.precipitation_probability_max -and $null -ne $dly.precipitation_probability_max[0]) { [int]$dly.precipitation_probability_max[0] } else { $null })
    $pHpa = $(if ($null -ne $cur.pressure_msl) { [double]$cur.pressure_msl } elseif ($null -ne $cur.surface_pressure) { [double]$cur.surface_pressure } else { $null })
    $pMm = $(if ($null -ne $pHpa) { [int][Math]::Round($pHpa * 0.750062) } else { $null })
    $det = @(
        ("Відчувається {0}°" -f [int][Math]::Round($cur.apparent_temperature))
        ("Вологість {0}%" -f [int]$cur.relative_humidity_2m) + $(if ($null -ne $pp0) { " · Опади $pp0%" } else { '' })
        ("Вітер {0} км/год {1}" -f [int][Math]::Round($cur.wind_speed_10m), (Get-Compass $cur.wind_direction_10m))
    )
    if ($null -ne $pMm) { $det += "Тиск $pMm мм" }
    $WxDetails.Text = $det -join "`n"
    $tipP = @()
    if ($null -ne $pMm) { $tipP += "Тиск: $pMm мм рт. ст. ($([int][Math]::Round($pHpa)) гПа)" }
    if ($null -ne $pp0) { $tipP += "Ймовірність опадів сьогодні: $pp0%" }
    $WxDetails.ToolTip = $(if ($tipP.Count) { $tipP -join "`n" } else { $null })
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
        $dn = $uk.DateTimeFormat.GetDayName($d.DayOfWeek)
        $n = TB $dn 10.5; $n.VerticalAlignment = 'Center'
        $ic = TB $fi.g 14 'Normal' $fi.c 'Center'; $ic.FontFamily = 'Segoe UI Symbol'
        $r = TB ("{0}° / {1}°" -f [int][Math]::Round($dly.temperature_2m_max[$i]), [int][Math]::Round($dly.temperature_2m_min[$i])) 10 'Normal' $null 'Right'
        $r.VerticalAlignment = 'Center'
        $ppi = $(if ($dly.precipitation_probability_max -and $i -lt $dly.precipitation_probability_max.Count -and $null -ne $dly.precipitation_probability_max[$i]) { [int]$dly.precipitation_probability_max[$i] } else { $null })
        $g.ToolTip = "$(Cap $dn) · $($fi.t)" + $(if ($null -ne $ppi) { " · опади $ppi%" } else { '' })
        [Grid]::SetColumn($ic, 1); [Grid]::SetColumn($r, 2)
        $g.Children.Add($n) | Out-Null; $g.Children.Add($ic) | Out-Null; $g.Children.Add($r) | Out-Null
        $WxForecast.Children.Add($g) | Out-Null
    }
}
$script:wxJob = $null
function Start-WeatherFetch {
    if ($script:wxJob) { return }
    $url = "https://api.open-meteo.com/v1/forecast?latitude=$($cfg.lat)&longitude=$($cfg.lon)&current=temperature_2m,apparent_temperature,relative_humidity_2m,pressure_msl,weather_code,wind_speed_10m,wind_direction_10m,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,sunrise,sunset&timezone=auto&forecast_days=6"
    $script:wxNext = (Get-Date).AddMinutes([Math]::Max(1, [double]$cfg.weatherMinutes))
    $script:wxJob = Start-ThreadJob -ArgumentList $url -ScriptBlock { param($u) $r = Invoke-WebRequest $u -TimeoutSec 12 -UseBasicParsing; if ($r.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($r.Content) } else { [string]$r.Content } }
}
function Receive-WeatherFetch {
    $jb = $script:wxJob; if (-not $jb -or $jb.State -in 'NotStarted', 'Running') { return }
    $script:wxJob = $null
    try {
        if ($jb.State -eq 'Completed') {
            $txt = (Receive-Job $jb) -join ''
            $j = $txt | ConvertFrom-Json
            Set-Content $wxCache $txt -Encoding utf8
            Show-Weather $j
            Log 'weather ok'
        }
        else { Log "weather fail: $($jb.State)"; $script:wxNext = (Get-Date).AddMinutes(2) }
    }
    catch {
        Log "weather fail: $($_.Exception.Message)"
        $script:wxNext = (Get-Date).AddMinutes(2)
    }
    finally { Remove-Job $jb -Force -ErrorAction SilentlyContinue }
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
    if ($script:lastKern -ne 0 -and $dt -gt 0) { Set-Gauge $gCpu ([Math]::Max(0.0, [Math]::Min(100.0, 100.0 * (1 - $di / $dt)))) }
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
    if (-not $b) { return $null }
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
    $unk = ($ps.BatteryLifePercent -lt 0 -or $ps.BatteryLifePercent -gt 1.0)
    $p = $(if ($unk) { 0 } else { [int][Math]::Round($ps.BatteryLifePercent * 100) })
    $BatPct.Text = $(if ($unk) { '--%' } else { "$p%" })
    $BatFill.Width = [Math]::Max(1, 31 * $(if ($unk) { 0.0 } else { [Math]::Min(1.0, $ps.BatteryLifePercent) }))   # 31 = внутрішня ширина значка (40 - поля 3 і 6)
    $charging = [bool]($ps.BatteryChargeStatus -band [System.Windows.Forms.BatteryChargeStatus]::Charging)
    $BatFill.Background = Br $(if ($charging) { '#47A8FF' } elseif ($unk) { '#8A97A6' } elseif ($p -le [int]$cfg.batLow) { '#FF5A4D' } elseif ($p -le [int]$cfg.batWarn) { '#FFB547' } else { '#47C97A' })
    Set-CardWarn $BatCard $(if ($unk) { 0 } else { Get-BatWarn $p ($charging -or $ps.PowerLineStatus -eq 'Online') })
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
            $used = $(if ($d.TotalSize -gt 0) { [Math]::Max(0.0, [Math]::Min(1.0, 1.0 - $d.AvailableFreeSpace / $d.TotalSize)) } else { 0.0 }); if ($used -gt $maxUsed) { $maxUsed = $used }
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
        $used = $(if ($d.TotalSize -gt 0) { [Math]::Max(0.0, [Math]::Min(1.0, 1.0 - $d.AvailableFreeSpace / $d.TotalSize)) } else { 0.0 }); if ($used -gt $maxUsed) { $maxUsed = $used }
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
                $txt = (Receive-Job $j) -join "`n"
                if ($txt -match 'BEGIN:VCALENDAR') { $script:evTexts[$k] = $txt; Set-Content (Get-CacheName $k) $txt -Encoding utf8; $changed = $true }
                else { Log 'events: відповідь не схожа на iCal (перевірте посилання)' }
            }
            else { Log "events: не вдалося завантажити календар ($($j.State), використано кеш)" }
        }
        catch { Log "events: $($_.Exception.Message)" }
        Remove-Job $j -Force -ErrorAction SilentlyContinue; $script:evJobs.Remove($k)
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
        $cnt = [int]$rule['COUNT']; $int = if ($rule['INTERVAL']) { [int]$rule['INTERVAL'] } else { 1 }
        switch ($rule['FREQ']) {
            'DAILY' { return (([int][Math]::Floor(($d.Date - $start.Date).Days / $int) + 1) -le $cnt) }
            'MONTHLY' { return (([int][Math]::Floor((($d.Year - $start.Year) * 12 + $d.Month - $start.Month) / $int) + 1) -le $cnt) }
            'YEARLY' { return (([int][Math]::Floor(($d.Year - $start.Year) / $int) + 1) -le $cnt) }
        }
        $n = 0; $x = $start.Date
        for ($i = 0; $i -lt 4000 -and $x -le $d.Date; $i++) {
            if (Test-RuleBase $start $rule $x) { $n++; if ($n -gt $cnt) { return $false } }
            $x = $x.AddDays(1)
        }
        return ($x -gt $d.Date -and $n -le $cnt)
    }
    $true
}
function Get-IcsEvents([string]$text, [datetime]$from, [int]$days) {
    $res = [System.Collections.Generic.List[object]]::new()
    $lines = ($text -replace "\r?\n[ \t]", '') -split "\r?\n"
    $ev = $null; $inAlarm = $false
    foreach ($line in $lines) {
        if ($line -eq 'BEGIN:VEVENT') { $ev = @{ ex = @{} }; $inAlarm = $false; continue }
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
            $ev = $null; $inAlarm = $false; continue
        }
        if (-not $ev) { continue }
        if ($line -eq 'BEGIN:VALARM') { $inAlarm = $true; continue }
        if ($line -eq 'END:VALARM') { $inAlarm = $false; continue }
        if ($inAlarm) { continue }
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
        try {
            if ($line -match '^(?:(\d{4})-)?(\d{1,2})-(\d{1,2})(?:\s+(\d{1,2}:\d{2}))?\s+(.+)$') {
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
        }
        catch { continue }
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
function Format-DiskRate([double]$b) {
    if ($b -ge 1MB) { '{0:0.0} МБ/с' -f ($b / 1MB) } elseif ($b -ge 1KB) { '{0:0} КБ/с' -f ($b / 1KB) } else { '0 КБ/с' }
}
$script:ledSw = [System.Diagnostics.Stopwatch]::StartNew()
$ledTimer = [System.Windows.Threading.DispatcherTimer]::new()
$ledTimer.Interval = [TimeSpan]::FromMilliseconds(50)
$ledTimer.Add_Tick({
        if (-not (Test-Show 'drives') -or $script:leds.Count -eq 0) { return }
        $sec = $script:ledSw.Elapsed.TotalSeconds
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
                $l.el.ToolTip = 'Активність: ' + (Format-DiskRate ([double]$script:diskRate[$l.inst]))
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
        $st = if ($tx -match '(?i)світло\s+(зникло|вимкнул(?:ось|ося|и)|відключил(?:ось|ося|и))|^\s*\uD83D\uDD34') { 'off' } elseif ($tx -match '(?i)увімкнул(?:ось|ося|и)\s+світло|світло\s+(з.явилос[яь]|увімкнул(?:ось|ося|и)|повернул(?:ось|ося|и))|^\s*\uD83D\uDFE2') { 'on' } else { $null }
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
    $real = $(if ([string]$cfg.lightChannel) { $script:lightReal } else { $null })   # без каналу («світлобота») лишається лише графік
    $stText = @{ on = 'Світло є'; off = 'Світла немає'; mb = 'Можливе відключення'; na = 'Немає даних' }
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
    else { for ($i = $idx + 1; $i -lt $all.Count; $i++) { if ($all[$i] -ne 'mb') { $endI = $i; break } }; if ($endI -lt 0 -and $es -eq 'mb') { $big = 'до кінця доби'; $small = 'далі за графіком' } }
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
}
function Start-LightChannelFetch {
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
    $jb = $script:lightChJob; if (-not $jb -or $jb.State -in 'NotStarted', 'Running') { return }
    $script:lightChJob = $null
    try {
        if ($jb.State -eq 'Completed') { $h = (Receive-Job $jb) -join ''; Read-LightChannel $h; if ($script:lightReal) { ($script:lightReal | ConvertTo-Json -Compress) | Set-Content $lightRealCache -Encoding utf8 }; Update-Light }
        else { Log "light channel: $($jb.State)"; $script:lightChAt = (Get-Date).AddSeconds(60) }
    }
    catch { Log "light channel: $($_.Exception.Message)"; $script:lightChAt = (Get-Date).AddSeconds(60) }
    finally { Remove-Job $jb -Force -ErrorAction SilentlyContinue }
}
function Receive-LightFetch {
    $jb = $script:lightJob; if (-not $jb -or $jb.State -in 'NotStarted', 'Running') { return }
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
if ((Test-Show 'light') -and [string]$cfg.lightChannel -and (Test-Path $lightRealCache)) { try { $rr = Get-Content $lightRealCache -Raw -Encoding utf8 | ConvertFrom-Json; $script:lightReal = @{ state = $rr.state; since = $rr.since } } catch {} }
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
            if (Test-Show 'drives') { Update-DiskRates }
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
            if ($script:tick % 5 -eq 0 -and (Test-Show 'drives')) { Update-Drives }
            if (Test-Show 'weather') { Receive-WeatherFetch; if ($now -ge $script:wxNext) { Start-WeatherFetch } }
            Update-ExtraTick $now
        }
        catch { Log "tick: $($_.Exception.Message)" }
    })

# ---------- дублювання на інших моніторах (жива копія тієї ж картинки; її теж можна тягати) ----------
# клік по дублікату: знаходимо елемент справжнього віджета під курсором і шлемо йому ту саму подію миші
function Get-MirrorTarget($mw, $e) {
    try {
        $pt = $e.GetPosition($mw.Content); $sc = $RootPanel.LayoutTransform.Value.M11    # дублікат у масштабі віджета, а InputHitTest чекає координати до масштабування
        $pt = [Point]::new($pt.X / $sc, $pt.Y / $sc)
        return $RootPanel.InputHitTest($pt)
    }
    catch { Log "mirror hit: $($_.Exception.Message)"; return $null }
}
function Send-MirrorMouse($tg, [string]$evName) {
    try {
        $a = [System.Windows.Input.MouseButtonEventArgs]::new([System.Windows.Input.Mouse]::PrimaryDevice, [Environment]::TickCount, [System.Windows.Input.MouseButton]::Left)
        $a.RoutedEvent = [System.Windows.UIElement]::$evName
        $tg.RaiseEvent($a)
        Log "mirror click: $($tg.GetType().Name) $evName handled=$($a.Handled)"
        return [bool]$a.Handled
    }
    catch { Log "mirror send: $($_.Exception.Message)"; return $false }
}
# курсор над дублікатом: той самий, що був би над елементом справжнього віджета (рука над кнопками); шукаємо вгору по дереву, як це робить WPF
function Get-MirrorCursor($tg) {
    $v = $tg
    while ($v) {
        try { if ($v.Cursor) { return $v.Cursor } } catch { }
        try { $v = $(if ($v -is [System.Windows.Media.Visual]) { [System.Windows.Media.VisualTreeHelper]::GetParent($v) } else { [System.Windows.LogicalTreeHelper]::GetParent($v) }) } catch { $v = $null }
    }
    return [System.Windows.Input.Cursors]::Arrow
}
$script:mirrors = [System.Collections.ArrayList]::new(); $script:mirrorHandles = @()
function Update-Mirrors([switch]$Resize) {
    try {
        # лише розмір змінився: підганяємо наявні вікна дублікатів замість закрити й створити (мигтіння)
        if ($Resize -and $script:mirrors.Count -gt 0 -and [bool]$cfg.mirror -and $script:hwnd -and -not $script:editMode) {
            $dpi = [VisualTreeHelper]::GetDpi($win).DpiScaleX
            $cur = [System.Windows.Forms.Screen]::FromHandle($script:hwnd)
            $others = @([System.Windows.Forms.Screen]::AllScreens | Where-Object { $_.DeviceName -ne $cur.DeviceName })
            if ($others.Count -eq $script:mirrors.Count) {
                $relX = [int]($win.Left * $dpi) - $cur.WorkingArea.Left; $relY = [int]($win.Top * $dpi) - $cur.WorkingArea.Top
                $wpx = [int]($win.ActualWidth * $dpi); $hpx = [int]($win.ActualHeight * $dpi)
                $sc = $RootPanel.LayoutTransform.Value.M11
                $za = $(if ($script:deskUp) { [IntPtr](-1) } else { [IntPtr]1 })
                for ($i = 0; $i -lt $others.Count; $i++) {
                    $wa = $others[$i].WorkingArea
                    $x = [int][Math]::Max($wa.Left, [Math]::Min($wa.Left + $relX, $wa.Right - $wpx)); $y = [int][Math]::Max($wa.Top, [Math]::Min($wa.Top + $relY, $wa.Bottom - $hpx))
                    $mw = $script:mirrors[$i]
                    $mw.Content.Width = $RootPanel.ActualWidth * $sc; $mw.Content.Height = $RootPanel.ActualHeight * $sc
                    $mw.Width = $win.ActualWidth; $mw.Height = $win.ActualHeight
                    [void][DW]::SetWindowPos($script:mirrorHandles[$i], $za, $x, $y, $wpx, $hpx, 0x10)
                }
                return
            }
        }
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
            # VisualBrush уже малює з LayoutTransform панелі, тож прямокутник сам не масштабується (інакше подвійне стискання і кліки мимо)
            $sc = $RootPanel.LayoutTransform.Value.M11
            $rect = [System.Windows.Shapes.Rectangle]::new(); $rect.Width = $RootPanel.ActualWidth * $sc; $rect.Height = $RootPanel.ActualHeight * $sc
            $rect.HorizontalAlignment = 'Left'; $rect.VerticalAlignment = 'Top'
            $vb = [VisualBrush]::new($RootPanel); $vb.Stretch = 'None'; $vb.AlignmentX = 'Left'; $vb.AlignmentY = 'Top'
            $rect.Fill = $vb; $mw.Content = $rect
            $mw.Show()
            $h = [System.Windows.Interop.WindowInteropHelper]::new($mw).Handle
            [void][DW]::SetWindowLong($h, -20, ([DW]::GetWindowLong($h, -20) -bor 0x80 -bor 0x08000000))
            $za = $(if ($script:deskUp) { [IntPtr](-1) } else { [IntPtr]1 })
            [void][DW]::SetWindowPos($h, $za, $x, $y, $wpx, $hpx, 0x10)
            $mw.Tag = $h
            $mw.add_MouseLeftButtonDown({ param($s, $e)
                    $tg = Get-MirrorTarget $s $e
                    # кнопка справжнього віджета обробила клік - перетягування не починаємо
                    if ($tg -and (Send-MirrorMouse $tg 'PreviewMouseLeftButtonDownEvent')) { $e.Handled = $true; return }
                    Start-Drag $s ([IntPtr]$s.Tag)
                })
            $mw.add_MouseMove({ param($s, $e)
                    Move-Drag
                    if (-not $script:drag) {
                        $tg = Get-MirrorTarget $s $e
                        $s.Cursor = $(if ($tg) { Get-MirrorCursor $tg } else { [System.Windows.Input.Cursors]::Arrow })
                    }
                })
            $mw.add_MouseLeftButtonUp({ param($s, $e)
                    $d = $script:drag; $cp = [System.Windows.Forms.Cursor]::Position
                    # клік без перетягування: віддаємо відпускання кнопки елементу (наприклад, зміна діапазону знімка Сонця)
                    if ((-not $d) -or ([Math]::Abs($cp.X - $d.cx) -le 4 -and [Math]::Abs($cp.Y - $d.cy) -le 4)) {
                        $tg = Get-MirrorTarget $s $e
                        if ($tg) { [void](Send-MirrorMouse $tg 'MouseLeftButtonUpEvent') }
                    }
                    End-Drag
                })
            $mw.add_MouseWheel({ param($s, $e)
                    $tg = Get-MirrorTarget $s $e
                    if ($tg) {
                        try {
                            $a = [System.Windows.Input.MouseWheelEventArgs]::new([System.Windows.Input.Mouse]::PrimaryDevice, [Environment]::TickCount, $e.Delta)
                            $a.RoutedEvent = [System.Windows.UIElement]::MouseWheelEvent
                            $tg.RaiseEvent($a)
                        }
                        catch { Log "mirror wheel: $($_.Exception.Message)" }
                    }
                })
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
}
function Update-ColFill {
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
$script:cardH = $null
function Log-CardDelta {
    try {
        $cur = @{}
        foreach ($k in $script:cardMap.Keys) { $c = $script:cardMap[$k][1]; if ($c.Visibility -eq 'Visible') { $cur[$k] = [int]$c.ActualHeight } }
        if ($script:cardH) {
            $d = @()
            foreach ($k in $cur.Keys) { if (-not $script:cardH.ContainsKey($k)) { $d += "+$k" } elseif ($script:cardH[$k] -ne $cur[$k]) { $d += "$k $($script:cardH[$k])->$($cur[$k])" } }
            foreach ($k in $script:cardH.Keys) { if (-not $cur.ContainsKey($k)) { $d += "-$k" } }
            if ($d) { Log "fit-why: $($d -join '; ')" }
        }
        $script:cardH = $cur
    }
    catch { }
}
function Update-Fit {
    if (-not $script:hwnd) { return }
    Log-CardDelta
    $dpi = [VisualTreeHelper]::GetDpi($win).DpiScaleX
    $wa = [System.Windows.Forms.Screen]::FromHandle($script:hwnd).WorkingArea
    if ($isH) {
        if ([int]$cfg.columns -le 0) {
            $uMax = 1
            foreach ($pn in $Stack, $Stack2) { $u = 0; foreach ($c in $pn.Children) { if ($c.Visibility -eq 'Visible') { $u += $(if ($c.Width -gt [double]$cfg.width + 1) { 2 } else { 1 }) } }; if ($u -gt $uMax) { $uMax = $u } }
            $script:cols = $uMax
            $Stack.Width = $script:cols * ([double]$cfg.width + 8); $Stack2.Width = $Stack.Width; $win.Width = Get-WinWidth; $win.UpdateLayout()
        }
        $wpx = [int]($win.ActualWidth * $dpi); $hpx = [int]($win.ActualHeight * $dpi)
        $x = [int][Math]::Max($wa.Left, [Math]::Min([int]($win.Left * $dpi), $wa.Right - $wpx))
        $y = [int][Math]::Max($wa.Top, [Math]::Min([int]($win.Top * $dpi), $wa.Bottom - $hpx))
        if ($x -ne [int]($win.Left * $dpi) -or $y -ne [int]($win.Top * $dpi)) { [void][DW]::SetWindowPos($script:hwnd, [IntPtr]::Zero, $x, $y, 0, 0, 0x15) }
        return
    }
    $script:inFit = $true; $script:fillBusy = $true   # зміни розміру, які викликає сама підгонка, не повинні запускати її й дублікати повторно
    try {
        foreach ($c in $Stack2.Children) { $c.MinHeight = 0 }
        foreach ($c in $Stack.Children) { $c.MinHeight = 0 }
        # поточний масштаб не скидаємо (інакше на мить видно колонку в повний розмір - смикання);
        # ActualHeight панелі вже без LayoutTransform, тобто це природна висота
        $old = $RootPanel.LayoutTransform.Value.M11
        $win.Width = (Get-WinWidth) * $old; $win.UpdateLayout()
        $hpx = [int]($RootPanel.ActualHeight * $dpi)
        $availH = $wa.Bottom - [int]($win.Top * $dpi) - [int](14 * $dpi)
        $ideal = $(if ($hpx -gt $availH -and $availH -gt 300) { $availH / $hpx } else { 1.0 })
        # масштаб кроками по 2 %, і не росте назад через дрібниці (менше 4 %): інакше кожен рядок у картці "дихає" всім віджетом
        $sc = $(if ($ideal -ge 1.0) { 1.0 } else { [Math]::Floor($ideal * 50) / 50 })
        if ($old -le $ideal + 0.0005 -and ($sc - $old) -lt 0.04) { $sc = $old }
        if ([Math]::Abs($sc - $old) -gt 0.001) {
            $RootPanel.LayoutTransform = $(if ($sc -lt 1) { [ScaleTransform]::new($sc, $sc) } else { [Transform]::Identity })
            $win.Width = (Get-WinWidth) * $sc; $win.UpdateLayout()
            Log "refit: scale=$([Math]::Round($sc,2))"
        }
        [void](Update-ColFill)
        $win.UpdateLayout()
        $script:fitH = $RootPanel.ActualHeight
        $wpx = [int]($win.ActualWidth * $dpi); $hpx = [int]($win.ActualHeight * $dpi)
        $x = [int][Math]::Max($wa.Left, [Math]::Min([int]($win.Left * $dpi), $wa.Right - $wpx))
        $y = [int][Math]::Max($wa.Top, [Math]::Min([int]($win.Top * $dpi), $wa.Bottom - $hpx))
        if ($x -ne [int]($win.Left * $dpi) -or $y -ne [int]($win.Top * $dpi)) { [void][DW]::SetWindowPos($script:hwnd, [IntPtr]::Zero, $x, $y, 0, 0, 0x15) }
    }
    finally { $script:inFit = $false; $script:fillBusy = $false }
}
# висота вмісту змінилась (диски, події, віджети, підключили флешку...) - підганяємо масштаб заново
$script:fitH = 0
# зміна висоти лише лівої колонки (прийшов новий текст тощо): перерахувати заповнення
$script:fillBusy = $false
$colFillHandler = { if ($script:placed -and -not $isH -and -not $script:fillBusy) { $script:fillBusy = $true; [void]$win.Dispatcher.BeginInvoke([Action] { try { if (Update-ColFill) { Update-Mirrors -Resize } } finally { $script:fillBusy = $false } }) } }
$Stack2.add_SizeChanged($colFillHandler); $Stack.add_SizeChanged($colFillHandler)
# список подій у календарі то порожній, то на 4-5 рядків: тримаємо найбільшу висоту, щоб колонка (і масштаб) не стрибали
$EventList.add_SizeChanged({ if ($EventList.ActualHeight -gt $EventList.MinHeight + 0.5) { $EventList.MinHeight = $EventList.ActualHeight } })
$RootPanel.add_SizeChanged({ if ($script:placed -and -not $script:inFit -and [Math]::Abs($RootPanel.ActualHeight - $script:fitH) -gt 1) { [void]$win.Dispatcher.BeginInvoke([Action] { Update-Fit; Update-Mirrors -Resize }) } })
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
$script:drag = $null; $script:wasDrag = $false
function Start-Drag($src, [IntPtr]$hw) {
    $script:wasDrag = $false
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
        $cp = [System.Windows.Forms.Cursor]::Position
        $script:wasDrag = ([Math]::Abs($cp.X - $d.cx) -gt 4 -or [Math]::Abs($cp.Y - $d.cy) -gt 4)
        Log "drag$(if ($d.mirror) { '(mirror)' }) start=($($d.x),$($d.y)) end=($($d.nx),$($d.ny)) screen=$($d.scr)"
        # дублікат перетягнули: справжнє вікно їде на те саме місце
        if ($d.mirror) { [void][DW]::SetWindowPos($script:hwnd, [IntPtr]::Zero, $d.nx, $d.ny, 0, 0, 0x15) }
        $cfg['monitor'] = $d.scr
        $cfg['left'] = [int][Math]::Round(($d.nx - $d.wa.Left) / $d.dpi)
        $cfg['top'] = [int][Math]::Round(($d.ny - $d.wa.Top) / $d.dpi)
        Save-Cfg
        if (-not $cfg.pinToDesktop) { $za = $(if ($script:deskUp) { [IntPtr](-1) } else { [IntPtr]1 }); [void][DW]::SetWindowPos($script:hwnd, $za, 0, 0, 0, 0, 0x13) }
        if ($d.mirror) { [void]$win.Dispatcher.BeginInvoke([Action] { Update-Mirrors }) } else { Update-Mirrors }
    }
    catch { Log "dragend: $($_.Exception.Message)" }
}
$win.Add_MouseLeftButtonDown({ Start-Drag $win $script:hwnd })
$win.Add_MouseMove({ Move-Drag })
$win.Add_MouseLeftButtonUp({ End-Drag })

# ---------- режим редагування: перетягування карток мишею ----------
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
    if ($script:cdrag) {
        try { Clear-DropHl; $script:cdrag.src.ReleaseMouseCapture() } catch { }
        $script:cdrag = $null
    }
    $script:editMode = $on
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
$script:restarting = $false
function Restart-Widget {
    if ($script:restarting) { return }
    $script:restarting = $true
    Stop-MediaHelper
    try { $script:mutex.ReleaseMutex() } catch { }
    $ni.Visible = $false
    $vbs = Join-Path $root 'DesktopWidget.vbs'
    if (Test-Path -LiteralPath $vbs) { Start-Process (Join-Path $env:SystemRoot 'System32\wscript.exe') -ArgumentList "`"$vbs`"" }
    else {
        $psi = [System.Diagnostics.ProcessStartInfo]::new((Get-Process -Id $PID).Path, "-STA -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$PSCommandPath`"")
        $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
        $pr = [System.Diagnostics.Process]::Start($psi); if ($pr) { $pr.Dispose() }
    }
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
    $isDyn = ($k -in 'media', 'tv') -or $script:phones.Contains($k)
    if (-not $s.Checked) {
        $script:cardMap[$k][1].Visibility = 'Collapsed'
        if ($k -eq 'media') { Stop-MediaHelper }
    }
    else {
        if (-not $isDyn) { $script:cardMap[$k][1].Visibility = 'Visible' }
        switch ($k) {
            'weather' { $script:wxNext = Get-Date }
            'light' { $script:lightFetchAt = Get-Date; $script:lightChAt = Get-Date; Update-Light }
            'battery' { Update-Battery }
            'gauges' { Update-Stats }
            'drives' { Update-Drives }
            'media' { $script:mdStartAt = [datetime]::MinValue; Receive-Media }
            'net' { Update-Net }
            'moon' { Update-Moon }
            'procs' { Update-Procs }
        }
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
    alert = '🚨'; air = '🍃'; rates = '💰'; net = '🌐'; moon = '🌙'; phone = '📱'; space = '☀'; procs = '⚙'; hist = '🔬'; media = '🎵'; tv = '📺'; timer = '⏱' }
function New-MenuIcon([string]$ch) {
    # кольорові значки Twemoji з папки icons (CC-BY 4.0); якщо файлу нема - чорно-біле емодзі через WPF
    $png = Join-Path (Join-Path $PSScriptRoot 'icons') ([char]::ConvertToUtf32($ch, 0).ToString('x') + '.png')
    if (Test-Path -LiteralPath $png) {
        $ms = $null
        try {
            $ms = [System.IO.MemoryStream]::new([System.IO.File]::ReadAllBytes($png))
            $src = [System.Drawing.Bitmap]::new($ms)
            $dst = [System.Drawing.Bitmap]::new(16, 16); $gr = [System.Drawing.Graphics]::FromImage($dst)
            $gr.InterpolationMode = 'HighQualityBicubic'; $gr.SmoothingMode = 'HighQuality'; $gr.DrawImage($src, 0, 0, 16, 16); $gr.Dispose(); $src.Dispose()
            return $dst
        }
        catch { }
        finally { if ($ms) { $ms.Dispose() } }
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
try { [void]$app.Run($win) }
finally {
    try { $timer.Stop(); $ledTimer.Stop() } catch { }
    Stop-MediaHelper
    foreach ($m in @($script:mirrors)) { try { $m.Close() } catch { } }
    $jobs = @($script:extraJobs.Values) + @($script:evJobs.Values) + @($script:lightJob, $script:lightChJob, $script:wxJob)
    foreach ($jb in $jobs) { if ($jb) { try { Stop-Job $jb -ErrorAction SilentlyContinue; Remove-Job $jb -Force -ErrorAction SilentlyContinue } catch { } } }
    foreach ($pc in @($script:netIn) + @($script:netOut) + @($script:diskPc.Values)) { if ($pc) { try { $pc.Dispose() } catch { } } }
    try { if ($script:pinger) { $script:pinger.Dispose() } } catch { }
    try { $ni.Visible = $false; $ni.Dispose() } catch { }
    try { if ($script:mutex) { $script:mutex.Dispose() } } catch { }
}