# Loaded by capture-windows.ps1 only on the disposable hosted desktop.
# No machine configuration, shares, handlers or desktop settings are changed.
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $ProfileDirectory -ne 'Papka-Test') {
    throw 'Integration checks require the hosted test profile'
}
Assert-Focus
Write-Host "Host: $([Environment]::OSVersion.VersionString); DPI=$([PapkaWindow]::GetDpiForWindow($window)); monitors=$([Windows.Forms.Screen]::AllScreens.Length); RDP=$([Windows.Forms.SystemInformation]::TerminalServerSession)"

# Exercise the binary's production Shell-helper entry point with a known
# PNG. Check its cache, not the UI fallback that can draw the source PNG.
$probe = [Diagnostics.ProcessStartInfo]::new((Resolve-Path $Executable).Path)
$probe.UseShellExecute = $false
$profile = [IO.Directory]::CreateDirectory((Join-Path $sample 'shell-check')).FullName
$probe.Environment['LOCALAPPDATA'] = $profile
$picture = Join-Path $profile 'shell.png'
$bitmap = [Drawing.Bitmap]::new(160,110)
$canvas = [Drawing.Graphics]::FromImage($bitmap)
try {
    $canvas.Clear([Drawing.Color]::FromArgb(11,173,149))
    $bitmap.Save($picture,[Drawing.Imaging.ImageFormat]::Png)
} finally { $canvas.Dispose(); $bitmap.Dispose() }
foreach ($arg in '--preview-thumbnail',$picture,'96') { $probe.ArgumentList.Add($arg) }
$worker = [Diagnostics.Process]::Start($probe)
try {
    if (!$worker.WaitForExit(12000)) { $worker.Kill(); throw 'Shell image helper timed out' }
    if ($worker.ExitCode -eq 0) {
        $png = @(Get-ChildItem (Join-Path $profile 'Papka-Test/thumbnails') -Filter '*.png')
        if ($png.Count -ne 1) { throw 'No unique PNG from Shell' }
        $image = [Drawing.Bitmap]::new($png[0].FullName)
        try {
            $mid = $image.GetPixel([int]($image.Width/2),[int]($image.Height/2))
            if ($image.Width -gt 96 -or $image.Height -gt 96 -or $mid.R -gt 60 -or $mid.G -lt 120 -or $mid.B -lt 115) {
                throw 'Shell thumbnail does not represent source content'
            }
            Write-Host "Shell thumbnail: $($image.Width)x$($image.Height), content verified"
        } finally { $image.Dispose() }
    } else { Write-Warning "Shell PNG provider unavailable (exit $($worker.ExitCode)); no visual pass claimed" }
} catch { Record-CheckFailure "Shell image check: $($_.Exception.Message)" }
finally { $worker.Dispose() }

