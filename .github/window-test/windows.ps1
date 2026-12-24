# Uses PetalStat on Windows as a person would, with real clicks and keys, and takes pictures.
#   windows.ps1 <folder with petalstat.exe> <folder for the pictures>
# For GitHub's machines: it starts and ends PetalStat, and switches its start with Windows on and off again.
param([Parameter(Mandatory)][string]$Folder, [Parameter(Mandatory)][string]$Pictures)

$ErrorActionPreference = 'Stop'
$failed = [System.Collections.Generic.List[string]]::new()
$settings = "$env:APPDATA\PetalStat"
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$begin = Get-Date

Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class Native {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int X, Y; }
    delegate bool EnumProc(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr data);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window, ref Point point);
    [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr window, int index);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int how);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, int data, UIntPtr extra);

    public static uint Owner(IntPtr window) { uint process; GetWindowThreadProcessId(window, out process); return process; }

    // The window with this title that can be seen, of a program with one of these ids.
    public static IntPtr Find(string title, int[] processes) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((window, data) => {
            if (!IsWindowVisible(window) || IsIconic(window) || Array.IndexOf(processes, (int)Owner(window)) < 0) return true;
            var text = new StringBuilder(200);
            GetWindowText(window, text, text.Capacity);
            if (text.ToString() != title) return true;
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }
}
'@

