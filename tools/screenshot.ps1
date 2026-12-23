param([string]$Name = "rdpguard", [string]$Out = "$PSScriptRoot\shot.png", [int]$Id = 0, [int]$Width = 0, [int]$Height = 0,
  # Off-screen: out of the user's way, and the mouse leaves no hover in the picture.
  [switch]$Park,
  # Keys to press first, e.g. "tab tab enter down". Sent to that window only.
  [string]$Keys = "")
# Renders ONLY the target window (PrintWindow + PW_RENDERFULLCONTENT), never the screen,
# so whatever else is open on the desktop is not captured.
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  public static IntPtr Largest(uint pid) {
    IntPtr best = IntPtr.Zero; long area = 0;
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h)) { RECT r; GetWindowRect(h, out r);
        long a = (long)(r.R - r.L) * (r.B - r.T); if (a > area) { area = a; best = h; } }
      return true; }, IntPtr.Zero);
    return best; }
}
"@
Add-Type -AssemblyName System.Drawing
[W]::SetProcessDPIAware() | Out-Null
# Pick the instance that owns a visible window (a service instance runs in session 0 with none).
$hwnd = [IntPtr]::Zero
$procs = if ($Id) { Get-Process -Id $Id -ErrorAction Stop } else { Get-Process -Name $Name -ErrorAction Stop }
foreach ($p in $procs) {
  $h = [W]::Largest([uint32]$p.Id)
  if ($h -ne [IntPtr]::Zero) { $hwnd = $h; break }
}
if ($hwnd -eq [IntPtr]::Zero) { throw "no visible $Name window" }
if ([W]::IsIconic($hwnd)) {
  # Minimized windows don't render: restore without activation, parked off-screen (not in the user's way).
  [W]::ShowWindow($hwnd, 4) | Out-Null          # SW_SHOWNOACTIVATE
  [W]::SetWindowPos($hwnd, [IntPtr]::Zero, -4000, 0, 0, 0, 0x0015) | Out-Null  # NOSIZE|NOZORDER|NOACTIVATE
  Start-Sleep -Milliseconds 800
}
if ($Width -or $Height -or $Park) {
  # NOSENDCHANGING lets the window grow past the screen, so a long page is captured whole.
  $r0 = New-Object W+RECT
  [W]::GetWindowRect($hwnd, [ref]$r0) | Out-Null
  $nw = if ($Width) { $Width } else { $r0.R - $r0.L }
  $nh = if ($Height) { $Height } else { $r0.B - $r0.T }
  [W]::SetWindowPos($hwnd, [IntPtr]::Zero, $(if ($Park) { -4000 } else { 0 }), 0, $nw, $nh, 0x0414) | Out-Null  # NOZORDER|NOACTIVATE|NOSENDCHANGING
  Start-Sleep -Milliseconds 700
}
$codes = @{ tab = 9; enter = 13; escape = 27; space = 32; up = 38; down = 40 }
foreach ($k in $Keys -split "\s+" | Where-Object { $_ }) {
  if (-not $codes.ContainsKey($k)) { throw "unknown key: $k" }
  [W]::PostMessage($hwnd, 0x100, $codes[$k], 1) | Out-Null
  [W]::PostMessage($hwnd, 0x101, $codes[$k], 0xC0000001) | Out-Null
  Start-Sleep -Milliseconds 120
}
if ($Keys) { Start-Sleep -Milliseconds 400 }
$r = New-Object W+RECT
[W]::GetWindowRect($hwnd, [ref]$r) | Out-Null
$w = $r.R - $r.L; $h = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $h
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$ok = [W]::PrintWindow($hwnd, $hdc, 2)
$g.ReleaseHdc($hdc)
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"saved $Out ${w}x${h} printwindow=$ok"
