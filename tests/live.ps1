# Runs the real app with throwaway settings and checks it against Windows itself.
#   live.ps1            bar, work area, idle cost, drawer, drag a tool out, drop it on the bar
#   live.ps1 -Guard     also hides the Windows taskbar, kills puddle hard and checks the taskbar comes back
param([switch]$Guard, [string]$Out = "$PSScriptRoot\..\shots")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class W {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SystemParametersInfo(uint a, uint b, ref RECT r, uint c);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowRgnBox(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("shell32.dll")] public static extern IntPtr SHAppBarMessage(uint m, ref ABD d);
  public struct RECT { public int L, T, R, B; public override string ToString() { return L+","+T+" "+(R-L)+"x"+(B-T); } }
  public struct POINT { public int X, Y; }
  public struct ABD { public int cb; public IntPtr h; public uint msg, edge; public RECT rc; public IntPtr lp; }
  public static RECT Work() { var r = new RECT(); SystemParametersInfo(0x30, 0, ref r, 0); return r; }
  public static int BarState() { var d = new ABD(); d.cb = Marshal.SizeOf(d); return (int)SHAppBarMessage(4, ref d); }
  public static IntPtr L(int x, int y) { return (IntPtr)((y << 16) | (x & 0xffff)); }
}
'@
[void][W]::SetProcessDpiAwarenessContext([IntPtr]-4)
$script:bad = 0
function Check($name, $ok, $note = '') { "{0}  {1}  {2}" -f $(if ($ok) { 'ok  ' } else { $script:bad++; 'FAIL' }), $name, $note }
function Until([scriptblock]$f, $ms = 6000) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.ElapsedMilliseconds -lt $ms) { if (& $f) { return $true }; Start-Sleep -Milliseconds 40 }; $false }
# Pictures come from our own window, never from the screen, so they work while the PC is locked and show nothing private.
function Snap($name, $h) {
  $q = [W+RECT]::new(); [void][W]::GetWindowRect($h, [ref]$q)
  $b = [Drawing.Bitmap]::new($q.R - $q.L, $q.B - $q.T); $g = [Drawing.Graphics]::FromImage($b); $g.Clear([Drawing.Color]::FromArgb(40, 60, 90))
  $dc = $g.GetHdc(); $ok = [W]::PrintWindow($h, $dc, 2); $g.ReleaseHdc($dc); $b.Save("$Out\$name.png"); $g.Dispose(); $b.Dispose()
}
function Settle($most = 4000) { [void](Until { $p.Refresh(); $a = $p.TotalProcessorTime; Start-Sleep -Milliseconds 200; $p.Refresh(); ($p.TotalProcessorTime - $a).TotalMilliseconds -lt 5 } $most) }
function Cards { $n = 0; $h = [IntPtr]::Zero; while (($h = [W]::FindWindowEx([IntPtr]::Zero, $h, 'PuddleCard', [NullString]::Value)) -ne [IntPtr]::Zero) { $n++ }; $n }

function Skip($name, $why) { "skip  $name  ($why)" }
$locked = [bool](Get-Process LogonUI -ErrorAction SilentlyContinue)   # Explorer ignores auto-hide changes while locked