function Save-Screen([string]$name) {
    $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $image = [System.Drawing.Bitmap]::new($area.Width, $area.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($image)
    $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $image.Save("$Pictures\$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
    Write-Host "    picture: $name"
}

# A picture of one window, as Windows composes it, also when something else is in front of it.
function Save-Window([IntPtr]$window, [string]$name) {
    $r = [Native+Rect]::new()
    $null = [Native]::GetWindowRect($window, [ref]$r)
    $image = [System.Drawing.Bitmap]::new($r.Right - $r.Left, $r.Bottom - $r.Top)
    $graphics = [System.Drawing.Graphics]::FromImage($image)
    $dc = $graphics.GetHdc()
    $done = [Native]::PrintWindow($window, $dc, 2)
    $graphics.ReleaseHdc($dc)
    $image.Save("$Pictures\$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
    Write-Host "    picture: $name ($($image.Width)x$($image.Height), $done)"
}

function Add-Failure([string]$text) { Write-Host "::error::$text"; $failed.Add($text) }

# Waits up to 25 seconds for something to become true, and says whether it did.
function Expect([string]$text, [scriptblock]$condition) {
    foreach ($i in 1..50) {
        if (& $condition) { Write-Host "  ok: $text"; return }
        Start-Sleep -Milliseconds 500
    }
    Add-Failure $text
}

function Get-Running { @(Get-Process petalstat, petalstat-sensors -ErrorAction Ignore) }
function Get-Window([string]$title) { [Native]::Find($title, [int[]]@((Get-Running).Id)) }
function Close-Window([string]$title) { $null = [Native]::PostMessage((Get-Window $title), 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
function Test-Window([string]$title) { (Get-Window $title) -ne [IntPtr]::Zero }
function Send-Keys([string]$keys) { [System.Windows.Forms.SendKeys]::SendWait($keys); Start-Sleep -Milliseconds 700 }

function Invoke-Click([int]$x, [int]$y, [switch]$Right) {
    $down, $up = if ($Right) { 8, 16 } else { 2, 4 }
    $null = [Native]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 200
    [Native]::mouse_event($down, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 80
    [Native]::mouse_event($up, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 700
}

# A click in the window, so far from its right edge and from the top of what PetalStat draws (src/host/menu.rs).
function Invoke-WindowClick([int]$fromRight, [int]$fromTop) {
    $window = Get-Window PetalStat
    $r = [Native+Rect]::new(); $null = [Native]::GetClientRect($window, [ref]$r)
    $p = [Native+Point]::new(); $null = [Native]::ClientToScreen($window, [ref]$p)
    Invoke-Click ($p.X + $r.Right - $fromRight) ($p.Y + $fromTop)
}
function Invoke-Row([int]$row) { Invoke-WindowClick 160 (64 + 38 * $row + 19) }

# The part of the taskbar, or of the box behind its arrow, that has this name.
function Get-TrayPart([string]$name) {
    $a = [System.Windows.Automation.AutomationElement]
    $byName = [System.Windows.Automation.PropertyCondition]::new($a::NameProperty, $name)
    foreach ($class in 'TopLevelWindowForOverflowXamlIsland', 'Shell_TrayWnd') {
        $byClass = [System.Windows.Automation.PropertyCondition]::new($a::ClassNameProperty, $class)
        $bar = $a::RootElement.FindFirst('Children', $byClass)
        $part = if ($bar) { $bar.FindFirst('Descendants', $byName) }
        if ($part -and -not $part.Current.IsOffscreen -and -not $part.Current.BoundingRectangle.IsEmpty) { return $part.Current.BoundingRectangle }
    }
}

# Clicks PetalStat's icon. Windows keeps new icons in the box behind the arrow.
function Invoke-Icon([switch]$Right, [string]$Picture) {
    $icon = Get-TrayPart PetalStat
    if (-not $icon) {
        $arrow = Get-TrayPart 'Show Hidden Icons'
        if ($arrow) { Invoke-Click ($arrow.X + $arrow.Width / 2) ($arrow.Y + $arrow.Height / 2); Start-Sleep 2 }
        $icon = Get-TrayPart PetalStat
    }
    if ($Picture) { Save-Screen $Picture }
    if (-not $icon) { Write-Host '  the icon is not to be found'; return }
    Invoke-Click ($icon.X + $icon.Width / 2) ($icon.Y + $icon.Height / 2) -Right:$Right
}

# Chooses a line of the icon's menu with the arrow keys.
function Select-TrayLine([int]$line) {
    Invoke-Icon -Right
    Send-Keys ('{DOWN}' * $line + '{ENTER}')
}
$SHOW, $OVERLAY, $PREFERENCES, $MINIMIZE, $QUIT = 1, 2, 4, 5, 6

function Start-PetalStat([string]$exe, [string[]]$options, [string]$title = 'PetalStat') {
    Write-Host "== $exe $options"
    if ($options) { Start-Process "$Folder\$exe" $options } else { Start-Process "$Folder\$exe" }
    Expect 'its window opens' { Test-Window $title }
    $null = [Native]::SetForegroundWindow((Get-Window $title))
    Start-Sleep 6
}

(Get-CimInstance Win32_OperatingSystem).Caption
(Get-CimInstance Win32_Processor).Name
if (Get-Command Set-DisplayResolution -ErrorAction Ignore) { $null = Set-DisplayResolution -Width 1920 -Height 1080 -Force }
(New-Object -ComObject Shell.Application).MinimizeAll()
Start-Sleep 3

Start-PetalStat petalstat.exe
$window = Get-Window PetalStat
Save-Screen 1-screen
Save-Window $window 1-window

# On GitHub's ARM machines a setup page of Windows covers the screen, and there is no taskbar. Clicks would land in it.
$r = [Native+Rect]::new(); $null = [Native]::GetWindowRect($window, [ref]$r)
$middle = [Native+Point]::new(); $middle.X = ($r.Left + $r.Right) / 2; $middle.Y = ($r.Top + $r.Bottom) / 2
$infront = [Native]::Owner([Native]::WindowFromPoint($middle))
if ((Get-Running).Id -notcontains $infront) {
    Write-Host "  something else is in front: $((Get-Process -Id $infront).ProcessName); so no clicks here"
    $null = [Native]::PostMessage($window, 0x100, [IntPtr]0x4E, [IntPtr]0x310001)      # N, to this window only
    Expect 'N changes the theme' { (Get-Content "$settings\settings.properties" -ErrorAction Ignore) -match 'lotus' }
    Start-Sleep 3
    Save-Window $window 2-key-n
    Close-Window PetalStat
    Expect 'the close button ends it' { (Get-Running).Count -eq 0 }
    Start-PetalStat petalstat.exe '--overlay' 'PetalStat Overlay'
    Save-Window (Get-Window 'PetalStat Overlay') 3-overlay
    Close-Window 'PetalStat Overlay'
    Expect 'closing it ends it' { (Get-Running).Count -eq 0 }
} else {
    Write-Host '== keys'
    Invoke-Click ($r.Left + 300) ($r.Top + 14)       # its title bar, so that it has the keyboard
    Send-Keys n
    Expect 'N changes the theme' { (Get-Content "$settings\settings.properties" -ErrorAction Ignore) -match 'lotus' }
    Start-Sleep 3
    Save-Screen 2-key-n

    Write-Host '== the menu in the window'
    Invoke-WindowClick 62 31
    Save-Screen 3-menu
    Invoke-Row 5                     # Preferences...
    Invoke-Row 1
    Expect 'start with Windows is on' { (Get-ItemProperty $run).PetalStat }
    Write-Host "  $((Get-ItemProperty $run).PetalStat)"
    Save-Screen 4-preferences
    Invoke-Row 1
    Expect 'start with Windows is off' { -not (Get-ItemProperty $run).PSObject.Properties['PetalStat'] }
    Invoke-Row 2
    Expect 'always on top is on' { [Native]::GetWindowLong($window, -20) -band 8 }
    Invoke-Row 2
    Expect 'always on top is off' { -not ([Native]::GetWindowLong($window, -20) -band 8) }
    Send-Keys '{ESC}'
    Start-Sleep 2
    Expect 'Esc closes only the menu' { (Get-Running).Count -eq 1 }

    Write-Host '== the icon in the tray'
    $null = [Native]::ShowWindow($window, 6)
    Expect 'minimising hides the window' { -not (Test-Window PetalStat) }
    Invoke-Icon -Picture 5-tray
    Expect 'a click on the icon brings it back' { Test-Window PetalStat }
    Invoke-Icon -Right
    Save-Screen 6-tray-menu
    Send-Keys '{ESC}'
    Select-TrayLine $MINIMIZE
    Expect 'Minimize to tray hides the window' { -not (Test-Window PetalStat) }
    Start-Process "$Folder\petalstat.exe"
    Expect 'starting it again brings the window back' { Test-Window PetalStat }
    Start-Sleep 2
    Expect 'without a second copy' { (Get-Running).Count -eq 1 }
    Select-TrayLine $OVERLAY
    Expect 'Show Overlay opens the overlay' { Test-Window 'PetalStat Overlay' }
    Expect 'and hides the window' { -not (Test-Window PetalStat) }
    Start-Sleep 3
    Save-Screen 7-overlay-from-the-menu
    Select-TrayLine $SHOW
    Expect 'Show PetalStat brings the window back' { Test-Window PetalStat }
    Expect 'and closes the overlay' { (Get-Running).Count -eq 1 }
    Select-TrayLine $PREFERENCES
    Save-Screen 8-preferences-from-the-menu
    Select-TrayLine $QUIT
    Expect 'Quit ends it' { (Get-Running).Count -eq 0 }

    Start-PetalStat petalstat.exe '--overlay' 'PetalStat Overlay'
    $overlayWindow = Get-Window 'PetalStat Overlay'
    $before = [Native+Rect]::new(); $null = [Native]::GetWindowRect($overlayWindow, [ref]$before)
    $x = ($before.Left + $before.Right) / 2; $y = ($before.Top + $before.Bottom) / 2
    $null = [Native]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 300
    [Native]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    foreach ($i in 1..10) { Start-Sleep -Milliseconds 80; $null = [Native]::SetCursorPos($x - 60 * $i, $y + 30 * $i) }
    [Native]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    $now = [Native+Rect]::new()
    Expect 'it can be dragged' { $null = [Native]::GetWindowRect($overlayWindow, [ref]$now); $now.Left -lt $before.Left - 500 -and $now.Top -gt $before.Top + 200 }
    [Native]::mouse_event(0x800, 0, 0, 360, [UIntPtr]::Zero)
    Expect 'the wheel makes it bigger' { $null = [Native]::GetWindowRect($overlayWindow, [ref]$now); $now.Right - $now.Left -gt $before.Right - $before.Left }
    Start-Sleep 1
    Save-Screen 9-overlay
    Get-Content "$settings\overlay.properties"
    Send-Keys '{ESC}'
    Expect 'Esc closes it' { (Get-Running).Count -eq 0 }

    if (Test-Path "$Folder\petalstat-sensors.exe") {
        Start-PetalStat petalstat-sensors.exe
        Save-Screen 10-sensors
        Close-Window PetalStat
        Expect 'the close button ends it' { (Get-Running).Count -eq 0 }
    }
}

Write-Host '== what PetalStat says about its start, and a screenshot of its own'
$env:CPU_BLOOM_TIMING = 1; $env:CPU_BLOOM_AUTO_SCREENSHOT = 6; $env:CPU_BLOOM_EXIT_AFTER = 12
$env:CPU_BLOOM_PICTURES = $Pictures
$log = New-TemporaryFile
$p = Start-Process "$Folder\petalstat.exe" '--theme=plumeria' -PassThru -RedirectStandardError $log
$null = $p.Handle       # keeps its exit code
if (-not $p.WaitForExit(60000)) { Add-Failure 'it did not end by itself' }
elseif ($p.ExitCode -ne 0) { Add-Failure "it ended with $($p.ExitCode)" }
Get-Content $log

if (Test-Path $settings) { (Get-ChildItem $settings).Name }
Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Level = 2; StartTime = $begin } -ErrorAction Ignore |
    Where-Object Message -Match petalstat | ForEach-Object { Add-Failure 'a crash, see below'; $_.Message }
Write-Host "== $($failed.Count) failed"
exit [int]($failed.Count -gt 0)
