# List all windows of a process with rects + exstyles.
# Usage: ./winlist.ps1 [-proc fasttr]
param([string]$proc = "fasttr")
$src = @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class WEnum {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr p, EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrW(IntPtr h, int i);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L,T,R,B; }
}
"@
Add-Type -TypeDefinition $src -Language CSharp
$procId = (Get-Process -Name $proc -ErrorAction SilentlyContinue | Select-Object -First 1).Id
if (-not $procId) { Write-Host "process not found: $proc"; exit 1 }
$cb = [WEnum+EnumProc]{ param($h,$l)
  $wpid = 0; [void][WEnum]::GetWindowThreadProcessId($h,[ref]$wpid)
  if ($wpid -eq $procId) {
    $r = New-Object WEnum+RECT; [void][WEnum]::GetWindowRect($h,[ref]$r)
    $t = New-Object System.Text.StringBuilder 256; [void][WEnum]::GetWindowTextW($h,$t,256)
    $ex = [WEnum]::GetWindowLongPtrW($h,-20).ToInt64()
    Write-Host ("TOP   {0:X8} ex={1:X8} vis={2} '{3}' [{4},{5}-{6},{7}] TR={8}" -f $h.ToInt64(),$ex,[WEnum]::IsWindowVisible($h),$t.ToString(),$r.L,$r.T,$r.R,$r.B,(($ex -band 0x20) -ne 0))
    $cc = [WEnum+EnumProc]{ param($c,$l2)
      $cr = New-Object WEnum+RECT; [void][WEnum]::GetWindowRect($c,[ref]$cr)
      $cn = New-Object System.Text.StringBuilder 256; [void][WEnum]::GetClassNameW($c,$cn,256)
      $cex = [WEnum]::GetWindowLongPtrW($c,-20).ToInt64()
      Write-Host ("  CHD {0:X8} ex={1:X8} vis={2} cls={3} [{4},{5}-{6},{7}] TR={8}" -f $c.ToInt64(),$cex,[WEnum]::IsWindowVisible($c),$cn.ToString(),$cr.L,$cr.T,$cr.R,$cr.B,(($cex -band 0x20) -ne 0))
      return $true
    }
    [void][WEnum]::EnumChildWindows($h,$cc,[IntPtr]::Zero)
  }
  return $true
}
[void][WEnum]::EnumWindows($cb,[IntPtr]::Zero)
