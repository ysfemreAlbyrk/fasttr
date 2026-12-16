# Crop a screen region to PNG under out/.
# NOTE: DirectComposition visuals (the overlay capsule, its blur) do NOT
# appear in BitBlt/CopyFromScreen captures — use it for regular windows.
# Usage: ./shot.ps1 -X 0 -Y 0 -W 2560 -H 200 [-Name capsule]
param([int]$X = 0, [int]$Y = 0, [int]$W = 800, [int]$H = 600, [string]$Name = "shot")
Add-Type -AssemblyName System.Drawing
$bmp = New-Object System.Drawing.Bitmap $W, $H
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($X, $Y, 0, 0, $bmp.Size)
$dir = Join-Path $PSScriptRoot "out"
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$path = Join-Path $dir "$Name.png"
$bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
Write-Host $path
