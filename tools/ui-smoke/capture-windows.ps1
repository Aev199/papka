param([Parameter(Mandatory)][string]$Executable, [ValidateSet("Papka-Test", "Papka")][string]$ProfileDirectory = "Papka-Test")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class PapkaWindow {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr w, out Rect r);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern void mouse_event(int flags, int x, int y, int data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, int flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr w, int state);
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
$app = [Diagnostics.Process]::Start($start)
try {
    $deadline = (Get-Date).AddSeconds(45)
    do {
        Start-Sleep -Milliseconds 250
        $app.Refresh()
        if ($app.HasExited) { throw "Papka exited before capture ($($app.ExitCode))" }
        $window = $app.MainWindowHandle
    } until ($window -ne [IntPtr]::Zero -or (Get-Date) -gt $deadline)
    if ($window -eq [IntPtr]::Zero) { throw 'No Papka window available for capture' }
    [void][PapkaWindow]::ShowWindow($window, 3)
    [void][PapkaWindow]::SetForegroundWindow($window)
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
    if ($ProfileDirectory -eq 'Papka-Test') {
        # Only touch the disposable profile. Verify the actual clipboard paths
        # after virtual scrolling, refresh and reversing the selection direction.
        $large = Join-Path $folder 'focus-b'
        for ($i = 1; $i -le 10000; $i++) {
            [IO.File]::WriteAllText((Join-Path $large ('row-{0:D5}.txt' -f $i)), '')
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
        Open-TestFolder $large
        Start-Sleep -Seconds 2
        Send-Key '{END}'
        Send-Key '+{UP}'
        Assert-Names @('row-09999.txt','row-10000.txt')
        Save-Frame '15-large-end' 1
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
            # With a fresh profile the second enabled folder action is Create.
            Click-At 330 370 8
            Save-Frame '25a-before-keys' 1
            Send-Key '{HOME}'
            Send-Key '{DOWN}'
            Send-Key '{RIGHT}'
            Save-Frame '25-create-submenu' 1
            Send-Key '{ESC}'
            Save-Frame '26-parent-menu' 1
            Send-Key '{ESC}'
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
                    if ($changed -lt 150) { throw "No visible transition from $before to $after ($changed samples)" }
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
            function Drop-OnParent([int]$button, [int]$rowY) {
                Point-At 310 $rowY
                try {
                    Mouse-Event $button
                    Start-Sleep -Milliseconds 100
                    Point-At 345 $rowY
                    if ($button -eq 2) { [PapkaWindow]::keybd_event(17,0,0,[UIntPtr]::Zero) }
                    Point-At 634 85
                    Point-At 640 85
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
                Click-At 638 85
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
            Drag-Row 263 16 $false
            Save-Frame '21-move' 1
            if ((Test-Path (Join-Path $folder $xls)) -or !(Test-Path (Join-Path $target $xls))) {
                throw 'Shift drag did not move the spreadsheet'
            }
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
                if ($visible -lt 72) { throw "Active tab clipped, only $visible px visible" }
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
                $closeX = 0
                foreach ($x in 230..420) {
                    $pixel = $strip.GetPixel($x,33)
                    if ($pixel.B -gt 200 -and $pixel.B -gt $pixel.R + 70) { $closeX = $x - 3 }
                }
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
                if ($hits -lt 100) { throw "Embedded DWG preview missing ($hits samples)" }
            } finally { $shot.Dispose() }
            Send-Key '{ESC}'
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
    Send-Key '%+{LEFT}'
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
        Point-At 620 434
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
} finally { if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }; $app.Dispose() }
