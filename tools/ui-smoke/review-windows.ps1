# Isolated hosted sessions only. Keep the input, fixtures, icon preference and
# pixel regions identical. Never send these coordinates to a user's desktop.
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $ProfileDirectory -ne 'Papka-Test') {
    throw 'Review requires a disposable hosted Papka-Test desktop'
}

# A strip records the actual desktop, not just the time Explorer::render began.
# No image encoding, GetPixel, trace I/O or sleep in Send-Key in the timed loop.
function Measure-Transition([string]$name, [string]$keys) {
    Assert-Focus
    Start-Sleep -Milliseconds 250
    $hover = $name -eq 'hover'
    $region = if ($hover) { [Drawing.Rectangle]::new(296,70,32,30) }
              else { [Drawing.Rectangle]::new(220,32,800,204) }
    $first = Trace-Count
    $count = 25
    $strip = [Drawing.Bitmap]::new(($region.Width+86), ($region.Height*$count))
    $g = [Drawing.Graphics]::FromImage($strip)
    $times = [int[]]::new($count)
    $font = [Drawing.SystemFonts]::DefaultFont
    try {
        $g.Clear([Drawing.Color]::Black)
        $g.CopyFromScreen($region.Location,[Drawing.Point]::Empty,$region.Size)
        Assert-Focus
        $watch = [Diagnostics.Stopwatch]::StartNew()
        if ($hover) { [Windows.Forms.Cursor]::Position = [Drawing.Point]::new(312,85) }
        else { [Windows.Forms.SendKeys]::SendWait($keys) }
        $sent = $watch.ElapsedMilliseconds
        $interrupt = $null
        for ($i = 1; $i -lt $count; $i++) {
            Assert-Focus
            if ($i -eq 4 -and $name -eq 'interrupt') {
                $interrupt = $watch.ElapsedMilliseconds
                [Windows.Forms.SendKeys]::SendWait('{RIGHT}')
            }
            $g.CopyFromScreen($region.Location,[Drawing.Point]::new(0,($i*$region.Height)),$region.Size)
            $times[$i] = $watch.ElapsedMilliseconds
            if ($i -lt $count-1) { [Threading.Thread]::Sleep(15) }
        }
        $g.Flush()
        $firstChange = $lastChange = $null
        $returns = $maxGap = 0
        $stride = if ($hover) { 2 } else { 8 }
        $wasChanged = $false
        $maxDrift = 0
        for ($i = 0; $i -lt $count; $i++) {
            $top = $i*$region.Height
            $label = if ($i) { "+$($times[$i]) ms" } else { 'Before' }
            $g.DrawString($label,$font,[Drawing.Brushes]::White,($region.Width+3),($top+3))
            # The Up glyph must stay anchored while its background fades.
            # Track the bright ink bounds, not the pointer or the background.
            if ($hover) {
                $ink = [Drawing.Rectangle]::Empty
                for ($x = 3; $x -lt 29; $x++) {
                    for ($y = 3; $y -lt 27; $y++) {
                        if ($strip.GetPixel($x,($top+$y)).R -lt 110) { continue }
                        $point = [Drawing.Rectangle]::new($x,$y,1,1)
                        $ink = if ($ink.IsEmpty) { $point } else { [Drawing.Rectangle]::Union($ink,$point) }
                    }
                }
                if (!$i) { $before = $ink }
                if ($ink.IsEmpty) { Record-CheckFailure "$profileName missing Up glyph at sample $i" }
                $dx = [Math]::Abs(($ink.Left+$ink.Right)-($before.Left+$before.Right))
                $dy = [Math]::Abs(($ink.Top+$ink.Bottom)-($before.Top+$before.Bottom))
                $maxDrift = [Math]::Max($maxDrift,[Math]::Max($dx,$dy))
            }
            if (!$i) { continue }
            $maxGap = [Math]::Max($maxGap, ($times[$i]-$times[$i-1]))
            $fromBase = $fromPrev = 0
            for ($x = 1; $x -lt $region.Width; $x += $stride) {
                for ($y = 1; $y -lt $region.Height; $y += $stride) {
                    $px = $strip.GetPixel($x,($top+$y)).ToArgb()
                    if ($px -ne $strip.GetPixel($x,$y).ToArgb()) { $fromBase++ }
                    if ($px -ne $strip.GetPixel($x,($top+$y-$region.Height)).ToArgb()) { $fromPrev++ }
                }
            }
            $changed = $fromBase -ge 4
            if ($changed -and $null -eq $firstChange) { $firstChange = $times[$i] }
            if ($wasChanged -and !$changed) { $returns++ }
            if ($fromPrev -ge 4) { $lastChange = $times[$i] }
            $wasChanged = $changed
        }
        $g.Flush()
        $strip.Save((Join-Path $out "50-$profileName-$name.png"),[Drawing.Imaging.ImageFormat]::Png)
        # An unchanged F5 can be correct. A return to baseline is a signal
        # for inspection, not necessarily a flash (especially on navigation).
        Write-Host "Screen $profileName/$name ms: sent=$sent first=$firstChange last=$lastChange final=$($times[-1]) max-gap=$maxGap returns=$returns"
        if ($hover) { Write-Host "Up glyph max center drift per axis: $($maxDrift/2) px" }
        if ($null -ne $interrupt) {
            $during = @(Trace-Since $first | Where-Object { $_.key -eq '1' -and $_.morph -eq '1' })
            Write-Host "Right sent at $interrupt ms; inputs observed during morph=$($during.Count)"
        }
        if ($null -eq $firstChange -and $name -ne 'refresh') {
            Record-CheckFailure "$profileName/$($name): no changed desktop sample"
        }
    } finally { $g.Dispose(); $strip.Dispose() }
    if (!$hover -and !(Trace-Since $first | Where-Object key -eq '1')) {
        throw "Missing input for $profileName/$name"
    }
}