# Public CAD fixtures are data only. Pin both revision and bytes, never
# commit the files, and never fall back to a synthetic image for this check.
$drawings = [IO.Directory]::CreateDirectory((Join-Path $sample 'drawings')).FullName
$base = 'https://raw.githubusercontent.com/LibreDWG/libredwg/dc5d5de5b04c74ae9321ec5e08edb9f44c58f092/test/test-data'
$samples = @(
    @{path='sample_2000.dwg'; name='A-DIB.dwg'; kind=2; sha='4b8d9b1396a6d0decaa328dfc7cf17a09f2afa716ff8f40e9ca62ad1f1504ffa'},
    @{path='sample_2018.dwg'; name='B-PNG.dwg'; kind=2; sha='cbbac87415e5fc90ab8b0fad2df7cdbf6dda55907c7bf58694a7606d008ad4ef'},
    @{path='2018/Point.dwg'; name='C-NoPreview.dwg'; kind=3; sha='6c4310bd660f2d621c4e5337d4cf9b2621178d4970cf748c210cef520cd1f779'}
)
$ready = $true
foreach ($entry in $samples) {
    # Verify the response in memory before putting any file on disk.
    try {
        $response = Invoke-WebRequest "$base/$($entry.path)" -TimeoutSec 15 -MaximumRedirection 0
    } catch { Write-Warning 'Public DWG fixture unavailable; native DWG check skipped'; $ready = $false; break }
    $raw = [IO.MemoryStream]::new()
    try {
        $response.RawContentStream.Position = 0
        $response.RawContentStream.CopyTo($raw)
        $bytes = $raw.ToArray()
    } finally { $raw.Dispose() }
    if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)) -ne $entry.sha) {
        throw 'Unexpected DWG fixture digest'
    }
    [IO.File]::WriteAllBytes((Join-Path $drawings $entry.name), $bytes)
}
# Native Quick Look does not prove a particular CAD/Office handler is
# installed. Run the local workbook/empty-file cases even without DWG access.
$documents = [IO.Directory]::CreateDirectory((Join-Path $sample 'documents')).FullName
python (Join-Path $PSScriptRoot 'preview-workbook.py') (Join-Path $documents 'A-Table.xlsx')
if ($LASTEXITCODE -ne 0) { throw 'Cannot create the Quick Look workbook' }
[IO.File]::WriteAllText((Join-Path $documents 'B-Empty.xlsx'),'')
[IO.File]::WriteAllText((Join-Path $documents 'C-Empty.dwg'),'')
function Test-Previews([string]$directory, $cases) {
    Open-TestFolder $directory
    Send-Key '{HOME}'
    $index = 0
    foreach ($entry in $cases) {
        if ($index) { Send-Key '{DOWN}' }
        Assert-Names @($entry.name)
        $startFrame = Trace-Count
        Send-Key ' '
        $clock = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 120
            $frame = Trace-Since $startFrame | Where-Object key -eq '0' | Select-Object -Last 1
        } until (($frame -and [int]$frame.preview -ge 2) -or $clock.ElapsedMilliseconds -gt 8000)
        if (!$frame -or [int]$frame.preview -ne $entry.kind) { Record-CheckFailure "Wrong preview for $($entry.name)" }
        Start-Sleep -Milliseconds 650
        Save-Window "47-$($entry.name)"
        Write-Host "Quick Look: $($entry.name) expected=$($entry.kind) preview=$($frame.preview)"
        Send-Key '{ESC}'
        Assert-Names @($entry.name)
        $index++
    }
}
if ($ready) { Test-Previews $drawings $samples }
Test-Previews $documents @(
    @{name='A-Table.xlsx'; kind=5},
    @{name='B-Empty.xlsx'; kind=3},
    @{name='C-Empty.dwg'; kind=3}
)

# Use a pre-existing loopback mapping only, and only the disposable
# directory. A runner with SMB disabled does not qualify as a network test.
$long = $sample
while ($long.Length -lt 270) { $long = Join-Path $long 'Проект-длинное-имя-1234567890' }
[void][IO.Directory]::CreateDirectory($long)
[IO.File]::WriteAllText((Join-Path $long 'alpha.txt'),'a')
$unc = '\\localhost\' + $long.Substring(0,1) + '$' + $long.Substring(2)
function Assert-UncSelection([string]$leaf) {
    [Windows.Forms.Clipboard]::Clear()
    Send-Key '^c'
    try { $actual = [PapkaWindow]::SingleFileDrop() }
    catch { Record-CheckFailure "CF_HDROP for $leaf failed: $($_.Exception.Message)"; return }
    $expected = "$unc\$leaf"
    $legacy = @([Windows.Forms.Clipboard]::GetFileDropList())
    Write-Host "SMB $leaf path length: expected=$($expected.Length), CF_HDROP=$($actual.Length), WinForms=$($legacy[0].Length)"
    if ($actual -ne $expected) { Record-CheckFailure "CF_HDROP did not preserve the complete UNC path to $leaf" }
}
if ([IO.File]::Exists("$unc\alpha.txt")) {
    $beforeUNC = $checkFailures.Count
    Open-TestFolder $unc
    Start-Sleep -Milliseconds 1200
    Send-Key '{HOME}'
    Assert-UncSelection 'alpha.txt'
    [IO.File]::WriteAllText((Join-Path $long 'beta.txt'),'b')
    Send-Key '{F5}'
    Start-Sleep -Milliseconds 1400
    Send-Key '{END}'
    Assert-UncSelection 'beta.txt'
    Save-Window '48-loopback'
    if ($checkFailures.Count -eq $beforeUNC) {
        Write-Host "SMB localhost: $($unc.Length) character UNC, external change and F5 verified"
    }
} else { Write-Warning 'SMB localhost not available; UNC acceptance not claimed' }

