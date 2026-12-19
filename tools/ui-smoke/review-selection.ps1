# Dot-sourced by the maximized baseline profile, on disposable files only.
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $ProfileDirectory -ne 'Papka-Test' -or $profileName -ne 'base') {
    throw 'Selection tests require the hosted baseline profile'
}
function Assert-ExactPaths([string[]]$expected, [string]$case) {
    [Windows.Forms.Clipboard]::Clear()
    Send-Key '^c'
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        $actual = [Windows.Forms.Clipboard]::GetFileDropList()
        if (!$actual.Count) { Start-Sleep -Milliseconds 100 }
    } until ($actual.Count -or $watch.ElapsedMilliseconds -gt 6000)
    $remaining = [Collections.Generic.HashSet[string]]::new($expected,[StringComparer]::OrdinalIgnoreCase)
    foreach ($path in $actual) {
        if (!$remaining.Remove($path)) { throw "$case unexpected or duplicate path: $path" }
    }
    if ($remaining.Count -or $actual.Count -ne $expected.Count) {
        throw "$case expected $($expected.Count) paths; copied $($actual.Count), missing $($remaining.Count)"
    }
    Write-Host "Selection $case verified $($expected.Count) paths"
}

# The files are all shorter than MAX_PATH. Verify full paths, not counts,
# before and after crossing the previous storage boundary in both directions.
$boundary = [IO.Directory]::CreateDirectory((Join-Path $sample 'marks')).FullName
$created = 0
foreach ($n in 4095,4096,4097,10000) {
    $where = if ($n -eq 10000) { $large } else { $boundary }
    if ($n -lt 10000) {
        while ($created -lt $n) {
            $created++
            [IO.File]::WriteAllText((Join-Path $where ('item-{0:D5}.txt' -f $created)), '')
        }
    }
    $expected = [IO.Directory]::GetFiles($where)
    if ($expected.Count -ne $n) { throw "Invalid boundary fixture $n" }
    Open-TestFolder $where
    Send-Key '{F5}'
    Start-Sleep -Seconds 2
    Send-Key '^a'
    Assert-ExactPaths $expected "before $n"
    Send-Key '^+s'
    Send-Key '{END}'
    Save-Frame "52-two-$n" 2
    Send-Key '{TAB}'
    Assert-ExactPaths $expected "pane $n"
    Send-Key '{TAB}'
    Send-Key '^+w'
    Send-Key '^t'
    Send-Key '{END}'
    Send-Key '^w'
    Assert-ExactPaths $expected "tab $n"
    Open-TestFolder $deep
    Send-Key '%{LEFT}'
    Assert-Folder $where
    Assert-ExactPaths $expected "history $n"
    if ($n -eq 4097) {
        # Only remove the file this scenario created in its own profile.
        Send-Key '^t'
        Open-TestFolder $deep 1
        [IO.File]::Delete((Join-Path $boundary 'item-04097.txt'))
        Send-Key '^w'
        Assert-Folder $boundary
        $remaining = [IO.Directory]::GetFiles($boundary)
        if ($remaining.Count -ne 4096) { throw 'Boundary removal did not occur' }
        Assert-ExactPaths $remaining 'external removal'
    }
    # Ctrl+A establishes the first entry as both cursor and Shift anchor.
    Send-Key '+{DOWN}'
    $firstTwo = @($expected | Sort-Object | Select-Object -First 2)
    Assert-ExactPaths $firstTwo "Shift anchor $n"
}

