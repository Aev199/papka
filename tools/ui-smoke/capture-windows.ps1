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
    function Assert-Folder([string]$expected) {
        $db = Join-Path $sample "$ProfileDirectory/workspaces.sqlite3"
        $check = @'
import os, pathlib, sqlite3, sys, time
uri = pathlib.Path(sys.argv[1]).resolve().as_uri() + "?mode=ro"
deadline = time.monotonic() + 15
while True:
    with sqlite3.connect(uri, uri=True) as db:
        row = db.execute("SELECT left_path FROM workspace_tabs WHERE workspace_name='Default' AND position=0").fetchone()
    if row and os.path.samefile(row[0], sys.argv[2]):
        break
    if time.monotonic() >= deadline:
        sys.exit(f"Expected {sys.argv[2]}, received {row}")
    time.sleep(0.4)
'@
        python -c $check $db $expected
        if ($LASTEXITCODE -ne 0) { throw 'Quick filter navigation failed' }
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
} finally { if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }; $app.Dispose() }