# Return to a local folder. Only this one file is exposed to Explorer.
$origin = [IO.Directory]::CreateDirectory((Join-Path $sample 'transfer-out')).FullName
[IO.File]::WriteAllText((Join-Path $origin 'outbound.txt'),'papka-out')
Open-TestFolder $origin
Send-Key '{HOME}'
Assert-Names @('outbound.txt')
[void][PapkaWindow]::ShowWindow($window, 9)
Start-Sleep -Milliseconds 700
foreach ($width in 1200,804,640) {
    if (![PapkaWindow]::MoveWindow($window,0,0,$width,680,$true)) { throw 'Could not resize test window' }
    Start-Sleep -Milliseconds 800
    Assert-Names @('outbound.txt')
    Send-Key '^i'
    Send-Key 'o'
    Send-Key 'ut'
    Save-Window "49-window-$width"
    $display = [Windows.Forms.Screen]::PrimaryScreen.Bounds.Width
    if ($width -gt $display) {
        # Preserve the same layout and capture the clipped right edge too.
        if (![PapkaWindow]::MoveWindow($window,($display-$width),0,$width,680,$true)) { throw 'Could not reveal right edge' }
        Start-Sleep -Milliseconds 700
        Save-Window "49-window-$width-right"
    }
    Send-Key '{ESC}'
    Send-Key '^i'
    Send-Key '{HOME}'
    Assert-Names @('outbound.txt')
    $rect = [PapkaWindow+Rect]::new()
    [void][PapkaWindow]::GetWindowRect($window,[ref]$rect)
    Write-Host "Window width: requested $width, actual $($rect.Right-$rect.Left), captured at most $([Windows.Forms.Screen]::PrimaryScreen.Bounds.Width)"
}

