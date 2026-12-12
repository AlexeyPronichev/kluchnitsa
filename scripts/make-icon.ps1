# Рисует значок Ключницы: золотой ключ на тёмно-синем скруглённом квадрате.
# Каждый размер рисуется отдельно (у маленьких линии толще), чтобы значок читался и в 16 пикселей.
# Результат: assets\app.ico (для exe) и ui\icon.png (для окна).
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$root = Split-Path -Parent $PSScriptRoot

function New-RoundRect([single]$x, [single]$y, [single]$w, [single]$h, [single]$r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $r * 2
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    return $p
}

function Get-IconBitmap([int]$S) {
    $bmp = New-Object System.Drawing.Bitmap($S, $S, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.Clear([System.Drawing.Color]::Transparent)

    # Фон: тёмно-синий квадрат со скруглением и лёгким градиентом.
    $pad = [single]([math]::Max(0.5, $S * 0.02))
    $side = [single]($S - 2 * $pad)
    $shape = New-RoundRect $pad $pad $side $side ([single]($S * 0.23))
    $top = [System.Drawing.Color]::FromArgb(255, 0x2E, 0x3A, 0x63)
    $bottom = [System.Drawing.Color]::FromArgb(255, 0x14, 0x18, 0x26)
    $bg = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        (New-Object System.Drawing.PointF(0, 0)), (New-Object System.Drawing.PointF($S, $S)), $top, $bottom)
    $g.FillPath($bg, $shape)
    if ($S -ge 32) {
        $edge = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(70, 0x8F, 0xA8, 0xFF), [single]([math]::Max(1, $S / 128)))
        $g.DrawPath($edge, $shape)
    }

    # Ключ в сетке 24×24, как иконка в интерфейсе: кольцо, стержень, две бородки.
    $scale = if ($S -le 24) { 0.98 } elseif ($S -le 48) { 0.9 } else { 0.84 }
    $k = [single]($S / 24 * $scale)
    $ox = [single]($S / 2 - 11.5 * $k)
    $oy = [single]($S / 2 - 11.5 * $k)
    $stroke = if ($S -le 20) { 3.1 } elseif ($S -le 32) { 2.7 } elseif ($S -le 64) { 2.4 } else { 2.2 }
    $gold = [System.Drawing.Color]::FromArgb(255, 0xF5, 0xBE, 0x6A)
    $pen = New-Object System.Drawing.Pen($gold, [single]($stroke * $k))
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
    $P = { param([single]$x, [single]$y) New-Object System.Drawing.PointF(($ox + $x * $k), ($oy + $y * $k)) }

    $g.DrawEllipse($pen, [single]($ox + 4 * $k), [single]($oy + 11 * $k), [single](8 * $k), [single](8 * $k))
    $g.DrawLine($pen, (& $P 10.8 12.2), (& $P 19 4))
    $g.DrawLine($pen, (& $P 16 7), (& $P 19 10))
    $g.DrawLine($pen, (& $P 13.6 9.4), (& $P 15.8 11.6))

    $g.Dispose()
    return $bmp
}

$sizes = @(16, 20, 24, 32, 40, 48, 64, 128, 256)
$pngs = @()
foreach ($s in $sizes) {
    $bmp = Get-IconBitmap $s
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $pngs += , @($s, $ms.ToArray())
    if ($s -eq 256) { $bmp.Save((Join-Path $root 'ui\icon.png'), [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
}

# Файл .ico: заголовок, оглавление и картинки PNG (Windows понимает PNG внутри .ico).
New-Item -ItemType Directory -Force (Join-Path $root 'assets') | Out-Null
$ico = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter($ico)
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$pngs.Count)
$offset = 6 + 16 * $pngs.Count
foreach ($p in $pngs) {
    $s = $p[0]; $data = $p[1]
    $dim = if ($s -ge 256) { 0 } else { $s }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$data.Length); $w.Write([uint32]$offset)
    $offset += $data.Length
}
foreach ($p in $pngs) { $w.Write([byte[]]$p[1]) }
$w.Flush()
[System.IO.File]::WriteAllBytes((Join-Path $root 'assets\app.ico'), $ico.ToArray())
Write-Output ("значок готов: {0} размеров, {1:N0} КБ" -f $pngs.Count, ($ico.Length / 1KB))
