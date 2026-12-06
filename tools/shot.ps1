# Usage: pwsh tools/shot.ps1 -Exe <exe> -Out <png> [-Seconds 4] [-Keys '^j'] [-Clicks '120,17;130,60'] [-Drag 'x1,y1,x2,y2'] [-AppArgs <args>]
# Starts the app, waits, optionally sends keys (SendKeys syntax) / clicks (window-relative px) / one drag,
# saves a screenshot of the main window, stops the app. Used for the look checks in docs/look.
param([string]$Exe, [string]$Out, [int]$Seconds = 4, [string]$Keys = '', [string]$Clicks = '', [string]$Drag = '', [string[]]$AppArgs = @())
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type @'
using System; using System.Runtime.InteropServices;
public class W { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; } }
'@
[W]::SetProcessDPIAware() | Out-Null
if ($AppArgs.Count -gt 0) { $p = Start-Process -FilePath $Exe -ArgumentList $AppArgs -PassThru } else { $p = Start-Process -FilePath $Exe -PassThru }
Start-Sleep -Seconds $Seconds
$p.Refresh()
$r = New-Object W+R
[W]::GetWindowRect($p.MainWindowHandle, [ref]$r) | Out-Null
[W]::SetForegroundWindow($p.MainWindowHandle) | Out-Null
Start-Sleep -Milliseconds 300
function Click($x, $y) { [W]::SetCursorPos($r.L + $x, $r.T + $y) | Out-Null; Start-Sleep -Milliseconds 150; [W]::mouse_event(2,0,0,0,[UIntPtr]::Zero); [W]::mouse_event(4,0,0,0,[UIntPtr]::Zero); Start-Sleep -Milliseconds 300 }
foreach ($c in ($Clicks -split ';' | Where-Object { $_ })) { $xy = $c -split ','; Click ([int]$xy[0]) ([int]$xy[1]) }
if ($Drag) {
  $d = $Drag -split ',' | ForEach-Object { [int]$_ }
  [W]::SetCursorPos($r.L + $d[0], $r.T + $d[1]) | Out-Null; Start-Sleep -Milliseconds 200
  [W]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
  foreach ($i in 1..10) { [W]::SetCursorPos($r.L + $d[0] + [int](($d[2]-$d[0])*$i/10), $r.T + $d[1] + [int](($d[3]-$d[1])*$i/10)) | Out-Null; Start-Sleep -Milliseconds 40 }
  [W]::mouse_event(4,0,0,0,[UIntPtr]::Zero); Start-Sleep -Milliseconds 300
}
if ($Keys) { [System.Windows.Forms.SendKeys]::SendWait($Keys); Start-Sleep -Milliseconds 400 }
$w = $r.Rt - $r.L; $h = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $h
[System.Drawing.Graphics]::FromImage($bmp).CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
$bmp.Save($Out)
Write-Output "window $w x $h"
Stop-Process -Id $p.Id -Force
