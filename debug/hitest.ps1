# Which window owns a screen point? Verifies click-through.
# Usage: ./hitest.ps1 -X 1280 -Y 1300 [-ProcId 1234]
param([int]$X = 0, [int]$Y = 0, [int]$ProcId = 0)
$src = @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class HP {
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(System.Drawing.Point p);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
}
"@
Add-Type -TypeDefinition $src -Language CSharp -ReferencedAssemblies System.Drawing
$h = [HP]::WindowFromPoint((New-Object System.Drawing.Point($X,$Y)))
$pid2 = 0; [void][HP]::GetWindowThreadProcessId($h,[ref]$pid2)
$t = New-Object System.Text.StringBuilder 256; [void][HP]::GetWindowTextW($h,$t,256)
$c = New-Object System.Text.StringBuilder 256; [void][HP]::GetClassNameW($h,$c,256)
$pn = (Get-Process -Id $pid2 -ErrorAction SilentlyContinue).ProcessName
Write-Host ("WindowFromPoint({0},{1}) -> hwnd={2:X8} pid={3} ({4}) cls={5} '{6}'" -f $X,$Y,$h.ToInt64(),$pid2,$pn,$c.ToString(),$t.ToString())
if ($ProcId -ne 0 -and $pid2 -eq $ProcId) { Write-Host "=> click SWALLOWED by target" } else { Write-Host "=> click falls through: $pn" }
