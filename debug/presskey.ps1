# Press-and-hold a virtual key via SendInput (default: RControl = 0xA3).
# Requires the app to run with FASTTR_ALLOW_INJECTED=1 — the hook drops
# injected events otherwise.
# Usage: ./presskey.ps1 [-Seconds 1.5] [-Vk 0xA3]
param([double]$Seconds = 1.5, [int]$Vk = 0xA3)
$src = @"
using System;
using System.Runtime.InteropServices;
public class KB {
  [StructLayout(LayoutKind.Sequential)] public struct INPUT {
    public uint type; public INPUTUNION u;
  }
  [StructLayout(LayoutKind.Explicit)] public struct INPUTUNION {
    [FieldOffset(0)] public KEYBDINPUT ki;
  }
  [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT {
    public ushort wVk; public ushort wScan; public uint dwFlags;
    public uint time; public IntPtr dwExtraInfo;
  }
  [DllImport("user32.dll")] public static extern uint SendInput(uint n, INPUT[] i, int sz);
}
"@
Add-Type -TypeDefinition $src -Language CSharp
$down = New-Object KB+INPUT; $down.type = 1; $down.u = New-Object KB+INPUTUNION
$down.u.ki = New-Object KB+KEYBDINPUT; $down.u.ki.wVk = $Vk; $down.u.ki.dwFlags = 0
$up = New-Object KB+INPUT; $up.type = 1; $up.u = New-Object KB+INPUTUNION
$up.u.ki = New-Object KB+KEYBDINPUT; $up.u.ki.wVk = $Vk; $up.u.ki.dwFlags = 2
$r1 = [KB]::SendInput(1, @($down), [Runtime.InteropServices.Marshal]::SizeOf([type]([KB+INPUT])))
Write-Host "down sent (ret=$r1)"
Start-Sleep -Milliseconds ([int]($Seconds * 1000))
$r2 = [KB]::SendInput(1, @($up), [Runtime.InteropServices.Marshal]::SizeOf([type]([KB+INPUT])))
Write-Host "up sent (ret=$r2)"
if ($r1 -eq 0 -or $r2 -eq 0) { Write-Host "SendInput blocked (UIPI? elevated foreground window?)" }
