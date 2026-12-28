param([Parameter(Mandatory)][string]$Executable, [ValidateSet("Papka-Test", "Papka")][string]$ProfileDirectory = "Papka-Test")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class PapkaWindow {
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr w, int attribute, out int value, int size);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr w, out Rect r);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr w);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr w,int x,int y,int width,int height,bool repaint);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(long point);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll")] public static extern void mouse_event(int flags, int x, int y, int data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, int flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr w, int state);
    [DllImport("user32.dll")] private static extern bool OpenClipboard(IntPtr owner);
    [DllImport("user32.dll")] private static extern bool CloseClipboard();
    [DllImport("user32.dll")] private static extern IntPtr GetClipboardData(uint format);
    [DllImport("kernel32.dll")] private static extern UIntPtr GlobalSize(IntPtr block);
    [DllImport("kernel32.dll")] private static extern IntPtr GlobalLock(IntPtr block);
    [DllImport("kernel32.dll")] private static extern bool GlobalUnlock(IntPtr block);

    // One known test file, including the entire UNC parent. WinForms can
    // return only a MAX_PATH prefix from GetFileDropList; read CF_HDROP
    // directly and reject a truncated path or an unterminated DROPFILES.
    public static string SingleFileDrop() {
        for (int i = 0; !OpenClipboard(IntPtr.Zero); i++) {
            if (i >= 10) throw new Exception("Clipboard busy");
            System.Threading.Thread.Sleep(20);
        }
        try {
            var block = GetClipboardData(15);
            if (block == IntPtr.Zero) throw new Exception("No CF_HDROP");
            ulong size = GlobalSize(block).ToUInt64();
            if (size < 24 || size > 131072) throw new Exception("Invalid DROPFILES size");
            var bytes = GlobalLock(block);
            if (bytes == IntPtr.Zero) throw new Exception("Cannot read DROPFILES");
            try {
                int offset = Marshal.ReadInt32(bytes);
                if (offset < 20 || offset % 2 != 0 || offset > (int)size - 4 || Marshal.ReadInt32(bytes,16) == 0)
                    throw new Exception("Invalid UTF-16 DROPFILES header");
                string list = Marshal.PtrToStringUni(IntPtr.Add(bytes,offset), ((int)size-offset)/2);
                int end = list.IndexOf('\0');
                if (end <= 0 || end + 1 >= list.Length || list[end+1] != '\0')
                    throw new Exception("Expected one file and a double NUL");
                return list.Substring(0,end);
            } finally { GlobalUnlock(block); }
        } finally { CloseClipboard(); }
    }
}
'@
[void][PapkaWindow]::SetProcessDPIAware()
$out = (New-Item -Force -ItemType Directory ui-captures).FullName
$sample = Join-Path $env:RUNNER_TEMP ('Papka-UI-' + [guid]::NewGuid())
$folder = Join-Path $sample 'Грозный/РД/Чертежи'
New-Item -ItemType Directory -Path "$folder/Архив","$folder/focus-a","$folder/focus-b" -Force | Out-Null
foreach ($name in 'План ограждения.dwg','Расчёт распорки.xlsx','Узел крепления.pdf') {
    New-Item -ItemType File -Path (Join-Path $folder $name) | Out-Null
}
$start = [Diagnostics.ProcessStartInfo]::new((Resolve-Path $Executable).Path)
$start.UseShellExecute = $false
$start.Environment['USERPROFILE'] = $folder
$start.Environment['LOCALAPPDATA'] = $sample
if ($ProfileDirectory -eq 'Papka-Test' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
    $start.Environment['PAPKA_UI_TRACE'] = '1'
}
# Keep independent evidence when a pixel comparison fails. Safety and
# navigation preconditions (focus, coordinates, selected files) stay fatal.
$checkFailures = [Collections.Generic.List[string]]::new()
function Record-CheckFailure([string]$message) {
    $checkFailures.Add($message)
    Write-Warning $message
}
function Find-ParentCrumbX([int[]]$columns) {
    # From right to left the fixture ends with › Чертежи › РД. Glyphs
    # can have short internal gaps, but the chevrons have their own buttons.
    $runs = [Collections.Generic.List[object]]::new()
    foreach ($x in $columns) {
        if (!$runs.Count -or $x -gt $runs[-1][1] + 8) { $runs.Add(@($x,$x)) }
        else { $runs[-1][1] = $x }
    }
    if ($runs.Count -lt 4) { throw 'Missing parent breadcrumb in the address bar' }
    $rd, $before, $leaf, $after = $runs.GetRange($runs.Count-4, 4)
    if ($rd[1]-$rd[0] -lt 10 -or $rd[1]-$rd[0] -gt 22 -or $leaf[1]-$leaf[0] -lt 40 -or
        $before[1]-$before[0] -gt 7 -or $after[1]-$after[0] -gt 7) {
        throw 'Could not identify the parent breadcrumb; refusing a blind drop'
    }
    return [int](($rd[0] + $rd[1])/2)
}
function Find-FilterResetY($frame, [int]$centerX) {
    # At 96 DPI the light reset button has two 1 px horizontal edges.
    # Its title and detail can change height. Never click a guessed row.
    $edges = @(foreach ($y in 300..560) {
        $background = [int]$frame.GetPixel(($centerX + 100),$y).G
        $solid = $true
        for ($x = $centerX - 48; $x -le $centerX + 48; $x += 4) {
            if ($background - [int]$frame.GetPixel($x,$y).G -lt 30) { $solid = $false; break }
        }
        if ($solid) { $y }
    })
    if ($edges.Count -ne 2 -or $edges[1] - $edges[0] -ne 27) {
        throw "Cannot identify the 28 px filter reset button in frame 13: edges $edges"
    }
    return [int](($edges[0] + $edges[1] + 1) / 2)
}
# The top inset varies by theme. Reject isolated blue pixels and icons.
function Find-TabIndicator($strip, [int]$left, [int]$right) {
    foreach ($y in 32..36) {
        $run = 0
        for ($x = $left; $x -le $right; $x++) {
            $pixel = $strip.GetPixel($x,$y)
            if ($pixel.B -gt 200 -and $pixel.B -gt $pixel.R + 70) {
                $run++
            } else {
                if ($run -ge 72) { return @{ Start = ($x - $run); End = ($x - 1) } }
                $run = 0
            }
        }
        if ($run -ge 72) { return @{ Start = ($right - $run + 1); End = $right } }
    }
    throw 'Active tab indicator missing or clipped'
}
function Assert-TabCloseFrame($held, $away, [int]$closeX) {
    # The surviving RD tab may display its OWN tooltip or no tooltip at
    # all. At 96 DPI the RD path (~500 px) fits to the right of the mouse;
    # the closed deep path (~680 px) wraps to the left over the sidebar.
    $changed = 0
    for ($x = 568; $x -le 650; $x += 2) {
        for ($y = 68; $y -le 88; $y += 2) {
            if ($held.GetPixel($x,$y).ToArgb() -ne $away.GetPixel($x,$y).ToArgb()) { $changed++ }
        }
    }
    $first = -1
    $width = 0
    for ($x = 8; $x -lt $held.Width - 8; $x += 4) {
        $column = 0
        for ($y = 68; $y -le 88; $y += 4) {
            if ($held.GetPixel($x,$y).ToArgb() -ne $away.GetPixel($x,$y).ToArgb()) { $column++ }
        }
        if ($column -ge 4) {
            if ($first -eq -1) { $first = $x }
            $width += 4
        }
    }
    Write-Host "Tab close: changed samples $changed/462, tooltip x=$first width=$width"
    $absent = $changed -le 100 -and $width -le 8
    $current = $changed -gt 400 -and $first -ge $closeX -and $first -le $closeX+24 -and $width -ge 448 -and $width -le 556
    if (!$absent -and !$current) { Record-CheckFailure "Unexpected or stale tab tooltip: x=$first width=$width" }
}
if ($env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
    cargo run --locked --release --target x86_64-pc-windows-msvc -p filemanager-core --example desktop_perf
    if ($LASTEXITCODE -ne 0) { throw 'Ordering or transfer conflict regression' }
}
# A controlled desktop image for one isolated process. Never change OS settings.
$glassProbe = $ProfileDirectory -eq 'Papka-Test' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted'
if ($glassProbe) {
    $probeRoot = [IO.Directory]::CreateDirectory((Join-Path $sample 'glass-profile')).FullName
    $fixture = Join-Path $probeRoot 'color-field.png'
    $canvas = [Drawing.Bitmap]::new(512,320)
    $paint = [Drawing.Graphics]::FromImage($canvas)
    try {
        $paint.Clear([Drawing.Color]::FromArgb(28,115,224))
        $paint.FillEllipse([Drawing.Brushes]::Coral,242,-142,470,420)
        $paint.FillEllipse([Drawing.Brushes]::MediumTurquoise,-100,155,370,310)
        $paint.FillEllipse([Drawing.Brushes]::MediumPurple,215,148,420,320)
        $canvas.Save($fixture,[Drawing.Imaging.ImageFormat]::Png)
    } finally { $paint.Dispose(); $canvas.Dispose() }
    $start.Environment['PAPKA_TEST_WALLPAPER'] = $fixture
    $start.Environment['LOCALAPPDATA'] = $probeRoot
}
function Wait-ForPapkaWindow {
    $deadline = (Get-Date).AddSeconds(45)
    do {
        Start-Sleep -Milliseconds 250
        $app.Refresh()
        if ($app.HasExited) { throw "Papka exited before capture ($($app.ExitCode))" }
        $script:window = $app.MainWindowHandle
    } until ($window -ne [IntPtr]::Zero -or (Get-Date) -gt $deadline)
    if ($window -eq [IntPtr]::Zero) { throw 'No Papka window available for capture' }
    [void][PapkaWindow]::ShowWindow($window, 3)
    [void][PapkaWindow]::SetForegroundWindow($window)
}
$app = [Diagnostics.Process]::Start($start)
try {
    Wait-ForPapkaWindow
    function Assert-Focus {
        if ([PapkaWindow]::GetForegroundWindow() -ne $window) { throw 'Papka lost foreground focus' }
    }
    function Send-Key([string]$keys) {
        Assert-Focus
        [Windows.Forms.SendKeys]::SendWait($keys)
        Start-Sleep -Milliseconds 450
    }
    function Save-Frame([string]$name, [int]$expectedPanes) {
        # Papka writes the live split tree to its test profile every two seconds.
        $db = Join-Path $sample "$ProfileDirectory/workspaces.sqlite3"
        $query = @'
import pathlib, sqlite3, sys
db = pathlib.Path(sys.argv[1]).resolve().as_uri() + "?mode=ro"
with sqlite3.connect(db, uri=True) as conn:
    print(conn.execute("SELECT COUNT(*) FROM workspace_groups WHERE workspace_name='Default'").fetchone()[0])
'@
        $until = (Get-Date).AddSeconds(20)
        do {
            Start-Sleep -Milliseconds 500
            $panes = python -c $query $db
        } until ($panes -eq $expectedPanes -or (Get-Date) -gt $until)
        if ($panes -ne $expectedPanes) { throw "Expected $expectedPanes panes, session contains $panes" }

        Start-Sleep -Seconds 1
        Save-Window $name
    }
    function Save-Window([string]$name) {
        Assert-Focus
        $rect = [PapkaWindow+Rect]::new()
        if (![PapkaWindow]::GetWindowRect($window,[ref]$rect)) { throw 'Cannot locate Papka window' }
        $bounds = [Drawing.Rectangle]::FromLTRB($rect.Left,$rect.Top,$rect.Right,$rect.Bottom)
        $bounds = [Drawing.Rectangle]::Intersect($bounds,[Windows.Forms.Screen]::PrimaryScreen.Bounds)
        $bitmap = [Drawing.Bitmap]::new($bounds.Width,$bounds.Height)
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        try {
            $graphics.CopyFromScreen($bounds.Location,[Drawing.Point]::Empty,$bounds.Size)
            $bitmap.Save((Join-Path $out "$name.png"),[Drawing.Imaging.ImageFormat]::Png)
        } finally { $graphics.Dispose(); $bitmap.Dispose() }
    }
    if ($glassProbe) {
        Start-Sleep -Seconds 2
        Send-Key '{ESC}'
        Send-Key '^1'
        function Toggle-Glass {
            Send-Key '^,'
            Send-Key '{DOWN}'
            Send-Key ' '
            Send-Key '{ENTER}'
        }
        function Measure-Glass([string]$style, [string]$mode) {
            # Applying the first DWM transition can outlive Send-Key's
            # delay. Do not capture the translucent closing settings sheet.
            Start-Sleep -Seconds 2
            $backdrop = 0
            $hr = [PapkaWindow]::DwmGetWindowAttribute($window,38,[ref]$backdrop,4)
            Write-Host "Glass $style $mode DWM hr=$hr backdrop=$backdrop"
            Save-Window "glass-$style-$mode"
            [Windows.Forms.Cursor]::Position = [Drawing.Point]::new(360,143)
            Start-Sleep -Milliseconds 120
            [PapkaWindow]::mouse_event(8,0,0,0,[UIntPtr]::Zero)
            [PapkaWindow]::mouse_event(16,0,0,0,[UIntPtr]::Zero)
            Start-Sleep -Milliseconds 650
            Save-Window "glass-menu-$style-$mode"
            Send-Key '{ESC}'
            [Windows.Forms.Cursor]::Position = [Drawing.Point]::new(900,550)
            Start-Sleep -Milliseconds 350
        }
        foreach ($style in @('dark','light')) {
            Measure-Glass $style 'on'
            Toggle-Glass
            Measure-Glass $style 'off'
            Toggle-Glass
            $on = [Drawing.Bitmap]::new((Join-Path $out "glass-$style-on.png"))
            $off = [Drawing.Bitmap]::new((Join-Path $out "glass-$style-off.png"))
            try {
                $a = $on.GetPixel(265,15)
                $b = $on.GetPixel(745,15)
                $span = [Math]::Abs([int]$a.R - $b.R) + [Math]::Abs([int]$a.B - $b.B)
                Write-Host "Glass $style title gradient=$span"
                if ($span -lt 12 -or $off.GetPixel(265,15).ToArgb() -ne $off.GetPixel(745,15).ToArgb()) {
                    Record-CheckFailure "Unexpected glass gradient in $style"
                }
                foreach ($x in 400,600,800) {
                    if ($on.GetPixel($x,480).ToArgb() -ne $off.GetPixel($x,480).ToArgb()) {
                        Record-CheckFailure "Glass changed the file surface in $style at $x"
                    }
                }
            } finally { $on.Dispose(); $off.Dispose() }
            if ($style -eq 'dark') {
                Send-Key '^,'
                Send-Key ' '
                Send-Key '{ENTER}'
                Start-Sleep -Seconds 1
            }
        }
        for ($i = 0; $i -le 20; $i++) {
            if ($i -gt 0) { Toggle-Glass }
            if ($i % 4 -eq 0) {
                $app.Refresh()
                Write-Host "Glass cycles=$i private=$($app.PrivateMemorySize64) handles=$($app.HandleCount)"
            }
        }
        Start-Sleep -Seconds 2
        Save-Window 'glass-light-restored'
        $app.Kill()
        $app.WaitForExit()
        [void]$start.Environment.Remove('PAPKA_TEST_WALLPAPER')
        $start.Environment['LOCALAPPDATA'] = $sample
        $app = [Diagnostics.Process]::Start($start)
        Wait-ForPapkaWindow
    }
    Start-Sleep -Seconds 2
    Send-Key '{ESC}'
    Send-Key '^1'
    Send-Key '{DOWN}'
    Save-Frame '01-single' 1
    function Assert-Folder([string]$expected, [int]$slot = 0) {
        $db = Join-Path $sample "$ProfileDirectory/workspaces.sqlite3"
        $check = @'
import os, pathlib, sqlite3, sys, time
uri = pathlib.Path(sys.argv[1]).resolve().as_uri() + "?mode=ro"
deadline = time.monotonic() + 15
while True:
    with sqlite3.connect(uri, uri=True) as db:
        row = db.execute("SELECT left_path FROM workspace_tabs WHERE workspace_name='Default' AND position=?", (int(sys.argv[3]),)).fetchone()
    if row and os.path.samefile(row[0], sys.argv[2]):
        break
    if time.monotonic() >= deadline:
        sys.exit(f"Expected {sys.argv[2]}, received {row}")
    time.sleep(0.4)
'@
        python -c $check $db $expected $slot
        if ($LASTEXITCODE -ne 0) { throw "Wrong folder in tab $slot" }
    }
    if ($ProfileDirectory -eq 'Papka' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        # Pin the fixture root, visit a child and return twice. Back must
        # still reach the child, and the pin must never follow navigation.
        function Switch-TestPin {
            Send-Key '^k'
            [Windows.Forms.Clipboard]::SetText('Закрепить')
            Send-Key '^v'
            Send-Key '{ENTER}'
        }
        Switch-TestPin
        Send-Key '^l'
        Send-Key '^a'
        [Windows.Forms.Clipboard]::SetText((Join-Path $folder 'focus-a'))
        Send-Key '^v'
        Send-Key '{ENTER}'
        Assert-Folder (Join-Path $folder 'focus-a')
        Send-Key '%{HOME}'
        Assert-Folder $folder
        Send-Key '%{LEFT}'
        Assert-Folder (Join-Path $folder 'focus-a')
        Send-Key '%{HOME}'
        Assert-Folder $folder
        Switch-TestPin
    }
    # Backspace edits before the first arrow. The arrow keeps the two
    # matching folders visible and Enter opens the second one.
    Send-Key 'f'
    Send-Key 'ocusx'
    Send-Key '{BACKSPACE}'
    Send-Key '{DOWN}'
    Send-Key '{ENTER}'
    Assert-Folder (Join-Path $folder 'focus-b')
    Send-Key '{BACKSPACE}'
    Assert-Folder $folder
    Send-Key 'f'
    Send-Key 'ocus'
    Send-Key '{DOWN}'
    Send-Key '{BACKSPACE}'
    Assert-Folder (Split-Path $folder)
    Send-Key '{ENTER}'
    Assert-Folder $folder
    # Read the file drop list just written by Papka, never an earlier copy.
    function Copy-Selection {
        [Windows.Forms.Clipboard]::Clear()
        Send-Key '^c'
        @([Windows.Forms.Clipboard]::GetFileDropList() | Sort-Object)
    }
    function Open-TestFolder([string]$destination, [int]$slot = 0) {
        Send-Key '^l'
        Send-Key '^a'
        [Windows.Forms.Clipboard]::SetText($destination)
        Send-Key '^v'
        Send-Key '{ENTER}'
        Assert-Folder $destination $slot
    }
    function Assert-Names([string[]]$wanted) {
        $got = @(Copy-Selection | ForEach-Object { [IO.Path]::GetFileName($_) })
        if ($got.Count -ne $wanted.Count -or (Compare-Object $got $wanted)) {
            throw "Expected $wanted, got $got"
        }
    }
    # UI review on disposable Windows fixtures only. Restore the manual
    # dark theme before the existing inspector and drag scenarios.
    if ($ProfileDirectory -eq 'Papka-Test' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        $sourceDir = [IO.Directory]::CreateDirectory((Join-Path $sample 'Расчёты')).FullName
        [IO.File]::WriteAllText((Join-Path $sourceDir 'report.py'), @'
from pathlib import Path

# Отметки скважин в метрах
PROJECT = "Ограждение котлована"
LEVELS = [143.25, 143.10, 142.85, 143.40]

def проверка(fn):
    return fn

@проверка
def depths(levels, base=140.0):
    """Глубина до проектной отметки."""
    return [round(level - base, 2) for level in levels]

if __name__ == "__main__":
    output = Path("отметки.txt")
    rows = [PROJECT, *map(str, depths(LEVELS))]
    output.write_text("\n".join(rows), encoding="utf-8")
'@)
        Open-TestFolder $sourceDir
        Send-Key '{HOME}'
        Assert-Names @('report.py')
        foreach ($style in @('dark','light')) {
            Send-Key '^,'
            Save-Window "review-settings-$style"
            Send-Key '{ESC}'
            Send-Key '^k'
            Save-Window "review-commands-$style"
            Send-Key '{ESC}'
            Send-Key ' '
            Start-Sleep -Milliseconds 700
            Save-Window "review-code-$style"
            Send-Key '{ESC}'
            Assert-Focus
            [Windows.Forms.Cursor]::Position = [Drawing.Point]::new(320,143)
            Start-Sleep -Milliseconds 120
            [PapkaWindow]::mouse_event(8,0,0,0,[UIntPtr]::Zero)
            [PapkaWindow]::mouse_event(16,0,0,0,[UIntPtr]::Zero)
            Start-Sleep -Milliseconds 650
            Save-Window "review-menu-$style"
            Send-Key 'rjg'
            Save-Window "review-search-$style"
            Send-Key '{ESC}'
            Save-Window "review-reset-$style"
            # "путь" on a US keyboard. One key burst must copy the path,
            # never run the previously focused action.
            [Windows.Forms.Clipboard]::Clear()
            Send-Key 'genm{ENTER}'
            if (![Windows.Forms.Clipboard]::GetText().EndsWith('\report.py')) {
                throw 'Menu Enter did not follow the latest query'
            }
            Send-Key '^,'
            Send-Key ' '
            if ($style -eq 'light') { Send-Key ' ' }
            Send-Key '{ENTER}'
            Start-Sleep -Seconds 2
        }
    }
    # Isolated inspector states. Confirm that toggling the panel does
    # not change the active selection before capturing each layout.
    $propertiesRoot = Join-Path $sample 'Inspector'
    $plans = [IO.Directory]::CreateDirectory((Join-Path $propertiesRoot 'Планы')).FullName
    foreach ($file in 'Схема.dwg','Разрез.dwg','Пояснения.pdf','Ведомость.xlsx') {
        [IO.File]::WriteAllText((Join-Path $plans $file), 'fixture')
    }
    [IO.File]::WriteAllText((Join-Path $propertiesRoot 'notes.txt'), "Планы ограждения`nПроверить отметки`nВыпустить лист 2")
    Open-TestFolder $propertiesRoot
    Send-Key '{HOME}'
    Send-Key '^i'
    Assert-Names @('Планы')
    Save-Frame '63-inspector-folder' 1
    Send-Key '{END}'
    Assert-Names @('notes.txt')
    Save-Frame '64-inspector-file' 1
    Send-Key '^a'
    Assert-Names @('Планы','notes.txt')
    Save-Frame '65-inspector-group' 1
    Send-Key '^i'
    Assert-Names @('Планы','notes.txt')
    Open-TestFolder $folder
    if ($ProfileDirectory -eq 'Papka-Test') {
        # Exercise the actual Windows file-drop clipboard, conflict overlay
        # and keyboard cancellation. Use only this job's temporary fixtures.
        $incoming = Join-Path $sample 'Incoming'
        New-Item -ItemType Directory -Path $incoming | Out-Null
        $leaf = 'План ограждения.dwg'
        $newFile = Join-Path $incoming $leaf
        $existingFile = Join-Path $folder $leaf
        [IO.File]::WriteAllText($newFile, 'incoming')
        [IO.File]::SetLastWriteTimeUtc($newFile, [DateTime]::UtcNow.AddDays(-2))
        $drop = [Collections.Specialized.StringCollection]::new()
        [void]$drop.Add($newFile)
        [Windows.Forms.Clipboard]::SetFileDropList($drop)
        Save-Window '47-before-review'
        Send-Key '^v'
        Send-Key '{END}'
        Save-Frame '48-review-newer' 1
        Send-Key '{ESC}'
        Save-Window '49-after-review'
        $before = [Drawing.Bitmap]::new((Join-Path $out '47-before-review.png'))
        $during = [Drawing.Bitmap]::new((Join-Path $out '48-review-newer.png'))
        $after = [Drawing.Bitmap]::new((Join-Path $out '49-after-review.png'))
        try {
            $overlayPixels = 0
            $cx = [int]($before.Width / 2)
            $cy = [int]($before.Height / 2)
            for ($x = $cx - 200; $x -lt $cx + 200; $x += 5) {
                for ($y = $cy - 90; $y -lt $cy + 90; $y += 5) {
                    $a = $before.GetPixel($x,$y).ToArgb()
                    if ($a -eq $after.GetPixel($x,$y).ToArgb() -and $a -ne $during.GetPixel($x,$y).ToArgb()) {
                        $overlayPixels++
                    }
                }
            }
            if ($overlayPixels -lt 100) { throw 'Conflict dialog did not open and close on Escape' }
        } finally { $before.Dispose(); $during.Dispose(); $after.Dispose() }
        if ((Get-Item $existingFile).Length -ne 0 -or [IO.File]::ReadAllText($newFile) -ne 'incoming') {
            throw 'Conflict review changed an unconfirmed file'
        }
        [Windows.Forms.Clipboard]::Clear()
        # Only touch the disposable profile. Verify the actual clipboard paths
        # after virtual scrolling, refresh and reversing the selection direction.
        $large = Join-Path $folder 'focus-b'
        for ($i = 1; $i -le 10000; $i++) {
            [IO.File]::WriteAllText((Join-Path $large ('row-{0:D5}.txt' -f $i)), '')
        }
        Open-TestFolder $large
        Start-Sleep -Seconds 2
        Send-Key '{END}'
        Send-Key '+{UP}'
        Assert-Names @('row-09999.txt','row-10000.txt')
        Save-Frame '15-large-end' 1
        # Same two rows, with the selection kept, so the cut treatment can be compared.
        Send-Key '^x'
        $cutFiles = @([Windows.Forms.Clipboard]::GetFileDropList() | Sort-Object)
        if ($cutFiles.Count -ne 2 -or $cutFiles[0] -ne (Join-Path $large 'row-09999.txt') -or
            $cutFiles[1] -ne (Join-Path $large 'row-10000.txt')) { throw 'Cut lost the selected files' }
        Save-Window '15a-cut-selection'
        foreach ($mode in @('3','2','1')) {
            if ($mode -eq '2') {
                Assert-Focus
                [Windows.Forms.SendKeys]::SendWait('^2')
                Start-Sleep -Milliseconds 45
                Save-Window '15a-columns-enter'
                Start-Sleep -Milliseconds 450
            } else { Send-Key ('^' + $mode) }
            $currentCut = @([Windows.Forms.Clipboard]::GetFileDropList() | Sort-Object)
            if ($currentCut.Count -ne 2 -or (Compare-Object $cutFiles $currentCut)) {
                throw "Switching to view $mode changed the cut clipboard"
            }
            # Include the horizontal track while checking the last column row.
            Save-Window "15a-cut-view-$mode"
            if ($mode -eq '2') { Save-Frame '15a-columns-track-clearance' 1 }
        }
        Send-Key '{ESC}'
        if ([Windows.Forms.Clipboard]::ContainsFileDropList()) { throw 'Escape left a cut operation pending' }
        Save-Window '15b-cut-cancelled'
        Send-Key '^+c'
        $copiedPaths = @([Windows.Forms.Clipboard]::GetText().Trim() -split '\r?\n' | Sort-Object)
        if ($copiedPaths.Count -ne 2 -or (Compare-Object $cutFiles $copiedPaths)) {
            throw 'Copy Path did not preserve the two selected paths'
        }
        if (@($cutFiles | Where-Object { -not (Test-Path -LiteralPath $_) }).Count) {
            throw 'Cancelling cut changed files on disk'
        }
        Send-Key '{F5}'
        Start-Sleep -Seconds 2
        Assert-Names @('row-09999.txt','row-10000.txt')
        Send-Key '+{DOWN}'
        Assert-Names @('row-10000.txt')
        Send-Key '{HOME}'
        Send-Key '+{DOWN}'
        Assert-Names @('row-00001.txt','row-00002.txt')
        Send-Key '{HOME}'
        Send-Key '{PGDN}'
        $page = @(Copy-Selection)
        if ($page.Count -ne 1 -or [IO.Path]::GetFileName($page[0]) -notmatch '^row-(\d+)\.txt$' -or [int]$Matches[1] -lt 3) {
            throw "PageDown did not advance by a page: $page"
        }
        Send-Key '{PGUP}'
        Assert-Names @('row-00001.txt')
        Send-Key '0'
        Send-Key '9999'
        Send-Key '{DOWN}'
        Assert-Names @('row-09999.txt')
        Save-Frame '16-large-filter' 1
        Send-Key '{ESC}'
        $deep = Join-Path $folder 'focus-a/2/3/4/5/6/7'
        [IO.Directory]::CreateDirectory($deep) | Out-Null
        Open-TestFolder $deep
        Save-Frame '17-deep-empty' 1
        Send-Key '{BACKSPACE 7}'
        Assert-Folder $folder
        Assert-Names @('focus-a')
        Save-Frame '18-rapid-up' 1
        # Coordinates below refer to the hosted Windows desktop at 96 DPI.
        # Never inject pointer input on a local developer's desktop.
        if ($env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
            function Point-At([int]$x, [int]$y) {
                Assert-Focus
                [Windows.Forms.Cursor]::Position = [Drawing.Point]::new($x,$y)
                Start-Sleep -Milliseconds 80
            }
            function Mouse-Event([int]$flags) {
                [PapkaWindow]::mouse_event($flags,0,0,0,[UIntPtr]::Zero)
            }
            function Drag-Row([int]$y,[int]$modifier,[bool]$cancel) {
                Point-At 310 $y
                $down = if ($cancel) { 8 } else { 2 }
                try {
                    Mouse-Event $down
                    Start-Sleep -Milliseconds 90
                    Point-At 333 $y
                    if ($modifier) { [PapkaWindow]::keybd_event($modifier,0,0,[UIntPtr]::Zero) }
                    Point-At 340 216
                    Point-At 350 216
                    if ($cancel) { [Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep -Milliseconds 100 }
                    Assert-Focus
                } finally {
                    Mouse-Event ($down * 2)
                    Start-Sleep -Milliseconds 100
                    if ($modifier) { [PapkaWindow]::keybd_event($modifier,0,2,[UIntPtr]::Zero) }
                }
                Start-Sleep -Seconds 2
            }
            function Assert-Tabs([int]$count) {
                $db = Join-Path $sample "$ProfileDirectory/workspaces.sqlite3"
                $query = @'
import pathlib,sqlite3,sys,time
uri = pathlib.Path(sys.argv[1]).resolve().as_uri() + "?mode=ro"
for _ in range(30):
    with sqlite3.connect(uri, uri=True) as db:
        n = db.execute("SELECT COUNT(*) FROM workspace_tabs WHERE workspace_name='Default'").fetchone()[0]
    if n == int(sys.argv[2]):
        break
    time.sleep(.4)
else:
    sys.exit(f"Expected {sys.argv[2]} tabs, got {n}")
'@
                python -c $query $db $count
                if ($LASTEXITCODE -ne 0) { throw 'Tab count mismatch' }
            }
            $dwg = 'План ограждения.dwg'
            $xls = 'Расчёт распорки.xlsx'
            $target = Join-Path $folder 'Архив'
            function Click-At([int]$x, [int]$y, [int]$button = 2) {
                Point-At $x $y
                Mouse-Event $button
                Mouse-Event ($button * 2)
                Start-Sleep -Milliseconds 500
            }
            function Switch-Window {
                Assert-Focus
                $other = [Windows.Forms.Form]::new()
                try {
                    $other.Text = 'Papka focus test'
                    $other.StartPosition = 'CenterScreen'
                    $other.Show()
                    $other.Activate()
                    [void][PapkaWindow]::SetForegroundWindow($other.Handle)
                    [Windows.Forms.Application]::DoEvents()
                    Start-Sleep -Milliseconds 500
                    if ([PapkaWindow]::GetForegroundWindow() -ne $other.Handle) {
                        throw 'Test window could not take foreground focus'
                    }
                    [void][PapkaWindow]::SetForegroundWindow($window)
                } finally {
                    $other.Close()
                    $other.Dispose()
                }
                Start-Sleep -Milliseconds 600
                Assert-Focus
            }
            # Read only complete numeric records from the isolated GUI process.
            # Event 0 samples status prepaint, 1 precedes key dispatch.
            $trace = Join-Path $sample 'Papka-Test/ui-frames.csv'
            function Read-Trace {
                # The process keeps its writer open throughout the run.
                $stream = [IO.File]::Open($trace, 'Open', 'Read', 'ReadWrite')
                $reader = [IO.StreamReader]::new($stream)
                try { $reader.ReadToEnd().Split("`n", [StringSplitOptions]::RemoveEmptyEntries) }
                finally { $reader.Dispose() }
            }
            function Trace-Count { @(Read-Trace).Count }
            function Trace-Since([int]$first) {
                $lines = @(Read-Trace)
                if ($lines.Length -gt $first) {
                    $lines[$first..($lines.Length - 1)] | Where-Object { $_ -match '^\d+(,-?\d+){13}$' } |
                        ConvertFrom-Csv -Header ms,key,view,morph,glide,y,edge,effects,icons,reflow,menu,drag,preview,status_width
                }
            }
            function Assert-Idle([string]$label) {
                Assert-Focus
                Start-Sleep -Milliseconds 3000
                $first = Trace-Count
                Start-Sleep -Milliseconds 1600
                $idle = @(Trace-Since $first | Where-Object key -eq '0')
                Write-Host "$label idle prepaints in 1600 ms: $($idle.Count)"
                if ($idle.Count -gt 4) { throw "$label kept repainting while idle" }
                # Prove both process and probe are still live.
                $first = Trace-Count
                Send-Key '{HOME}'
                if (!(Trace-Since $first | Where-Object key -eq '0')) { throw 'No fresh render after Home' }
            }
            function Assert-MenuDepth([int]$expected) {
                $last = Trace-Since ([Math]::Max(0,(Trace-Count) - 10)) | Where-Object key -eq '0' | Select-Object -Last 1
                if (!$last -or [int]$last.menu -ne $expected) { throw "Expected menu depth $expected, got $($last.menu)" }
            }
            function Test-Modes([bool]$animated) {
                Send-Key '^1'
                Send-Key '{HOME}'
                Assert-Names @('row-00001.txt')
                $first = Trace-Count
                Assert-Focus
                [Windows.Forms.SendKeys]::SendWait('^3')
                # Deliver Right on the first observed thumbnail frame. A
                # fixed delay can miss the 180 ms morph on slower runners.
                $deadline = [Diagnostics.Stopwatch]::StartNew()
                do {
                    $shown = Trace-Since $first | Where-Object { $_.view -eq '2' -and $_.key -eq '0' } | Select-Object -First 1
                    if (!$shown) { Start-Sleep -Milliseconds 5 }
                } until ($shown -or $deadline.ElapsedMilliseconds -gt 2000)
                if (!$shown) { throw 'Thumbnail mode did not paint before the next input' }
                Send-Key '{RIGHT}'
                Assert-Names @('row-00002.txt')
                $rows = @(Trace-Since $first)
                $tile = @($rows | Where-Object { $_.view -eq '2' -and $_.key -eq '0' })
                if (!$tile.Count -or [int]$tile[0].effects -ne [int]$animated) { throw 'No thumbnail render in requested configuration' }
                if ($animated -and !($rows | Where-Object { $_.key -eq '1' -and $_.morph -eq '1' })) {
                    throw 'Right was not delivered during the morph'
                }
                if ($tile[-1].morph -ne '0') { throw 'Morph survived selection input' }
                $command = $rows | Where-Object key -eq '1' | Select-Object -First 1
                $arrow = $rows | Where-Object { $_.key -eq '1' -and $_.view -eq '2' } | Select-Object -First 1
                Write-Host "Tiles effects=$animated, first prepaint +$([int]$tile[0].ms - [int]$command.ms) ms, next input +$([int]$arrow.ms - [int]$command.ms) ms"
                Send-Key '^2'
                Assert-Names @('row-00002.txt')
                Send-Key '^1'
                Send-Key '+{DOWN}'
                Assert-Names @('row-00002.txt','row-00003.txt')
                Send-Key '{F5}'
                Start-Sleep -Seconds 1
                Assert-Names @('row-00002.txt','row-00003.txt')
                $frames = @(Trace-Since $first | Where-Object key -eq '0')
                foreach ($mode in '0','1','2') {
                    if (!($frames | Where-Object view -eq $mode)) { throw "Mode $mode never rendered" }
                }
                if (!$animated -and ($frames | Where-Object { $_.morph -eq '1' -or $_.glide -eq '1' -or $_.reflow -eq '1' })) {
                    throw 'Animations were not disabled'
                }
                # SendKeys cannot parse consecutive Ctrl prefixes in one
                # string. Send each complete chord with no settling delay;
                # End must go to the final list, not the previous mode.
                $rapid = Trace-Count
                foreach ($chord in '^3','^2','^1','{END}') {
                    Assert-Focus
                    [Windows.Forms.SendKeys]::SendWait($chord)
                }
                Start-Sleep -Milliseconds 600
                $last = Trace-Since $rapid | Where-Object key -eq '0' | Select-Object -Last 1
                if (!$last -or $last.view -ne '0' -or $last.morph -ne '0') {
                    throw 'Rapid view changes did not settle in list mode'
                }
                Assert-Names @('row-10000.txt')
                Send-Key '{HOME}'
            }
            function Test-Edge([bool]$tiles) {
                if ($tiles) { Send-Key '^3' } else { Send-Key '^1' }
                Send-Key '{HOME}'
                $top = if ($tiles) { 110 } else { 135 }
                $first = Trace-Count
                Point-At 293 165
                try {
                    Mouse-Event 2
                    Start-Sleep -Milliseconds 100
                    Point-At 320 165
                    # Start at the blocked top and leave it without releasing.
                    Point-At 325 $top
                    Start-Sleep -Milliseconds 250
                    Point-At 330 679
                    Point-At 336 679
                    Start-Sleep -Milliseconds 850
                    Point-At 330 350
                    $down = Trace-Count
                    Point-At 330 $top
                    Point-At 335 $top
                    Start-Sleep -Milliseconds 1400
                    Point-At 330 350
                    $up = Trace-Count
                    Point-At 330 679
                    Point-At 340 679
                    Start-Sleep -Milliseconds 850
                    Assert-Focus
                    [Windows.Forms.SendKeys]::SendWait('{ESC}')
                    Start-Sleep -Milliseconds 140
                } finally { Mouse-Event 4 }
                Start-Sleep -Milliseconds 500
                $descend = @(Trace-Since $first | Select-Object -First ($down - $first) | Where-Object edge -eq '1')
                $ascend = @(Trace-Since $down | Select-Object -First ($up - $down) | Where-Object edge -eq '1')
                $restart = @(Trace-Since $up | Where-Object edge -eq '1')
                if (!$descend.Count -or !$ascend.Count -or !$restart.Count) { throw "Missing drag direction in tiles=$tiles" }
                $low = [int]$descend[-1].y
                $high = [int]$ascend[-1].y
                $again = [int]$restart[-1].y
                Write-Host "Drag tiles=$tiles, y: $low -> $high -> $again"
                if ($low -lt 80 -or $high -ge $low -or $again -le $high) { throw "Drag failed to reverse or restart in tiles=$tiles" }
                $stop = Trace-Count
                Start-Sleep -Milliseconds 450
                if (Trace-Since $stop | Where-Object edge -eq '1') { throw 'Esc did not stop drag scrolling' }
                if ($tiles) { Save-Frame '38-tile-drag' 1 } else { Save-Frame '37-list-drag' 1 }
                # Stay clear of the six-pixel inter-row gap at an arbitrary offset.
                $clickY = if ($tiles -and (($again + 59) % 154) -gt 135) { 211 } else { 169 }
                Click-At 294 $clickY
                $pointed = @(Copy-Selection)
                if ($pointed.Count -ne 1 -or [IO.Path]::GetFileName($pointed[0]) -notmatch '^row-(\d+)\.txt$' -or [int]$Matches[1] -le 2) {
                    throw "Unexpected row at final offset: $pointed"
                }
                Write-Host "After reversed drag: $([IO.Path]::GetFileName($pointed[0]))"
                Send-Key '{HOME}'
            }
            # "текст" matches the second child of Create, not New Folder.
            Click-At 330 370 8
            Send-Key 'ntrcn{ENTER}'
            Assert-MenuDepth 2
            Save-Window 'review-create-match'
            Send-Key '{ESC}'
            Send-Key '{ESC}'
            Assert-MenuDepth 1
            Send-Key '{ESC}'
            Assert-MenuDepth 0
            # With a fresh profile the second enabled folder action is Create.
            Click-At 330 370 8
            Save-Frame '25a-before-keys' 1
            Send-Key '{HOME}'
            Send-Key '{DOWN}'
            Send-Key '{RIGHT}'
            Assert-MenuDepth 2
            Switch-Window
            Assert-MenuDepth 2
            Send-Key '{END}'
            Send-Key '{HOME}'
            Save-Frame '25-create-submenu' 1
            Send-Key '{ESC}'
            Assert-MenuDepth 1
            Save-Frame '26-parent-menu' 1
            Send-Key '{ESC}'
            Assert-MenuDepth 0
            Save-Frame '26a-menu-closed' 1
            # Check substantial changes in the empty list area. A leaked
            # keystroke could move the row selection and leave no menu at all.
            function Assert-MenuChange([string]$before, [string]$after) {
                $a = [Drawing.Bitmap]::new((Join-Path $out "$before.png"))
                $b = [Drawing.Bitmap]::new((Join-Path $out "$after.png"))
                try {
                    $changed = 0
                    for ($y = 320; $y -lt 670; $y += 5) {
                        for ($x = 230; $x -lt 1000; $x += 5) {
                            if ($a.GetPixel($x,$y).ToArgb() -ne $b.GetPixel($x,$y).ToArgb()) { $changed++ }
                        }
                    }
                    if ($changed -lt 150) { Record-CheckFailure "No visible transition from $before to $after ($changed samples)" }
                } finally { $a.Dispose(); $b.Dispose() }
            }
            Assert-MenuChange '25a-before-keys' '26a-menu-closed'
            Assert-MenuChange '25-create-submenu' '26-parent-menu'
            Assert-MenuChange '26-parent-menu' '26a-menu-closed'
            Assert-Names @('focus-a')
            Send-Key '{END}'
            Assert-Names @('Узел крепления.pdf')

            # Observe a drag with a stationary pointer, then cancel. Identify
            # the new top row from the actual selection, not the scrollbar.
            Open-TestFolder $large
            Send-Key '{HOME}'
            Assert-Names @('row-00001.txt')
            Point-At 310 143
            try {
                Mouse-Event 2
                Start-Sleep -Milliseconds 100
                Point-At 334 143
                Point-At 345 675
                Point-At 355 679
                Start-Sleep -Milliseconds 1300
                Assert-Focus
                [Windows.Forms.SendKeys]::SendWait('{ESC}')
                Start-Sleep -Milliseconds 120
            } finally { Mouse-Event 4 }
            Save-Frame '27-edge-stopped' 1
            Click-At 320 143
            $atEdge = @(Copy-Selection)
            if ($atEdge.Count -ne 1 -or [IO.Path]::GetFileName($atEdge[0]) -notmatch '^row-(\d+)\.txt$' -or [int]$Matches[1] -le 2) {
                throw "Stationary drag did not scroll: $atEdge"
            }
            Write-Host "Top row after drag: $([IO.Path]::GetFileName($atEdge[0]))"
            Point-At 455 355
            Test-Modes $true
            $wheel = Trace-Count
            [PapkaWindow]::mouse_event(2048,0,0,-720,[UIntPtr]::Zero)
            Start-Sleep -Milliseconds 65
            Send-Key '{END}'
            Assert-Names @('row-10000.txt')
            $wheelRows = @(Trace-Since $wheel)
            if (!($wheelRows | Where-Object { $_.key -eq '1' -and $_.glide -eq '1' })) { throw 'End missed the wheel glide' }
            if ($wheelRows[-1].glide -ne '0' -or [int]$wheelRows[-1].y -lt 200000) { throw 'End did not override the glide' }
            Save-Frame '39-wheel-end' 1
            Test-Edge $false
            Test-Edge $true
            Point-At 460 389
            Assert-Idle 'Tiles 10000'
            Send-Key '^1'
            Assert-Idle 'List 10000'
            Open-TestFolder $folder
            # Pin via the command palette, check the tab count and
            # ensure Ctrl+W cannot remove a pinned tab when another exists.
            function Toggle-Pin {
                Send-Key '^k'
                [Windows.Forms.Clipboard]::SetText('Закрепить')
                Send-Key '^v'
                Send-Key '{ENTER}'
            }
            Send-Key '^t'
            Open-TestFolder $large 1
            Send-Key '{END}'
            Send-Key '+{UP}'
            Assert-Names @('row-09999.txt','row-10000.txt')
            foreach ($key in @('PGUP','PGDN')) {
                Assert-Focus
                [Windows.Forms.SendKeys]::SendWait(('^{' + $key + '}'))
                Start-Sleep -Milliseconds 45
                Save-Window "27-tab-$key-enter"
                Start-Sleep -Milliseconds 650
                Save-Window "27-tab-$key-ready"
            }
            Assert-Names @('row-09999.txt','row-10000.txt')
            Open-TestFolder $folder 1
            Toggle-Pin
            Send-Key '^w'
            Save-Frame '28-pin-close' 1
            Assert-Tabs 2
            Toggle-Pin
            Send-Key '^w'
            Assert-Tabs 1
            Assert-Folder $folder
            # Move the drawing past the last row, then refresh and switch
            # manual mode off. No file should be copied or renamed.
            Click-At 1008 704
            Point-At 310 239
            try {
                Mouse-Event 2
                Start-Sleep -Milliseconds 100
                Point-At 335 239
                Point-At 347 320
                Point-At 350 330
                Start-Sleep -Milliseconds 400
            } finally { Mouse-Event 4 }
            Start-Sleep -Seconds 1
            Send-Key '{F5}'
            Start-Sleep -Seconds 2
            Send-Key '{END}'
            Save-Frame '29-manual-after-refresh' 1
            Assert-Names @($dwg)
            Click-At 1008 704
            Send-Key '{END}'
            Assert-Names @('Узел крепления.pdf')
            Send-Key '{END}'
            Send-Key '{UP}'
            Send-Key '{UP}'
            Assert-Names @($dwg)
            Point-At 490 380
            Send-Key '{F2}'
            Send-Key '^a'
            Send-Key 'draft.dwg'
            Switch-Window
            Save-Frame '30-rename-focus' 1
            [Windows.Forms.Clipboard]::Clear()
            Send-Key '^a'
            Send-Key '^c'
            if ([Windows.Forms.Clipboard]::GetText() -ne 'draft.dwg') { throw 'Rename draft lost after window switch' }
            Send-Key '{ESC}'
            Assert-Names @($dwg)
            if (!(Test-Path (Join-Path $folder $dwg)) -or (Test-Path (Join-Path $folder 'draft.dwg'))) {
                throw 'Cancel unexpectedly renamed the fixture'
            }
            Send-Key ' '
            Switch-Window
            Save-Frame '31-preview-focus' 1
            Send-Key '{ESC}'
            Assert-Names @($dwg)

            # Drag onto the parent segment in the hosted 1024x728 layout.
            # Confirm both virtual-menu and direct Ctrl drops on disk.
            $parent = Split-Path $folder
            # Measure the actual folder chain in this run, not a fixed
            # x coordinate dependent on the runner path and text metrics.
            $strip = [Drawing.Bitmap]::new((Join-Path $out '01-single.png'))
            try {
                $bg = [int]$strip.GetPixel(340,85).G
                $columns = foreach ($x in 340..966) {
                    foreach ($y in 78..91) {
                        if ([Math]::Abs([int]$strip.GetPixel($x,$y).G - $bg) -gt 55) { $x; break }
                    }
                }
                $parentX = Find-ParentCrumbX $columns
            } finally { $strip.Dispose() }
            function Drop-OnParent([int]$button, [int]$rowY) {
                Point-At 310 $rowY
                try {
                    Mouse-Event $button
                    Start-Sleep -Milliseconds 100
                    Point-At 345 $rowY
                    if ($button -eq 2) { [PapkaWindow]::keybd_event(17,0,0,[UIntPtr]::Zero) }
                    Point-At ($parentX - 4) 85
                    Point-At ($parentX + 2) 85
                    Assert-Focus
                } finally {
                    Mouse-Event ($button * 2)
                    Start-Sleep -Milliseconds 150
                    if ($button -eq 2) { [PapkaWindow]::keybd_event(17,0,2,[UIntPtr]::Zero) }
                }
            }
            Drop-OnParent 8 239
            Save-Frame '32-parent-drop-menu' 1
            Send-Key '{HOME}'
            Send-Key '{ENTER}'
            Start-Sleep -Seconds 2
            if (!(Test-Path (Join-Path $folder $dwg)) -or !(Test-Path (Join-Path $parent $dwg))) {
                throw 'Right drag did not copy into the parent'
            }
            Drop-OnParent 2 263
            Start-Sleep -Seconds 2
            if (!(Test-Path (Join-Path $folder $xls)) -or !(Test-Path (Join-Path $parent $xls))) {
                throw 'Ctrl drag did not copy into the parent'
            }
            try {
                [PapkaWindow]::keybd_event(17,0,0,[UIntPtr]::Zero)
                Click-At $parentX 85
            } finally { [PapkaWindow]::keybd_event(17,0,2,[UIntPtr]::Zero) }
            Assert-Tabs 2
            Assert-Folder $parent 1
            Save-Frame '33-parent-tab' 1
            Send-Key '^w'
            Assert-Tabs 1
            Assert-Folder $folder
            Send-Key '{END}'
            Send-Key '{UP}'
            Send-Key '{UP}'
            Assert-Names @($dwg)
            Drag-Row 239 0 $true
            Assert-Names @($dwg)
            Save-Frame '19-cancel-right' 1
            if (Test-Path (Join-Path $target $dwg)) { throw 'Escape committed a transfer' }
            Drag-Row 239 17 $false
            Save-Frame '20-copy' 1
            if (!(Test-Path (Join-Path $folder $dwg)) -or !(Test-Path (Join-Path $target $dwg))) {
                throw 'Ctrl drag did not copy the drawing'
            }
            $moveStart = Trace-Count
            Drag-Row 263 16 $false
            Save-Frame '21-move' 1
            if ((Test-Path (Join-Path $folder $xls)) -or !(Test-Path (Join-Path $target $xls))) {
                throw 'Shift drag did not move the spreadsheet'
            }
            $released = Trace-Since $moveStart | Where-Object key -eq '0' | Select-Object -Last 1
            if (!$released -or $released.drag -ne '0') { throw 'GPUI drop left file drag active' }
            [IO.File]::Move((Join-Path $target $xls), (Join-Path $folder $xls))
            1..11 | ForEach-Object { Send-Key '^t' }
            Assert-Tabs 12
            Save-Frame '22-tabs' 1
            # The active indicator is inset 10 px on each side of a tab
            # at least 96 px wide. A clipped final tab used to show only 31 px.
            $tabsImage = [Drawing.Bitmap]::new((Join-Path $out '22-tabs.png'))
            try {
                $visible = 0
                foreach ($y in 32..36) {
                    $accent = 0
                    for ($x = 225; $x -lt $tabsImage.Width - 55; $x++) {
                        $pixel = $tabsImage.GetPixel($x,$y)
                        if ($pixel.B -gt 200 -and $pixel.B -gt $pixel.R + 70) { $accent++ }
                    }
                    $visible = [Math]::Max($visible,$accent)
                }
                if ($visible -lt 72) { Record-CheckFailure "Active tab clipped, only $visible px visible" }
                # Locate a solid horizontal run inside a grey folder glyph.
                # After a reveal, the old fixed x may fall between two tabs.
                $tabX = 0
                $run = 0
                for ($x = 400; $x -lt 580; $x++) {
                    $pixel = $tabsImage.GetPixel($x,51)
                    if ($pixel.R -gt 100 -and [Math]::Abs([int]$pixel.R - $pixel.B) -lt 15 -and [Math]::Abs([int]$pixel.R - $pixel.G) -lt 15) {
                        $run++
                        if ($run -ge 7) { $tabX = $x + 30; break }
                    } else { $run = 0 }
                }
                if (!$tabX) { throw 'No inactive tab icon found' }
            } finally { $tabsImage.Dispose() }
            Point-At $tabX 49
            1..3 | ForEach-Object {
                Assert-Focus
                Mouse-Event 32
                Mouse-Event 64
                Start-Sleep -Milliseconds 350
            }
            Assert-Tabs 9
            Save-Frame '23-tabs-after' 1
            Point-At 690 400
            1..8 | ForEach-Object { Send-Key '^w' }
            Assert-Tabs 1
            Assert-Folder $folder
            # Differently sized tabs must keep the first close target fixed.
            $wide = Join-Path $sample 'Structural calculations and drawings'
            [IO.Directory]::CreateDirectory($wide) | Out-Null
            $position = 0
            foreach ($dest in @($wide,$deep,$parent)) {
                Send-Key '^t'
                $position++
                Open-TestFolder $dest $position
            }
            Send-Key '^{TAB}'
            Save-Frame '34-tab-widths' 1
            $strip = [Drawing.Bitmap]::new((Join-Path $out '34-tab-widths.png'))
            try {
                $indicator = Find-TabIndicator $strip 230 500
                if ($indicator.Start -gt 255) { throw 'Focus moved to a later tab' }
                $closeX = $indicator.End - 3
                if ($closeX -lt 300) { throw 'First tab did not regain focus' }
            } finally { $strip.Dispose() }
            Point-At $closeX 50
            1..3 | ForEach-Object {
                Assert-Focus
                Mouse-Event 2
                Mouse-Event 4
                Start-Sleep -Milliseconds 350
            }
            Save-Frame '35-tab-remaining' 1
            Assert-Tabs 1
            Assert-Folder $parent
            Point-At 500 400
            # The closed "7" used to leave a long tooltip over the surviving
            # RD breadcrumb. Compare that region after moving the pointer out.
            Start-Sleep -Milliseconds 650
            Save-Window '35b-pointer-away'
            $held = [Drawing.Bitmap]::new((Join-Path $out '35-tab-remaining.png'))
            $away = [Drawing.Bitmap]::new((Join-Path $out '35b-pointer-away.png'))
            try { Assert-TabCloseFrame $held $away $closeX }
            finally { $held.Dispose(); $away.Dispose() }
            # Synthetic AC1032 preview section, not an editable CAD model.
            # Solid teal background and white strokes let the check detect
            # an actual decoded picture instead of an error message.
            $drawing = Join-Path $wide 'Preview.dwg'
            $bmp = [Drawing.Bitmap]::new(640,360)
            $paint = [Drawing.Graphics]::FromImage($bmp)
            $imageBytes = [IO.MemoryStream]::new()
            try {
                $paint.Clear([Drawing.Color]::FromArgb(14,154,146))
                $paint.DrawRectangle([Drawing.Pens]::White,20,20,600,320)
                $paint.DrawLine([Drawing.Pens]::White,20,20,620,340)
                $paint.DrawLine([Drawing.Pens]::White,620,20,20,340)
                $bmp.Save($imageBytes,[Drawing.Imaging.ImageFormat]::Png)
                $payload = $imageBytes.ToArray()
            } finally { $paint.Dispose(); $bmp.Dispose(); $imageBytes.Dispose() }
            $header = [byte[]]::new(94)
            [Text.Encoding]::ASCII.GetBytes('AC1032').CopyTo($header,0)
            $header[13] = 64
            ([byte[]](31,37,109,7,212,54,40,40,157,87,202,63,157,68,16,43)).CopyTo($header,64)
            $header[84] = 1
            $header[85] = 6
            $header[86] = 94
            [BitConverter]::GetBytes([int]$payload.Length).CopyTo($header,90)
            [IO.File]::WriteAllBytes($drawing, [byte[]]($header + $payload))
            Open-TestFolder $wide
            Send-Key '{HOME}'
            Assert-Names @('Preview.dwg')
            Send-Key ' '
            Start-Sleep -Seconds 2
            Save-Frame '36-embedded-dwg' 1
            $shot = [Drawing.Bitmap]::new((Join-Path $out '36-embedded-dwg.png'))
            try {
                $hits = 0
                for ($x = 150; $x -lt 875; $x += 15) {
                    for ($y = 105; $y -lt 610; $y += 15) {
                        $color = $shot.GetPixel($x,$y)
                        if ($color.R -lt 40 -and $color.G -gt 125 -and $color.B -gt 120) { $hits++ }
                    }
                }
                if ($hits -lt 100) { Record-CheckFailure "Embedded DWG preview missing ($hits samples)" }
            } finally { $shot.Dispose() }
            Send-Key '{ESC}'
            # Actual operations in a disposable, sorted folder. The watcher
            # may supply another listing, but must not restart the same move.
            Send-Key '^n'
            Send-Key '^a'
            Send-Key 'zzz.txt'
            Send-Key '{ENTER}'
            Start-Sleep -Seconds 2
            Assert-Names @('zzz.txt')
            if (!(Test-Path (Join-Path $wide 'zzz.txt'))) { throw 'Create failed' }
            Send-Key '{F2}'
            Send-Key '^a'
            Send-Key 'aaa.txt'
            $beforeRename = Trace-Count
            Send-Key '{ENTER}'
            Start-Sleep -Seconds 2
            Assert-Names @('aaa.txt')
            if (!(Test-Path (Join-Path $wide 'aaa.txt')) -or (Test-Path (Join-Path $wide 'zzz.txt'))) { throw 'Rename failed' }
            $moved = $false
            $moves = 0
            foreach ($r in (Trace-Since $beforeRename | Where-Object key -eq '0')) {
                if (!$moved -and $r.reflow -eq '1') { $moves++ }
                $moved = $r.reflow -eq '1'
            }
            Write-Host "Rename reflows: $moves"
            if ($moves -ne 1 -or $moved) { throw 'Expected exactly one completed relocation' }
            Save-Frame '40-rename-sorted' 1
            Send-Key '+{DOWN}'
            Assert-Names @('aaa.txt','Preview.dwg')
            Send-Key '{HOME}'
            Assert-Names @('aaa.txt')
            Send-Key '{DELETE}'
            Send-Key '{ENTER}'
            Start-Sleep -Seconds 2
            if ((Test-Path (Join-Path $wide 'aaa.txt')) -or !(Test-Path $drawing)) { throw 'Unexpected delete target' }
            Assert-Names @('Preview.dwg')
            Save-Frame '41-delete-neighbour' 1
            Open-TestFolder $folder
        }
    }
    Send-Key '{HOME}'
    Send-Key '+{DOWN}'
    $left = @(Copy-Selection)
    if ($left.Count -ne 2) { throw 'Expected two marked paths in the source pane' }
    Send-Key '^+s'
    Send-Key '{END}'
    $right = @(Copy-Selection)
    if ($right.Count -ne 1 -or $left -contains $right[0]) { throw 'Independent pane selection was lost' }
    Save-Frame '02-split' 2
    Send-Key '{TAB}'
    $restored = @(Copy-Selection)
    if ($restored.Count -ne 2 -or (Compare-Object $left $restored)) { throw 'Returning to the source pane lost its marked paths' }
    Send-Key '{TAB}'
    Send-Key '^%s'
    Send-Key '^+{LEFT}'
    Send-Key '^%s'
    Save-Frame '03-four' 4
    # Explicit close is the only pane removal command. A plain split from
    # three panes must create a fourth and another split must preserve all four.
    Send-Key '^+w'
    Save-Frame '04-close' 3
    Send-Key '^\'
    Save-Frame '05-resplit' 4
    Send-Key '^\'
    Start-Sleep -Seconds 3
    Save-Frame '06-limit' 4
    Send-Key '^3'
    Send-Key '^2'
    Send-Key '^1'
    Send-Key '{HOME}'
    Send-Key '+{DOWN}'
    $afterModes = @(Copy-Selection)
    if ($afterModes.Count -ne 2) { throw 'File list did not regain keyboard focus after mode changes' }
    Save-Frame '07-marks' 4
    function Assert-Selection([string[]]$expected, [string]$scenario) {
        $actual = @(Copy-Selection)
        if ($actual.Count -ne $expected.Count -or (Compare-Object $actual $expected)) {
            throw "$scenario changed selection or file focus. Expected $expected, got $actual"
        }
    }
    # Expansion must not overwrite the actual split tree in the saved workspace.
    Send-Key '{F11}'
    Start-Sleep -Seconds 3
    Save-Frame '08-expanded' 4
    Assert-Selection $afterModes 'Expand'
    Send-Key '{F11}'
    Send-Key '^+e'
    Assert-Selection $afterModes 'Balance'
    Send-Key '^+w'
    Save-Frame '09-before-restore' 3
    Send-Key '^+r'
    Save-Frame '10-restored' 4
    Assert-Selection $afterModes 'Restore'
    Send-Key '^l'
    Send-Key '{ESC}'
    Assert-Selection $afterModes 'Address cancel'
    Send-Key '^k'
    Send-Key '{ESC}'
    Assert-Selection $afterModes 'Command palette cancel'
    # The isolated profile defaults to the dark theme and no automatic theme.
    Send-Key '^,'
    Send-Key ' '
    Send-Key '{ENTER}'
    Start-Sleep -Seconds 2
    Save-Frame '11-light' 4
    Assert-Selection $afterModes 'Preferences'
    Send-Key '{F11}'
    # Insert and remove a batch in the synthetic directory only. The watcher
    # must converge without F5 while both the other panes and selection survive.
    $batch = @(1..128 | ForEach-Object { Join-Path $folder ('batch-{0:D4}.txt' -f $_) })
    foreach ($path in $batch) { [IO.File]::WriteAllText($path, 'abcd') }
    Start-Sleep -Seconds 3
    Assert-Selection $afterModes 'External batch create'
    Send-Key 'b'
    Send-Key 'atch'
    Send-Key '{DOWN}'
    Send-Key '^a'
    $found = @(Copy-Selection | ForEach-Object { [IO.Path]::GetFileName($_) })
    $names = @($batch | ForEach-Object { [IO.Path]::GetFileName($_) })
    if ($found.Count -ne 128 -or (Compare-Object $found $names)) { throw "Unexpected filtered batch: $found" }
    Save-Frame '12-batch' 4
    Send-Key '{ESC}'
    Send-Key '{HOME}'
    foreach ($path in $batch) { [IO.File]::Delete($path) }
    Start-Sleep -Seconds 3
    Send-Key '^a'
    $remaining = @(Copy-Selection)
    if ($remaining.Count -lt 6 -or @($remaining | Where-Object { $_ -like '*batch-*.txt' }).Count -gt 0) {
        throw "Stale entries after external removal: $remaining"
    }
    Send-Key '{HOME}'
    Send-Key 'z'
    Send-Key 'zempty'
    Save-Frame '13-filter-empty' 4
    if ($ProfileDirectory -eq 'Papka-Test' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        $empty = [Drawing.Bitmap]::new((Join-Path $out '13-filter-empty.png'))
        try {
            $resetX = [int](($empty.Width + 220) / 2) # Visible pane, excluding the sidebar.
            $resetY = Find-FilterResetY $empty $resetX
        } finally { $empty.Dispose() }
        Write-Host "Filter reset: x=$resetX y=$resetY"
        Point-At $resetX $resetY
        Mouse-Event 2
        Mouse-Event 4
        Start-Sleep -Milliseconds 700
        Send-Key '{END}'
        Assert-Names @('Узел крепления.pdf')
        Save-Frame '24-filter-reset' 4
    } else {
        Send-Key '{ESC}'
    }
    Send-Key '{F11}'
    Save-Frame '14-final' 4
    # Exercise the new views in this disposable profile after the shared
    # layout checks. Keep all fixtures outside the normal test folder.
    if ($env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        Send-Key '^,'
        Save-Window '56-preferences'
        Send-Key '^{TAB}'
        Save-Window '57-extension-groups'
        Send-Key '{ESC}'
        Send-Key '{F1}'
        Save-Window '58-shortcuts'
        # RC5 showed the appearance palette under the F1 title. Its red
        # and green swatches are absent from the monochrome shortcut list.
        # Comparing raw RGB equality is unreliable while the backdrop fades.
        function Test-HelpPalette([string]$name) {
            $bitmap = [Drawing.Bitmap]::new((Join-Path $out "$name.png"))
            try {
                $cx = [int]($bitmap.Width / 2)
                $cy = [int]($bitmap.Height / 2)
                $red = 0
                $green = 0
                for ($y = $cy - 140; $y -lt $cy + 100; $y += 2) {
                    for ($x = $cx; $x -lt $cx + 230; $x += 2) {
                        $pixel = $bitmap.GetPixel($x,$y)
                        if ($pixel.R - $pixel.G -gt 60 -and $pixel.R - $pixel.B -gt 40) { $red++ }
                        if ($pixel.G - $pixel.R -gt 40 -and $pixel.G - $pixel.B -gt 25) { $green++ }
                    }
                }
                return ($red -gt 40 -and $green -gt 40)
            } finally { $bitmap.Dispose() }
        }
        if (!(Test-HelpPalette '56-preferences')) { throw 'General appearance palette missing from test fixture' }
        if (Test-HelpPalette '58-shortcuts') { throw 'General settings leaked into F1' }
        Send-Key '{END}'
        Save-Window '58b-shortcuts-end'
        $top = [Drawing.Bitmap]::new((Join-Path $out '58-shortcuts.png'))
        $end = [Drawing.Bitmap]::new((Join-Path $out '58b-shortcuts-end.png'))
        try {
            $changed = 0
            $cx = [int]($top.Width / 2)
            $cy = [int]($top.Height / 2)
            for ($y = $cy - 110; $y -lt $cy + 110; $y += 3) {
                for ($x = $cx - 230; $x -lt $cx + 230; $x += 3) {
                    if ([Math]::Abs([int]$top.GetPixel($x,$y).G - [int]$end.GetPixel($x,$y).G) -gt 45) { $changed++ }
                }
            }
            if ($changed -lt 80) { throw "End did not scroll F1 ($changed samples)" }
        } finally { $top.Dispose(); $end.Dispose() }
        Send-Key '{ESC}'
        $docDir = New-Item -ItemType Directory -Path (Join-Path $sample 'Markdown')
        $docName = Join-Path $docDir.FullName 'README.md'
        [IO.File]::WriteAllText($docName, @'
# Проект ограждения

**Редакция 3** · Проверить *перед выдачей*. Файл `section-02.dwg`.

> Данные для проверки предпросмотра.

- [x] Сверить отметки
- [ ] Обновить ведомость

| Разрез | Стадия |
| --- | --- |
| 1–1 | РД |
| 2–2 | В работе |
'@)
        Send-Key '^l'
        [Windows.Forms.Clipboard]::SetText($docDir.FullName)
        Send-Key '^a'
        Send-Key '^v'
        Send-Key '{ENTER}'
        Start-Sleep -Seconds 1
        Send-Key '{HOME}'
        $docSelection = @(Copy-Selection)
        if ($docSelection.Count -ne 1 -or [IO.Path]::GetFileName($docSelection[0]) -ne 'README.md') {
            throw 'Markdown fixture not selected'
        }
        Send-Key ' '
        Save-Frame '59-markdown' 4
        Send-Key '{ESC}'
        Assert-Selection $docSelection 'Markdown close'
    }
    if ($ProfileDirectory -eq 'Papka-Test' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        # Test the actual settings draft in both directions. Keep the
        # isolated session and restore normal geometry before other checks.
        $prefsDb = Join-Path $sample "$ProfileDirectory/workspaces.sqlite3"
        $readCompact = @'
import pathlib, sqlite3, sys
with sqlite3.connect(pathlib.Path(sys.argv[1]).resolve().as_uri()+"?mode=ro", uri=True) as db:
    print(db.execute("SELECT value FROM app_values WHERE name='compact_panels'").fetchone()[0])
'@
        foreach ($compact in @("1", "0")) {
            Send-Key '^,'
            Send-Key '{DOWN 4}' # Theme, glass, sidebar, inspector, compact panels
            Send-Key ' '
            Send-Key '{ENTER}'
            Start-Sleep -Seconds 2
            $actual = python -c $readCompact $prefsDb
            if ($LASTEXITCODE -ne 0 -or $actual -ne $compact) { throw "Panel density expected $compact, got $actual" }
            Save-Frame "60-compact-$compact" 4
            Assert-Selection $docSelection "Panel density $compact"
        }
        Point-At 510 310
        Assert-Idle 'Four panes'
        # Use the exact same binary, with a separate blank test profile. The
        # app reads the two settings on startup through its usual SQLite path.
        $app.Kill()
        $app.WaitForExit()
        $app.Dispose()
        $sample = Join-Path $env:RUNNER_TEMP ('Papka-NoMotion-' + [guid]::NewGuid())
        $data = New-Item -ItemType Directory -Force (Join-Path $sample 'Papka-Test')
        $db = Join-Path $data.FullName 'workspaces.sqlite3'
        $trace = Join-Path $data.FullName 'ui-frames.csv'
        $seed = @'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute("CREATE TABLE app_values(name TEXT PRIMARY KEY, value TEXT NOT NULL)")
    db.executemany("INSERT INTO app_values VALUES (?, ?)", [('animations', sys.argv[2]), ('system_icons', '0')])
    # Windows Known Folders need not follow USERPROFILE. Hiding that
    # section makes the Projects controls independent of machine layout.
    db.execute("INSERT INTO app_values VALUES ('collapsed_sections','Места')")
    db.execute("CREATE TABLE app_flags(name TEXT PRIMARY KEY)")
    db.execute("INSERT INTO app_flags VALUES ('tour_seen')")
'@
        python -c $seed $db 0
        if ($LASTEXITCODE -ne 0) { throw 'Could not initialize isolated reduced-motion profile' }
        $start.Environment['LOCALAPPDATA'] = $sample
        $app = [Diagnostics.Process]::Start($start)
        $deadline = (Get-Date).AddSeconds(45)
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
            if ($app.HasExited) { throw 'Papka exited in the second profile' }
            $window = $app.MainWindowHandle
        } until ($window -ne [IntPtr]::Zero -or (Get-Date) -gt $deadline)
        if ($window -eq [IntPtr]::Zero) { throw 'No reduced-motion window' }
        [void][PapkaWindow]::ShowWindow($window, 3)
        [void][PapkaWindow]::SetForegroundWindow($window)
        Start-Sleep -Seconds 3
        Send-Key '^1'
        Send-Key '{END}'
        Assert-Names @('Узел крепления.pdf')
        Save-Frame '42-no-motion-icons' 1
        $off = Trace-Since 0 | Select-Object -Last 1
        if (!$off -or $off.effects -ne '0' -or $off.icons -ne '0') { throw 'Preferences ignored' }
        # Stable sidebar geometry before any navigation or recent folders.
        function Assert-Project([string]$name, [int]$tabs, [int]$mode) {
            $query = @'
import pathlib, sqlite3, sys, time
uri = pathlib.Path(sys.argv[1]).resolve().as_uri() + "?mode=ro"
for _ in range(20):
    with sqlite3.connect(uri, uri=True) as db:
        project = db.execute("SELECT project FROM pane_projects WHERE workspace_name='Default'").fetchone()
        active = db.execute("SELECT active_tab FROM workspace_groups WHERE workspace_name='Default'").fetchone()
        tabs = db.execute("SELECT pinned,view_mode FROM workspace_tabs WHERE workspace_name='Default' ORDER BY position").fetchall()
    if ((project or ('-',))[0] == sys.argv[2] and len(tabs) == int(sys.argv[3]) and active == (len(tabs)-1,)
        and tabs[0][0] == 1 and tabs[-1][1] == int(sys.argv[4])):
        break
    time.sleep(.35)
else:
    sys.exit(f"Unexpected project, active tab or pin: {project}, {active}, {tabs}")
'@
            python -c $query $db $name $tabs $mode
            if ($LASTEXITCODE -ne 0) { throw "Project mismatch: $name" }
        }
        function New-TestProject([string]$name) {
            Click-At 195 102
            Send-Key '^a'
            Send-Key $name
            Send-Key '{ENTER}'
        }
        Toggle-Pin
        New-TestProject 'Alpha'
        Assert-Project 'Alpha' 1 0
        Send-Key '^t'
        Send-Key '^3'
        New-TestProject 'Beta'
        Assert-Project 'Beta' 2 2
        Send-Key '^w'
        Assert-Project 'Beta' 1 0
        Click-At 62 130
        Assert-Project 'Alpha' 2 2
        Save-Frame '43-project-alpha' 1
        # At 96 DPI with five columns XLSX is the first tile on row two.
        # Check the file glyph, not the label or a neighbouring green tile.
        $tiles = [Drawing.Bitmap]::new((Join-Path $out '43-project-alpha.png'))
        try {
            $green = 0
            for ($x = 255; $x -le 333; $x += 2) {
                for ($y = 278; $y -le 355; $y += 2) {
                    $c = $tiles.GetPixel($x,$y)
                    if ($c.G -gt 105 -and $c.G -gt $c.R+30 -and $c.G -gt $c.B+16) { $green++ }
                }
            }
            Write-Host "Empty XLSX tile: $green green samples"
            if ($green -lt 25) { Record-CheckFailure 'The empty workbook tile lost its sheet icon' }
        } finally { $tiles.Dispose() }
        Click-At 62 158
        Assert-Project 'Beta' 1 0
        Save-Frame '44-project-beta' 1
        # Locate the project close button relative to the first tab line.
        $strip = [Drawing.Bitmap]::new((Join-Path $out '44-project-beta.png'))
        try {
            $indicator = Find-TabIndicator $strip 240 610
            $projectX = $indicator.Start - 26
            if ($projectX -lt 250) { throw 'Project close button not located' }
        } finally { $strip.Dispose() }
        Click-At $projectX 49
        Assert-Project '-' 1 0
        Assert-Names @('Узел крепления.pdf')
        Save-Frame '45-project-return' 1
        Toggle-Pin
        Open-TestFolder $large
        Start-Sleep -Seconds 2
        Test-Modes $false
        Assert-Idle 'List without effects'
        Open-TestFolder $deep
        Send-Key '{BACKSPACE 7}'
        Assert-Folder $folder
        Assert-Names @('focus-a')
        Save-Frame '46-no-motion-up' 1
        . (Join-Path $PSScriptRoot 'windows-integrations.ps1')
        $app.Kill()
        $app.WaitForExit()
        . (Join-Path $PSScriptRoot 'review-windows.ps1')
    }
    if ($ProfileDirectory -eq 'Papka' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        # Close a real four-pane window, then change the primary session.
        # The restored child must own the older layout, not the live one.
        Send-Key '{ESC}'
        if (!$app.CloseMainWindow() -or !$app.WaitForExit(15000)) { throw 'Four-pane close failed' }
        $app.Dispose()
        $app = [Diagnostics.Process]::Start($start)
        $deadline = (Get-Date).AddSeconds(40)
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
            $window = $app.MainWindowHandle
        } until ($window -ne [IntPtr]::Zero -or (Get-Date) -gt $deadline)
        [void][PapkaWindow]::ShowWindow($window, 3)
        [void][PapkaWindow]::SetForegroundWindow($window)
        Save-Frame '61-before-reopen' 4
        Send-Key '^+w'
        Save-Frame '62-primary' 3
        Send-Key '^%w'
        $deadline = (Get-Date).AddSeconds(40)
        $child = $null
        do {
            Start-Sleep -Milliseconds 300
            $child = Get-Process -Name $app.ProcessName -ErrorAction SilentlyContinue |
                Where-Object { $_.Id -ne $app.Id -and $_.Path -eq $start.FileName -and $_.MainWindowHandle -ne [IntPtr]::Zero } |
                Select-Object -First 1
        } until ($child -or (Get-Date) -gt $deadline)
        if (!$child) { throw 'Ctrl+Alt+W did not open a second Papka window' }
        try {
            $window = $child.MainWindowHandle
            [void][PapkaWindow]::ShowWindow($window,3)
            [void][PapkaWindow]::SetForegroundWindow($window)
            Start-Sleep -Seconds 3
            Save-Window '63-restored'
            $db = Join-Path $sample "$ProfileDirectory/workspaces.sqlite3"
            $counts = @'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    print(db.execute("SELECT count(*) FROM workspace_groups WHERE workspace_name='Default'").fetchone()[0],
          db.execute("SELECT count(*) FROM closed_windows").fetchone()[0],
          db.execute("SELECT count(*) FROM workspace_groups WHERE workspace_name=(SELECT snapshot FROM closed_windows ORDER BY id DESC LIMIT 1)").fetchone()[0])
'@
            if ((python -c $counts $db) -ne '3 0 0') { throw 'Restored window replaced the live session or left a duplicate' }
            if (!$child.CloseMainWindow() -or !$child.WaitForExit(15000)) { throw 'Restored window did not close' }
            if ($app.HasExited -or (python -c $counts $db) -ne '3 1 4') { throw 'Wrong layout restored or primary window lost' }
        } finally {
            if (!$child.HasExited) { $child.Kill(); $child.WaitForExit() }
            $child.Dispose()
        }
    }
    if ($checkFailures.Count) { throw ($checkFailures -join '; ') }
} catch {
    if ($ProfileDirectory -eq 'Papka-Test' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        try { Read-Trace | Select-Object -Last 14 | Write-Host } catch { }
        try { Save-Window 'failure' } catch { }
    }
    throw
} finally { if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }; $app.Dispose() }