if ([W]::FindWindow('PuddleBar', [NullString]::Value) -ne [IntPtr]::Zero) { throw 'puddle is already running; quit it first' }
$exe = (Resolve-Path "$PSScriptRoot\..\target\release\puddle.exe").Path
$env:PUDDLE_TRACE = '1'
$env:PUDDLE_HOME = Join-Path ([IO.Path]::GetTempPath()) "puddle-live-$PID"
New-Item -ItemType Directory -Force $env:PUDDLE_HOME, $Out | Out-Null
$screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds; $sw = $screen.Width; $sh = $screen.Height; $s = $sw / 1536.0
$work0 = [W]::Work(); $state0 = [W]::BarState(); $tray = [W]::FindWindow('Shell_TrayWnd', [NullString]::Value); $front0 = [W]::GetForegroundWindow()
$mouse0 = [W+POINT]::new(); [void][W]::GetCursorPos([ref]$mouse0)
"start: screen ${sw}x$sh, work area $work0, taskbar state $state0, visible $([W]::IsWindowVisible($tray))"
try {
  Set-Content "$env:PUDDLE_HOME\puddle.txt" "minutes=25`nchip=Music`nchip=Volume`nchip=Battery`nchip=Clock`ncard=Clock,1016,70,0"
  $t = [Diagnostics.Stopwatch]::StartNew()
  $p = Start-Process $exe -PassThru
  $up = Until { ($script:bar = [W]::FindWindow('PuddleBar', [NullString]::Value)) -ne [IntPtr]::Zero -and [W]::IsWindowVisible($script:bar) }
  Check 'bar appears' $up "$($t.ElapsedMilliseconds) ms after launch"
  [void](Until { [W]::Work().B -lt $work0.B })
  Check 'maximised windows stop above it' ([W]::Work().B -eq $sh - [int][math]::Floor(76 * $s)) "work area $([W]::Work())"
  # Start measuring once it has gone quiet (icons loaded, springs at rest), or after 4 s if music keeps it moving.
  Settle
  [void][W]::SetCursorPos($sw / 2, $sh / 3); $still = [W+POINT]::new(); $c0 = $p.TotalProcessorTime; Start-Sleep 10; $p.Refresh(); $cpu = ($p.TotalProcessorTime - $c0).TotalMilliseconds / 100
  $gpu = (Get-Counter "\GPU Process Memory(pid_$($p.Id)_*)\Local Usage" -ErrorAction SilentlyContinue).CounterSamples | Measure-Object CookedValue -Sum
  [void][W]::GetCursorPos([ref]$still)
  if ($still.X -ne [int]($sw / 2) -or $still.Y -ne [int]($sh / 3)) { 'note: the mouse was used, so the next line is not an idle figure' }
  "cost while idle: {0:N2}% of one core, {1:N0} MB private, {2:N0} MB working set, {3:N0} MB on the graphics card, {4} threads" -f $cpu, ($p.PrivateMemorySize64 / 1MB), ($p.WorkingSet64 / 1MB), ($gpu.Sum / 1MB), $p.Threads.Count
  Snap 'live-bar' $bar

  # Open the drawer the way Alt+Space does. Messages go straight to our window, so nothing else is clicked.
  # The drawer closes when another window takes focus, so reopen it whenever it is needed.
  function IsOpen { $g = [W+RECT]::new(); [void][W]::GetWindowRgnBox($bar, [ref]$g); ($g.B - $g.T) -gt 300 * $s }
  function OpenDrawer { if (-not (IsOpen)) { [void][W]::PostMessage($bar, 0x312, [IntPtr]1, [IntPtr]::Zero); [void](Until { IsOpen } 1500) } }
  OpenDrawer; Settle 1500
  Snap 'live-drawer' $bar
  OpenDrawer; foreach ($ch in 'calc'.ToCharArray()) { [void][W]::PostMessage($bar, 0x102, [IntPtr][int]$ch, [IntPtr]::Zero) }
  Settle
  Snap 'live-search' $bar
  4..1 | ForEach-Object { [void][W]::PostMessage($bar, 0x102, [IntPtr]8, [IntPtr]::Zero) }; Settle

  # Drag the Battery tile onto the desktop, then the card back onto the bar.
  OpenDrawer; Settle 800; OpenDrawer
  $n0 = Cards
  $panelX = (1536 - 740) / 2; $panelY = 864 - 10 - 56 - 14 - 560
  $tx = [int](($panelX + 28 + 3 * 114.7 + 50) * $s); $ty = [int](($panelY + 120) * $s)
  function Go($hwnd, $msg, $x, $y) { [void][W]::SetCursorPos($x, $y); $q = [W+RECT]::new(); [void][W]::GetWindowRect($hwnd, [ref]$q); [void][W]::PostMessage($hwnd, $msg, [IntPtr]1, [W]::L($x - $q.L, $y - $q.T)); Start-Sleep -Milliseconds 16 }
  Go $bar 0x201 $tx $ty; Go $bar 0x200 ($tx + 20) ($ty - 20)
  Check 'dragging a tile tears off a card' (Until { (Cards) -eq $n0 + 1 } 2000)
  $card = [W]::FindWindowEx([IntPtr]::Zero, [IntPtr]::Zero, 'PuddleCard', [NullString]::Value)
  $ex = [int](200 * $s); $ey = [int](300 * $s)
  1..25 | ForEach-Object { $f = $_ / 25; Go $card 0x200 ([int]($tx + ($ex - $tx) * $f)) ([int]($ty + ($ey - $ty) * $f)) }
  Snap 'live-dragging' $card
  Go $card 0x202 $ex $ey
  Check 'the card is remembered' (Until { Select-String -Quiet 'card=Battery' "$env:PUDDLE_HOME\puddle.txt" } 3000)
  Go $card 0x201 $ex $ey
  $bx = [int](1100 * $s); $by = $sh - [int](38 * $s)
  1..25 | ForEach-Object { $f = $_ / 25; Go $card 0x200 ([int]($ex + ($bx - $ex) * $f)) ([int]($ey + ($by - $ey) * $f)) }
  Go $card 0x202 $bx $by
  Check 'dropping it on the bar turns it into a chip' (Until { (Cards) -eq $n0 } 3000) "$((Select-String 'card=Battery' "$env:PUDDLE_HOME\puddle.txt" | Measure-Object).Count) battery cards left"

  if ($Guard) {
    [void][W]::PostMessage($bar, 0x10, [IntPtr]::Zero, [IntPtr]::Zero); [void]$p.WaitForExit(5000)
    Check 'a normal quit gives the space back' (Until { [W]::Work().ToString() -eq $work0.ToString() }) "work area $([W]::Work())"
    Set-Content "$env:PUDDLE_HOME\puddle.txt" "replace=1`nchip=Volume`nchip=Clock"
    $p = Start-Process $exe -PassThru
    [void](Until { ($script:bar = [W]::FindWindow('PuddleBar', [NullString]::Value)) -ne [IntPtr]::Zero })
    Check 'replace mode hides the Windows taskbar' (Until { -not [W]::IsWindowVisible($tray) })
    if ($locked) { Skip 'its space is freed' 'PC is locked' } else { Check 'its space is freed' (Until { $q = [W]::Work(); ($q.B - $q.T) -eq $sh - [int][math]::Floor(76 * $s) }) "work area $([W]::Work())" }
    Start-Sleep 2   # two ticks, long enough for Explorer to have put it back
    Check 'it stays hidden' (-not [W]::IsWindowVisible($tray)) "work area $([W]::Work())"
    # The arrow is the last thing on the bar; the window's region ends 24 units after it.
    $g = [W+RECT]::new(); [void][W]::GetWindowRgnBox($bar, [ref]$g); $r = [W+RECT]::new(); [void][W]::GetWindowRect($bar, [ref]$r)
    $at = [W]::L($g.R - [int](50 * $s), ($r.B - $r.T) - [int](38 * $s))
    foreach ($m in 0x201, 0x202) { [void][W]::PostMessage($bar, $m, [IntPtr]1, $at) }
    $q = [W+RECT]::new()
    Check 'the arrow brings the Windows taskbar back' (Until { [void][W]::GetWindowRect($tray, [ref]$q); [W]::IsWindowVisible($tray) -and $q.B -gt 20 -and $q.T -lt $sh - 20 } 3000) "at $q"
    Check 'and it hides again by itself' (Until { -not [W]::IsWindowVisible($tray) } 12000)
    $p.Kill(); $p.WaitForExit()
    Check 'after a hard kill the taskbar comes back' (Until { [W]::IsWindowVisible($tray) }) "visible $([W]::IsWindowVisible($tray))"
    Check 'with its old settings' (Until { [W]::BarState() -eq $state0 }) "state $([W]::BarState()), was $state0"
    Check 'and the old work area' (Until { [W]::Work().ToString() -eq $work0.ToString() }) "work area $([W]::Work())"
    # Worst case: puddle and its guard both die. The manual way back must work.
    $p = Start-Process $exe -PassThru; [void](Until { -not [W]::IsWindowVisible($tray) })
    Get-Process puddle | Where-Object Path -eq $exe | Sort-Object { $_.Id -eq $p.Id } | Stop-Process -Force; [void]$p.WaitForExit(3000)
    Check 'with the guard killed too, the taskbar stays gone' (-not [W]::IsWindowVisible($tray))
    & $exe --restore
    Check 'and --restore brings it all back' (Until { [W]::IsWindowVisible($tray) -and [W]::Work().ToString() -eq $work0.ToString() }) "work area $([W]::Work())"
  }
} finally {
  if (-not $p.HasExited) { [void][W]::PostMessage([W]::FindWindow('PuddleBar', [NullString]::Value), 0x10, [IntPtr]::Zero, [IntPtr]::Zero); if (-not $p.WaitForExit(4000)) { $p.Kill() } }
  if (-not [W]::IsWindowVisible($tray)) { & $exe --restore }
  [void][W]::SetCursorPos($mouse0.X, $mouse0.Y); [void][W]::SetForegroundWindow($front0)
  if (Test-Path "$env:PUDDLE_HOME\puddle.log") { 'log:'; Get-Content "$env:PUDDLE_HOME\puddle.log" | Where-Object { $_ -notmatch '^\s*\d+ ms  ' -or $_ -match 'frames|drawer closed|bar on screen' } }
  Remove-Item -Recurse -Force $env:PUDDLE_HOME
}
"end: work area $([W]::Work()), taskbar state $([W]::BarState()), visible $([W]::IsWindowVisible($tray))"
if ($locked) { 'PC is locked: unlock it and run again to cover the skipped checks' }
if ($script:bad) { "$($script:bad) failed"; exit 1 } else { 'ALL GOOD' }
