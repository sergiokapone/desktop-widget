# Малює icon.ico (годинник на синьому тлі) кількох розмірів. Запуск: pwsh make-icon.ps1
Add-Type -AssemblyName System.Drawing
$sizes = 16, 20, 24, 32, 48, 64, 256
function New-IconBitmap([int]$s) {
    $bmp = [System.Drawing.Bitmap]::new($s, $s, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'; $g.Clear([System.Drawing.Color]::Transparent)
    # тло: заокруглений квадрат із синім градієнтом
    $r = [Math]::Max(2, $s * 0.24); $d = $r * 2
    $path = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $path.AddArc(0, 0, $d, $d, 180, 90); $path.AddArc($s - $d - 1, 0, $d, $d, 270, 90)
    $path.AddArc($s - $d - 1, $s - $d - 1, $d, $d, 0, 90); $path.AddArc(0, $s - $d - 1, $d, $d, 90, 90); $path.CloseFigure()
    $br = [System.Drawing.Drawing2D.LinearGradientBrush]::new([System.Drawing.PointF]::new(0, 0), [System.Drawing.PointF]::new(0, $s),
        [System.Drawing.Color]::FromArgb(255, 74, 163, 240), [System.Drawing.Color]::FromArgb(255, 28, 98, 188))
    $g.FillPath($br, $path)
    # циферблат
    $c = $s / 2.0; $fr = $(if ($s -lt 28) { $s * 0.41 } else { $s * 0.355 })
    $g.FillEllipse([System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(255, 246, 249, 252)), $c - $fr, $c - $fr, 2 * $fr, 2 * $fr)
    # мітки 12/3/6/9 (лише на великих розмірах)
    if ($s -ge 32) {
        $tick = [System.Drawing.Pen]::new([System.Drawing.Color]::FromArgb(255, 27, 39, 51), [Math]::Max(1.0, $s * 0.025))
        foreach ($a in 0, 90, 180, 270) {
            $rad = $a * [Math]::PI / 180
            $g.DrawLine($tick, $c + ($fr * 0.80) * [Math]::Sin($rad), $c - ($fr * 0.80) * [Math]::Cos($rad), $c + ($fr * 0.93) * [Math]::Sin($rad), $c - ($fr * 0.93) * [Math]::Cos($rad))
        }
    }
    # стрілки: 10:10
    $dark = [System.Drawing.Color]::FromArgb(255, 27, 39, 51)
    $hw = $(if ($s -lt 28) { 1.5 } else { [Math]::Max(1.6, $s * 0.085) })
    $hands = if ($s -lt 28) { @(@(90, 0.55, $hw), @(0, 0.78, $hw)) } else { @(@(-60, 0.50, $hw), @(60, 0.74, ($hw * 0.8))) }   # малі розміри: 3:00 читається краще за 10:10
    foreach ($h in $hands) {
        $rad = $h[0] * [Math]::PI / 180
        $pen = [System.Drawing.Pen]::new($dark, [single]$h[2]); $pen.StartCap = 'Round'; $pen.EndCap = 'Round'
        $g.DrawLine($pen, $c, $c, $c + ($fr * $h[1]) * [Math]::Sin($rad), $c - ($fr * $h[1]) * [Math]::Cos($rad))
    }
    $dot = [Math]::Max(1.5, $s * 0.06)
    if ($s -ge 32) { $g.FillEllipse([System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(255, 229, 64, 45)), $c - $dot, $c - $dot, 2 * $dot, 2 * $dot) }
    $g.Dispose(); $bmp
}
$pngs = foreach ($s in $sizes) {
    $b = New-IconBitmap $s; $ms = [System.IO.MemoryStream]::new(); $b.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png); ,$ms.ToArray()
}
$out = [System.IO.MemoryStream]::new(); $bw = [System.IO.BinaryWriter]::new($out)
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$sizes.Count)
$off = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $dim = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32); $bw.Write([uint32]$pngs[$i].Length); $bw.Write([uint32]$off)
    $off += $pngs[$i].Length
}
foreach ($p in $pngs) { $bw.Write($p) }
[System.IO.File]::WriteAllBytes((Join-Path $PSScriptRoot 'icon.ico'), $out.ToArray())
Write-Host "icon.ico written ($($sizes -join ', ') px)"


