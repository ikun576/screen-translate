# 生成应用图标 assets/icon.ico（多尺寸 PNG 压缩 ICO），不依赖第三方库
param(
    [string]$OutPath = (Join-Path $PSScriptRoot '..\assets\icon.ico')
)

Add-Type -AssemblyName System.Drawing

function New-IconBitmap([int]$size) {
    $bmp = [System.Drawing.Bitmap]::new($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.Clear([System.Drawing.Color]::Transparent)

    $pad = [single]($size * 0.045)
    $w = [single]($size - $pad * 2)
    $r = [single]($size * 0.23) * 2.0
    $path = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $path.AddArc($pad, $pad, $r, $r, 180, 90)
    $path.AddArc($pad + $w - $r, $pad, $r, $r, 270, 90)
    $path.AddArc($pad + $w - $r, $pad + $w - $r, $r, $r, 0, 90)
    $path.AddArc($pad, $pad + $w - $r, $r, $r, 90, 90)
    $path.CloseFigure()

    $rect = [System.Drawing.RectangleF]::new($pad, $pad, $w, $w)
    $brush = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
        $rect,
        [System.Drawing.Color]::FromArgb(255, 59, 130, 246),
        [System.Drawing.Color]::FromArgb(255, 29, 78, 216),
        55.0
    )
    $g.FillPath($brush, $path)

    # 顶部柔和高光
    $glossRect = [System.Drawing.RectangleF]::new($pad, $pad, $w, [single]($w * 0.5))
    $gloss = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
        $glossRect,
        [System.Drawing.Color]::FromArgb(70, 255, 255, 255),
        [System.Drawing.Color]::FromArgb(0, 255, 255, 255),
        90.0
    )
    $g.SetClip($path)
    $g.FillRectangle($gloss, $glossRect)
    $g.ResetClip()

    # 白色「译」字
    $fontName = 'Microsoft YaHei UI'
    try {
        $family = [System.Drawing.FontFamily]::new($fontName)
    } catch {
        $family = [System.Drawing.FontFamily]::new('Segoe UI')
    }
    $style = if ($family.IsStyleAvailable([System.Drawing.FontStyle]::Bold)) {
        [System.Drawing.FontStyle]::Bold
    } else {
        [System.Drawing.FontStyle]::Regular
    }
    $font = [System.Drawing.Font]::new($family, [single]($size * 0.56), $style, [System.Drawing.GraphicsUnit]::Pixel)
    $sf = [System.Drawing.StringFormat]::new()
    $sf.Alignment = [System.Drawing.StringAlignment]::Center
    $sf.LineAlignment = [System.Drawing.StringAlignment]::Center
    $shadow = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(60, 0, 0, 40))
    $text = if ($family.Name -like 'Segoe*') { 'A' } else { '译' }
    $textRect = [System.Drawing.RectangleF]::new(0, [single]($size * 0.03), $size, $size)
    $g.DrawString($text, $font, $shadow, $textRect, $sf)
    $white = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::White)
    $g.DrawString($text, $font, $white, [System.Drawing.RectangleF]::new(0, 0, $size, $size), $sf)

    $white.Dispose(); $shadow.Dispose(); $sf.Dispose(); $font.Dispose()
    $gloss.Dispose(); $brush.Dispose(); $path.Dispose(); $g.Dispose()
    return $bmp
}

$sizes = @(16, 24, 32, 48, 64, 128, 256)
$images = @()
foreach ($s in $sizes) {
    $bmp = New-IconBitmap $s
    $ms = [System.IO.MemoryStream]::new()
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $images += , @($s, $ms.ToArray())
    $ms.Dispose()
    $bmp.Dispose()
}

$dir = Split-Path -Parent $OutPath
if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
$fs = [System.IO.File]::Create($OutPath)
$bw = [System.IO.BinaryWriter]::new($fs)
$bw.Write([uint16]0)
$bw.Write([uint16]1)
$bw.Write([uint16]$images.Count)
$offset = 6 + 16 * $images.Count
foreach ($img in $images) {
    $s = [int]$img[0]
    $data = [byte[]]$img[1]
    $dim = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([byte]$dim)
    $bw.Write([byte]$dim)
    $bw.Write([byte]0)
    $bw.Write([byte]0)
    $bw.Write([uint16]1)
    $bw.Write([uint16]32)
    $bw.Write([uint32]$data.Length)
    $bw.Write([uint32]$offset)
    $offset += $data.Length
}
foreach ($img in $images) {
    $bw.Write([byte[]]$img[1])
}
$bw.Flush(); $bw.Dispose(); $fs.Dispose()
Write-Output "已生成图标: $OutPath ($((Get-Item -LiteralPath $OutPath).Length) bytes)"