# Same folder first. Three left and two right with a disjoint set of files.
$source = [IO.Directory]::CreateDirectory((Join-Path $sample 'Проект-А/РД')).FullName
$destination = [IO.Directory]::CreateDirectory((Join-Path $sample 'Проект-Б/РД')).FullName
$sourceFiles = @(1..5 | ForEach-Object { Join-Path $source "a-$_.txt" })
$targetFiles = @(1..2 | ForEach-Object { Join-Path $destination "b-$_.txt" })
foreach ($file in ($sourceFiles+$targetFiles)) { [IO.File]::WriteAllText($file,[IO.Path]::GetFileName($file)) }
function Assert-Disk([int]$copies) {
    $files = @($sourceFiles+$targetFiles)
    if ($copies) {
        $files += @(1..$copies | ForEach-Object { Join-Path $destination "a-$_.txt" })
    }
    $actual = [IO.Directory]::GetFiles($source) + [IO.Directory]::GetFiles($destination)
    if (Compare-Object $actual $files) { throw "Disk set mismatch after $copies copies" }
    foreach ($file in $files) {
        if ([IO.File]::ReadAllText($file) -ne [IO.Path]::GetFileName($file)) { throw 'Wrong file contents' }
    }
}
function Assert-Both([string]$case) {
    # Cancel need not activate the drag origin. Pick the left pane explicitly.
    Send-Key '^+{LEFT}'
    Assert-ExactPaths $sourceFiles[0..2] "$case left"
    Send-Key '{TAB}'
    Assert-ExactPaths $rightGroup "$case right"
}
function Test-RightMenu([string]$case) {
    Click-At 310 165 8
    Assert-MenuDepth 1
    Save-Window "53-$case"
    Send-Key '{ESC}'
    Assert-MenuDepth 0
    Assert-Both $case
}
Open-TestFolder $source
Send-Key '{HOME}'
Send-Key '+{DOWN}'
Send-Key '+{DOWN}'
Assert-ExactPaths $sourceFiles[0..2] 'left original'
Send-Key '^+s'
Send-Key '{END}'
Send-Key '+{UP}'
$rightGroup = $sourceFiles[3..4]
Assert-ExactPaths $rightGroup 'right same'
Save-Frame '53-same-before' 2
Test-RightMenu 'same'

# Address the active right pane only. The two saved tabs both have position
# zero, so verify the actual destination using its unique clipboard paths.
Send-Key '^l'
Send-Key '^a'
[Windows.Forms.Clipboard]::SetText($destination)
Send-Key '^v'
Send-Key '{ENTER}'
Start-Sleep -Seconds 1
Send-Key '^a'
$rightGroup = $targetFiles
Assert-ExactPaths $rightGroup 'right different'
Test-RightMenu 'different'
Assert-Disk 0

# Stay on the two list panes: send two move events over the target because
# the first activates the drag. Inspect all three ghosts before release.
foreach ($gesture in 'right-cancel','modifiers','right-copy') {
    $button = if ($gesture -eq 'modifiers') { 2 } else { 8 }
    Point-At 310 165
    try {
        Mouse-Event $button
        Start-Sleep -Milliseconds 100
        Point-At 345 165
        Point-At 710 355
        Point-At 720 355
        if ($button -eq 2) {
            foreach ($modifier in 17,16) {
                try {
                    [PapkaWindow]::keybd_event($modifier,0,0,[UIntPtr]::Zero)
                    Point-At (720+$modifier) 360
                    Save-Window "54-modifier-$modifier"
                } finally { [PapkaWindow]::keybd_event($modifier,0,2,[UIntPtr]::Zero) }
            }
        } else { Save-Window "54-$gesture" }
        if ($gesture -ne 'right-copy') { Send-Key '{ESC}' }
        Assert-Focus
    } finally { Mouse-Event ($button*2) }
    Start-Sleep -Milliseconds 500
    if ($gesture -ne 'right-copy') {
        Assert-Disk 0
        Assert-Both $gesture
    }
}
Assert-MenuDepth 1
Save-Window '54-copy-menu'
Send-Key '{HOME}'
Send-Key '{ENTER}'
Start-Sleep -Seconds 2
Assert-Disk 3
Write-Host 'Selection: right-button copy preserved all sources and copied exactly three verified files'

# Right-click an unmarked source; it must become the only clipboard path.
Send-Key '^+{RIGHT}'
Click-At 310 238 8
Assert-MenuDepth 1
Send-Key '{ESC}'
Assert-ExactPaths @($sourceFiles[4]) 'outside the group'
Assert-Disk 3