# USERPROFILE is the fixture root. Windows may create a visible AppData
# there, so Home can land one row before the intended focus-a directory.
function Select-MotionStart {
    Send-Key '{HOME}'
    $homeItems = @(Copy-Selection)
    if ($homeItems.Count -eq 1 -and [IO.Path]::GetFileName($homeItems[0]) -eq 'AppData') {
        Send-Key '{DOWN}'
    }
    Assert-Names @('focus-a')
}

function Test-MotionProfile([string]$profileName) {
    $sample = Join-Path $env:RUNNER_TEMP ('Papka-Review-' + [guid]::NewGuid())
    $data = New-Item -ItemType Directory -Force (Join-Path $sample 'Papka-Test')
    $trace = Join-Path $data.FullName 'ui-frames.csv'
    $effects = [int]($profileName -ne 'off')
    $trial = $profileName -eq 'trial'
    python -c $seed (Join-Path $data.FullName 'workspaces.sqlite3') $effects
    if ($LASTEXITCODE -ne 0) { throw 'Could not seed motion profile' }
    $start.Environment['LOCALAPPDATA'] = $sample
    $start.Environment['PAPKA_MOTION_SLOW'] = '1'
    $start.Environment['PAPKA_MOTION_TRIAL'] = if ($trial) { '80-190' } else { '' }
    $app = [Diagnostics.Process]::Start($start)
    try {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
            if ($app.HasExited) { throw 'Motion profile closed before capture' }
            $window = $app.MainWindowHandle
        } until ($window -ne [IntPtr]::Zero -or $clock.ElapsedMilliseconds -gt 45000)
        if ($window -eq [IntPtr]::Zero) { throw "No Papka window for $profileName" }
        [void][PapkaWindow]::ShowWindow($window,3)
        [void][PapkaWindow]::SetForegroundWindow($window)
        Start-Sleep -Seconds 3
        $rect = [PapkaWindow+Rect]::new()
        $screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds
        if (![PapkaWindow]::GetWindowRect($window,[ref]$rect) -or $rect.Left -gt 0 -or $rect.Top -gt 0 -or
            $rect.Right -lt 1020 -or $rect.Bottom -lt 680 -or $screen.Width -ne 1024 -or
            [PapkaWindow]::GetDpiForWindow($window) -ne 96) { throw 'Unexpected hosted window geometry' }
        Send-Key '^1'
        Select-MotionStart
        $header = Read-Trace | Select-Object -First 1
        $expected = if ($trial) { '#clocks,80,190' } else { '#clocks,100,220' }
        $last = Trace-Since 0 | Select-Object -Last 1
        if ($header -ne $expected -or !$last -or [int]$last.effects -ne $effects -or $last.icons -ne '0') {
            throw "Unexpected motion settings $header, effects=$($last.effects), icons=$($last.icons)"
        }
        Write-Host "Screen $profileName $header effects=$effects icons=0"
        Point-At 505 425
        Measure-Transition 'hover' ''
        Point-At 505 425
        Measure-Transition 'split' '^+s'
        Save-Frame "51-$profileName-two" 2
        Measure-Transition 'close' '^+w'
        Save-Frame "51-$profileName-one" 1
        Select-MotionStart
        Measure-Transition 'enter' '{ENTER}'
        Assert-Folder (Join-Path $folder 'focus-a')
        Open-TestFolder $deep
        Measure-Transition 'up7' '{BACKSPACE 7}'
        Assert-Folder $folder
        Assert-Names @('focus-a')
        foreach ($mode in '3','2','1') {
            Measure-Transition "mode-$mode" "^$mode"
            $frame = Trace-Since 0 | Where-Object key -eq '0' | Select-Object -Last 1
            if ([int]$frame.view -ne ([int]$mode-1)) { throw "Ctrl+$mode did not change the view" }
            Assert-Names @('focus-a')
        }
        Measure-Transition 'refresh' '{F5}'
        Assert-Names @('focus-a')
        Measure-Transition 'interrupt' '^3'
        Assert-Names @('focus-b')
        Send-Key '^1'
        if (!$effects -and (Trace-Since 0 | Where-Object { $_.morph -eq '1' -or $_.glide -eq '1' -or $_.reflow -eq '1' })) {
            throw 'Unexpected motion with effects disabled'
        }
        Assert-Idle "Screen $profileName"
        if ($profileName -eq 'base') {
            . (Join-Path $PSScriptRoot 'review-selection.ps1')
        } elseif ($profileName -eq 'off') {
            . (Join-Path $PSScriptRoot 'review-status.ps1')
        }
    } catch {
        try { Save-Window "failure-$profileName" } catch { }
        throw
    } finally {
        if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
        $app.Dispose()
    }
}

foreach ($profileName in 'base','trial','off') {
    try { Test-MotionProfile $profileName }
    catch { Record-CheckFailure "$profileName session: $($_.Exception.Message) at $($_.ScriptStackTrace)" }
}
