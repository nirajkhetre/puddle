# Previews, the right-click menu, pinning and "Start with Windows", checked in the real app.
# Never moves the mouse: with PUDDLE_TEST=1 the bar trusts messages sent straight to it. Uses two small windows of its own.
param([string]$Out = "$PSScriptRoot\..\shots")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text; using System.Collections.Generic;
public static class B {
  public struct RECT { public int L, T, R, B; public override string ToString() { return L+","+T+" "+(R-L)+"x"+(B-T); } }
  delegate bool CB(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(CB c, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
  public static List<IntPtr> Find(string cls, string title) {
    var o = new List<IntPtr>();
    EnumWindows((h, l) => { var c = new StringBuilder(99); var t = new StringBuilder(99); GetClassName(h, c, 99); GetWindowText(h, t, 99);
      if ((String.IsNullOrEmpty(cls) || c.ToString() == cls) && (String.IsNullOrEmpty(title) || t.ToString().StartsWith(title)) && IsWindowVisible(h)) o.Add(h); return true; }, IntPtr.Zero);
    return o;
  }
  public static RECT Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return r; }
}
'@
[void][B]::SetProcessDpiAwarenessContext([IntPtr]-4)
$script:bad = 0
function Check($name, $ok, $note = '') { "{0}  {1}  {2}" -f $(if ($ok) { 'ok  ' } else { $script:bad++; 'FAIL' }), $name, $note }
function Until([scriptblock]$f, $ms = 5000) { $t = [Diagnostics.Stopwatch]::StartNew(); while ($t.ElapsedMilliseconds -lt $ms) { if (& $f) { return $true }; Start-Sleep -Milliseconds 25 }; $false }
if ([B]::Find('PuddleBar', $null).Count) { throw 'puddle is already running; quit it first' }

$exe = (Resolve-Path "$PSScriptRoot\..\target\release\puddle.exe").Path
$env:PUDDLE_HOME = Join-Path ([IO.Path]::GetTempPath()) "puddle-bubble-$PID"; $env:PUDDLE_TEST = '1'; $env:PUDDLE_TRACE = '1'
New-Item -ItemType Directory -Force $env:PUDDLE_HOME, $Out | Out-Null
$cfg = "$env:PUDDLE_HOME\puddle.txt"; $log = "$env:PUDDLE_HOME\puddle.log"
Set-Content $cfg "minutes=25`nchip=Clock"
$locked = [bool](Get-Process LogonUI -ErrorAction SilentlyContinue)
$sw = [B]::GetSystemMetrics(0); $sh = [B]::GetSystemMetrics(1); $s = $sw / 1536.0
$front0 = [B]::GetForegroundWindow()

# Two windows that don't take focus. Their process is what the bar groups them under.
$forms = @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing, System.Windows.Forms.Primitives, System.ComponentModel.Primitives, System.Drawing.Primitives, System.Runtime 'public class Quiet : System.Windows.Forms.Form { protected override bool ShowWithoutActivation { get { return true; } } }'
$n = 0
$all = foreach ($c in @(@('puddle test A', 'SeaGreen', 520, 320), @('puddle test B', 'IndianRed', 420, 420))) {
  $f = [Quiet]::new(); $f.Text = $c[0]; $f.BackColor = $c[1]; $f.StartPosition = 'Manual'; $f.Location = [Drawing.Point]::new(60 + 90 * $n, 90 + 60 * $n); $f.Size = [Drawing.Size]::new($c[2], $c[3])
  $l = [Windows.Forms.Label]::new(); $l.Text = $c[0].Substring(12); $l.Font = [Drawing.Font]::new('Segoe UI', 90, 'Bold'); $l.ForeColor = 'White'; $l.AutoSize = $true; $f.Controls.Add($l); $n++; $f
}
$left = @{ n = 2 }; $all | ForEach-Object { $_.Add_FormClosed({ if (--$left.n -eq 0) { [Windows.Forms.Application]::Exit() } }); $_.Show() }
[Windows.Forms.Application]::Run()
'@
$helper = Start-Process pwsh -ArgumentList '-NoProfile', '-WindowStyle', 'Hidden', '-EncodedCommand', ([Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($forms))) -PassThru -WindowStyle Hidden
$p = Start-Process $exe -PassThru
try {
  Check 'the bar and both test windows are up' ((Until { [B]::Find('PuddleBar', $null).Count -eq 1 } 10000) -and (Until { [B]::Find($null, 'puddle test').Count -eq 2 } 15000))
  $bar = [B]::Find('PuddleBar', $null)[0]; $br = [B]::Rect($bar); $barY = $br.B - $br.T - [int](38 * $s)
  function Send($m, $x, $y, $w = 0) { [void][B]::PostMessage($bar, $m, [IntPtr]$w, [IntPtr](([int]$y -shl 16) -bor ([int]$x -band 0xffff))) }
  function Click($x, $y) { Send 0x200 $x $y; Send 0x201 $x $y 1; Send 0x202 $x $y }
  # The app logs where each thing on the bar is; the last line for our windows' process wins.
  function Where-Is($key) { $m = Select-String -Path $log -Pattern "at (\d+) $([regex]::Escape($key))$" -ErrorAction SilentlyContinue | Select-Object -Last 1; if ($m) { [int]([int]$m.Matches[0].Groups[1].Value * $s) } }
  $key = 'app:' + (Get-Process -Id $helper.Id).Path.ToLower()
  [void](Until { Where-Is $key })
  $x = Where-Is $key
  Check 'they share one icon on the bar' ($null -ne $x) "at $x"

  function Peeks { [B]::Find('PuddlePeek', $null) }
  # Call before clicking anywhere in a preview: they must be previews of our windows, never of someone else's.
  function Ours { $m = Select-String -Path $log -Pattern ' peek for (.*)$' | Select-Object -Last 1; if (-not $m -or $m.Matches[0].Groups[1].Value -ne $key) { throw 'the previews are not of the test windows; nothing was clicked' } }
  function Snap($name) { # only the bubble itself, from the screen, because live previews exist nowhere else
    if ($locked) { return }
    $t = @(Peeks | ForEach-Object { [B]::Rect($_) }); if (-not $t) { return }
    $l = ($t.L | Measure-Object -Minimum).Minimum - [int](22 * $s); $tp = ($t.T | Measure-Object -Minimum).Minimum - [int](42 * $s); $w = ($t.R | Measure-Object -Maximum).Maximum + [int](22 * $s) - $l; $h = $sh - $tp
    $b = [Drawing.Bitmap]::new([int]$w, [int]$h); $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($l, $tp, 0, 0, $b.Size); $b.Save("$Out\$name.png"); $g.Dispose(); $b.Dispose()
  }
  Send 0x200 $x $barY
  $t = [Diagnostics.Stopwatch]::StartNew()
  Check 'resting on an app shows a live preview of each window' (Until { (Peeks).Count -eq 2 } 3000) "$($t.ElapsedMilliseconds) ms"
  [void](Until { $false } 350); Snap 'live-peek'
  $r = @(Peeks | ForEach-Object { [B]::Rect($_) } | Sort-Object L)
  Check 'previews keep their windows'' shapes' ([math]::Abs(($r[0].R - $r[0].L) - ($r[1].R - $r[1].L)) -gt 20) "$($r -join ' | ')"

  # The app orders previews front to back; read which is which from what a click does.
  Ours; Click ($r[0].L - $br.L + 20) ($r[0].T - $br.T + 40)
  Check 'clicking a preview puts it away' (Until { (Peeks).Count -eq 0 } 2000)
  Send 0x200 $x $barY; [void](Until { (Peeks).Count -eq 2 } 3000)
  $r = @(Peeks | ForEach-Object { [B]::Rect($_) } | Sort-Object L)
  Ours; Click ($r[1].R - $br.L - [int](9 * $s)) ($r[1].T - $br.T - [int](13 * $s))
  Check 'the x on a preview closes that window' (Until { [B]::Find($null, 'puddle test').Count -eq 1 } 3000)
  Check 'and the bubble shrinks to the one that is left' (Until { (Peeks).Count -eq 1 } 3000)
  $lone = [B]::Find($null, 'puddle test')[0]
  Send 0x2A3 0 0; [void][B]::ShowWindow($lone, 7); [void](Until { [B]::IsIconic($lone) }); Send 0x200 $x $barY
  $gone = -not (Until { (Peeks).Count -gt 0 } 1300)
  # The app lists the whole bar whenever it changes, so the last list tells whether our icon is still on it.
  $list = @(Get-Content $log | Where-Object { $_ -match ' at \d+ ' }); $last = $list | Select-Object -Last ($list.Count - (0..($list.Count - 1) | Where-Object { $list[$_] -match 'at \d+ start$' } | Select-Object -Last 1))
  Check 'a minimised window stays on the bar' ([bool]($last -match [regex]::Escape($key))) "$(($last | ForEach-Object { ($_ -split ' at \d+ ')[1] -replace '.*\\', '' }) -join ', ')"
  Check 'and shows its icon instead of a broken picture' $gone
  Send 0x2A3 0 0

  # Menu lines are 35 units high, counted up from the bubble's lower edge. Icons move when something is pinned, so the
  # position is read again each time, and nothing is clicked until the app says the open menu is for OUR windows.
  # Without that, "Close window" can land on whatever else is on this PC.
  function Menu($line, $of) {
    [void](Until { $false } 350)   # let a pin or unpin settle into the log
    $at = Where-Is $key; $seen = @(Select-String -Path $log -Pattern ' menu for ').Count
    Send 0x205 $at $barY
    [void](Until { @(Select-String -Path $log -Pattern ' menu for ').Count -gt $seen } 1500)
    $for = (Select-String -Path $log -Pattern ' menu for (.*)$' | Select-Object -Last 1).Matches[0].Groups[1].Value
    if ($for -ne $key) { Send 0x2A3 0 0; throw "the menu opened for $for, not for the test's own windows; nothing was clicked" }
    [void](Until { $false } 350)
    Click $at (($br.B - $br.T) - [int]((66 + 33.5 + 8 + ($of - $line - 0.5) * 35) * $s))
  }
  Menu 1 3
  Check 'Keep on bar pins it' (Until { (Test-Path $cfg) -and (Select-String -Quiet 'pin=.*pwsh' $cfg) } 2000)
  Menu 1 3
  Check 'Unpin from bar lets it go' (Until { -not (Select-String -Quiet 'pin=.*pwsh' $cfg) } 2000)
  Check 'and the other pins are kept' ((Select-String '^pin=' $cfg | Measure-Object).Count -ge 1) "$((Select-String '^pin=' $cfg | Measure-Object).Count) pins"
  Menu 2 3
  Check 'Close window closes it' (Until { [B]::Find($null, 'puddle test').Count -eq 0 } 3000)

  function Auto { (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -ErrorAction SilentlyContinue).puddle }
  if (Auto) { 'skip  Start with Windows  (already on, leaving it alone)' } else {
    function Open { Send 0x312 0 0 1; [void](Until { $false } 700) }
    $fx = (1536 - 740) / 2 + 268 + 60; $fy = 864 - 66 - 14 - 31
    Open; Click ($fx * $s) ($fy * $s - $br.T)
    Check 'Start with Windows writes the entry' (Until { Auto } 1500) "$(Auto)"
    Click ($fx * $s) ($fy * $s - $br.T)
    if (-not (Until { -not (Auto) } 1500)) { Open; Click ($fx * $s) ($fy * $s - $br.T) }
    Check 'and takes it away again' (Until { -not (Auto) } 1500)
  }
} finally {
  # If the bar never came up there is nothing to ask politely; its guard cleans up after a kill.
  if (-not $p.HasExited) { & $exe --quit; if (-not $p.WaitForExit(4000)) { $p.Kill() } }
  if (-not $helper.HasExited) { $helper.Kill() }
  [void][B]::SetForegroundWindow($front0)
  # Problems the app reported, and where each click landed if a check failed.
  if (Test-Path $log) { Get-Content $log | Where-Object { $_ -notmatch '^\s*\d+ ms  ' -or ($script:bad -and $_ -match 'click') } }
  Remove-Item -Recurse -Force $env:PUDDLE_HOME
}
if ($locked) { 'PC is locked: no picture of the previews was taken' }
if ($script:bad) { "$($script:bad) failed"; exit 1 } else { 'ALL GOOD' }