# A dedicated Explorer folder in this runner, never a user's Explorer
# window. Refuse to inject a drag if either endpoint is covered.
function Window-At([int]$x, [int]$y) {
    $leaf = [PapkaWindow]::WindowFromPoint(([long]$y -shl 32) -bor [long]$x)
    [PapkaWindow]::GetAncestor($leaf, 2)
}
function Test-Explorer {
    $destination = [IO.Directory]::CreateDirectory((Join-Path $sample 'transfer-in')).FullName
    $view = $null
    try {
        $shell = New-Object -ComObject Shell.Application
        $shell.Open($destination)
        for ($i=0; $i -lt 30 -and !$view; $i++) {
            Start-Sleep -Milliseconds 300
            $view = $shell.Windows() | Where-Object {
                $_.LocationURL -and ([uri]$_.LocationURL).LocalPath.TrimEnd('\') -eq $destination
            } | Select-Object -First 1
        }
        if (!$view) { Write-Warning 'Explorer is unavailable on this desktop'; return }
        $other = [IntPtr]$view.HWND
        [void][PapkaWindow]::ShowWindow($other,9)
        [void][PapkaWindow]::MoveWindow($other,460,0,560,680,$true)
        [void][PapkaWindow]::SetForegroundWindow($window)
        Start-Sleep -Milliseconds 800
        # If the Shell retained focus, activate only the known Papka row.
        if ([PapkaWindow]::GetForegroundWindow() -eq $other -and (Window-At 290 148) -eq $window) {
            [Windows.Forms.Cursor]::Position = [Drawing.Point]::new(290,148)
            Mouse-Event 2
            Mouse-Event 4
            Start-Sleep -Milliseconds 650
        }
        if ([PapkaWindow]::GetForegroundWindow() -ne $window -or (Window-At 290 148) -ne $window -or (Window-At 904 359) -ne $other) {
            Write-Warning 'Explorer drop area not available; no input sent'; return
        }
        # The first row is selected and this Explorer window is empty.
        Point-At 290 148
        try {
            Mouse-Event 2
            Start-Sleep -Milliseconds 130
            Point-At 332 148
            [PapkaWindow]::keybd_event(17,0,0,[UIntPtr]::Zero)
            foreach ($x in 545,680,760,860,904) {
                [Windows.Forms.Cursor]::Position = [Drawing.Point]::new($x,359)
                Start-Sleep -Milliseconds 180
            }
        } finally {
            Mouse-Event 4
            [PapkaWindow]::keybd_event(17,0,2,[UIntPtr]::Zero)
        }
        Start-Sleep -Seconds 2
        $outbound = Join-Path $destination 'outbound.txt'
        $source = Join-Path $origin 'outbound.txt'
        if (!(Test-Path $source) -or [IO.File]::ReadAllText($source) -ne 'papka-out') {
            throw 'External drop changed the source'
        }
        if (!(Test-Path $outbound)) { Write-Warning 'Explorer: outbound drop not observed' }
        elseif ([IO.File]::ReadAllText($outbound) -ne 'papka-out') { throw 'Wrong outbound content' }
        else { Write-Host 'Explorer: outbound copy verified' }
        $inbound = Join-Path $destination 'inbound.txt'
        [IO.File]::WriteAllText($inbound,'explorer-in')
        [void][PapkaWindow]::SetForegroundWindow($other)
        Start-Sleep -Milliseconds 1500
        Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
        $element = [Windows.Automation.AutomationElement]::FromHandle($other)
        $cond = [Windows.Automation.PropertyCondition]::new(
            [Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::ListItem)
        $item = $element.FindAll([Windows.Automation.TreeScope]::Descendants,$cond) |
            Where-Object { $_.Current.Name -in 'inbound','inbound.txt' } | Select-Object -First 1
        if (!$item) { Write-Warning 'Explorer: inbound item not exposed by UI Automation'; return }
        $point = $item.GetClickablePoint()
        if ((Window-At $point.X $point.Y) -ne $other -or (Window-At 323 382) -ne $window) {
            Write-Warning 'Explorer: inbound endpoints not visible'; return
        }
        [Windows.Forms.Cursor]::Position = [Drawing.Point]::new([int]$point.X,[int]$point.Y)
        Start-Sleep -Milliseconds 160
        try {
            Mouse-Event 2
            Start-Sleep -Milliseconds 130
            [PapkaWindow]::keybd_event(17,0,0,[UIntPtr]::Zero)
            foreach ($x in ([int]$point.X+12),450,395,350,323) {
                [Windows.Forms.Cursor]::Position = [Drawing.Point]::new($x,382)
                Start-Sleep -Milliseconds 180
            }
        } finally {
            Mouse-Event 4
            [PapkaWindow]::keybd_event(17,0,2,[UIntPtr]::Zero)
        }
        Start-Sleep -Seconds 2
        $received = Join-Path $origin 'inbound.txt'
        if (!(Test-Path $inbound) -or [IO.File]::ReadAllText($inbound) -ne 'explorer-in') {
            throw 'Explorer copy changed the source'
        }
        if (!(Test-Path $received)) { Write-Warning 'Explorer: inbound drop not observed'; return }
        if ([IO.File]::ReadAllText($received) -ne 'explorer-in') { throw 'Wrong inbound content' }
        Write-Host 'Explorer: inbound copy verified'
    } finally {
        if ($view -and ([uri]$view.LocationURL).LocalPath.TrimEnd('\') -eq $destination) { $view.Quit() }
    }
}
try { Test-Explorer } catch [System.Runtime.InteropServices.COMException], [System.Management.Automation.MethodInvocationException] {
    Write-Warning "Explorer automation unavailable ($($_.Exception.GetType().Name)); do not count cross-window acceptance"
}
