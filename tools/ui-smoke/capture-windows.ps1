param([Parameter(Mandatory)][string]$Executable)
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
New-Item -ItemType Directory -Path "$folder/Архив" -Force | Out-Null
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
    function Save-Frame([string]$name) {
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
    Send-Key '^1'
    Send-Key '{DOWN}'
    Save-Frame '01-single'
    Send-Key '^+s'
    Save-Frame '02-split'
    Send-Key '^%s'
    Send-Key '%+{LEFT}'
    Send-Key '^%s'
    Save-Frame '03-four'
} finally { if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }; $app.Dispose() }
