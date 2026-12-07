# Draws the pictures of the HostCon installer from the icon (docs/img/icona-256.png):
# the side panel of the first and last page (164x314) and the header (150x57), as 24-bit
# BMP, the format NSIS wants. Run again only to change them:
#   powershell -ExecutionPolicy Bypass -File packaging/windows/grafica.ps1
Add-Type -AssemblyName System.Drawing
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Split-Path -Parent (Split-Path -Parent $here)
$icon = [System.Drawing.Image]::FromFile((Join-Path $root "docs\img\icona-256.png"))

function New-Picture([int]$w, [int]$h) {
    $bmp = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.TextRenderingHint = 'AntiAliasGridFit'
    return @($bmp, $g)
}

# Side panel: the blue of the icon, the icon and the name.
$bmp, $g = New-Picture 164 314
$top = [System.Drawing.Color]::FromArgb(255, 0x2f, 0x7f, 0xc8)
$bottom = [System.Drawing.Color]::FromArgb(255, 0x1b, 0x4f, 0x8a)
$brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush ([System.Drawing.PointF]::new(0, 0)), ([System.Drawing.PointF]::new(0, 314)), $top, $bottom
$g.FillRectangle($brush, 0, 0, 164, 314)
$g.DrawImage($icon, 34, 70, 96, 96)
$font = New-Object System.Drawing.Font "Segoe UI", 15, ([System.Drawing.FontStyle]::Bold), ([System.Drawing.GraphicsUnit]::Pixel)
$format = New-Object System.Drawing.StringFormat
$format.Alignment = 'Center'
$g.DrawString("HostCon", $font, [System.Drawing.Brushes]::White, (New-Object System.Drawing.RectangleF 0, 178, 164, 24), $format)
$g.Dispose()
$bmp.Save((Join-Path $here "pannello.bmp"), [System.Drawing.Imaging.ImageFormat]::Bmp)
$bmp.Dispose()

# Header: white, the icon on the right.
$bmp, $g = New-Picture 150 57
$g.Clear([System.Drawing.Color]::White)
$g.DrawImage($icon, 101, 8, 41, 41)
$g.Dispose()
$bmp.Save((Join-Path $here "testata.bmp"), [System.Drawing.Imaging.ImageFormat]::Bmp)
$bmp.Dispose()
$icon.Dispose()
Get-ChildItem $here -Filter *.bmp | Select-Object Name, Length
