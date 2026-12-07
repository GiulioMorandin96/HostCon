# Draws the HostCon icon: a blue rounded square with a white H, its two posts (the hosts)
# joined by a teal link. Writes hostcon.ico (PNG entries, 16 to 256 px) and icon-64.rgba
# (raw RGBA for the window icon), and icon-1024.png for macOS. Run again only to change the icon:
#   powershell -File assets/icona.ps1 -Out assets
param([string]$Out)
Add-Type -AssemblyName System.Drawing
New-Item -ItemType Directory -Force $Out | Out-Null

function New-Icon([int]$s) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.Clear([System.Drawing.Color]::Transparent)
    $k = $s / 256.0
    # Rounded square.
    $m = [Math]::Max(0.5, 8 * $k); $w = $s - 2 * $m; $r = 56 * $k
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc($m, $m, 2 * $r, 2 * $r, 180, 90)
    $path.AddArc($m + $w - 2 * $r, $m, 2 * $r, 2 * $r, 270, 90)
    $path.AddArc($m + $w - 2 * $r, $m + $w - 2 * $r, 2 * $r, 2 * $r, 0, 90)
    $path.AddArc($m, $m + $w - 2 * $r, 2 * $r, 2 * $r, 90, 90)
    $path.CloseFigure()
    $top = [System.Drawing.Color]::FromArgb(255, 0x2f, 0x7f, 0xc8)
    $bottom = [System.Drawing.Color]::FromArgb(255, 0x1b, 0x4f, 0x8a)
    $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush ([System.Drawing.PointF]::new(0, 0)), ([System.Drawing.PointF]::new(0, $s)), $top, $bottom
    $g.FillPath($brush, $path)
    # An H: two white posts (the hosts) joined by a teal link with a node in the middle.
    $t = 40 * $k
    if ($s -le 16) { $t = 3.0 } elseif ($s -le 24) { $t = 4.2 }
    $white = New-Object System.Drawing.Pen ([System.Drawing.Color]::White), $t
    $white.StartCap = 'Round'; $white.EndCap = 'Round'
    $g.DrawLine($white, 76 * $k, 66 * $k, 76 * $k, 190 * $k)
    $g.DrawLine($white, 180 * $k, 66 * $k, 180 * $k, 190 * $k)
    $teal = [System.Drawing.Color]::FromArgb(255, 0x6e, 0xe7, 0xd0)
    $link = New-Object System.Drawing.Pen $teal, ($t * 0.62)
    $g.DrawLine($link, 76 * $k, 128 * $k, 180 * $k, 128 * $k)
    if ($s -ge 32) {
        $d = $t * 1.05
        $g.FillEllipse((New-Object System.Drawing.SolidBrush $teal), 128 * $k - $d / 2, 128 * $k - $d / 2, $d, $d)
    }
    $g.Dispose()
    return $bmp
}

$sizes = 16, 24, 32, 48, 64, 256
$pngs = @()
foreach ($s in $sizes) {
    $bmp = New-Icon $s
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $pngs += , $ms.ToArray()
    $bmp.Save((Join-Path $Out "hostcon-$s.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    if ($s -eq 64) {
        # Raw RGBA, row by row from the top, for eframe's IconData.
        $raw = New-Object byte[] ($s * $s * 4)
        for ($y = 0; $y -lt $s; $y++) {
            for ($x = 0; $x -lt $s; $x++) {
                $c = $bmp.GetPixel($x, $y); $i = ($y * $s + $x) * 4
                $raw[$i] = $c.R; $raw[$i + 1] = $c.G; $raw[$i + 2] = $c.B; $raw[$i + 3] = $c.A
            }
        }
        [IO.File]::WriteAllBytes((Join-Path $Out "icon-64.rgba"), $raw)
    }
    $bmp.Dispose()
}

# ICO: header, one directory entry per size, then the PNG data.
$fs = [IO.File]::Create((Join-Path $Out "hostcon.ico"))
$bw = New-Object IO.BinaryWriter $fs
$bw.Write([UInt16]0); $bw.Write([UInt16]1); $bw.Write([UInt16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $d = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([byte]$d); $bw.Write([byte]$d); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([UInt16]1); $bw.Write([UInt16]32)
    $bw.Write([UInt32]$pngs[$i].Length); $bw.Write([UInt32]$offset)
    $offset += $pngs[$i].Length
}
foreach ($p in $pngs) { $bw.Write($p) }
$bw.Close()
Get-ChildItem $Out | Select-Object Name, Length

# macOS: the app icon is 1024×1024 with the square drawn at 824 px in the middle, as Apple's
# icons are; packaging/macos turns it into HostCon.icns with sips and iconutil.
$mac = New-Object System.Drawing.Bitmap 1024, 1024, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$g = [System.Drawing.Graphics]::FromImage($mac)
$g.Clear([System.Drawing.Color]::Transparent)
$inner = New-Icon 824
$g.DrawImage($inner, 100, 100, 824, 824)
$g.Dispose(); $inner.Dispose()
$mac.Save((Join-Path $Out "icon-1024.png"), [System.Drawing.Imaging.ImageFormat]::Png)
$mac.Dispose()
