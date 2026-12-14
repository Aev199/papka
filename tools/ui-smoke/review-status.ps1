# Maximize before coordinate-driven actions. During resize, trust only the
# status bar's own prepaint measurement, not the width passed to MoveWindow.
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $ProfileDirectory -ne 'Papka-Test' -or $profileName -ne 'off') {
    throw 'Status checks require the hosted test desktop'
}

function Use-LabelFilter([string]$text) {
    Send-Key '^k'
    [Windows.Forms.Clipboard]::SetText($text)
    Send-Key '^v'
    Send-Key '{ENTER}'
}
function Save-StatusWidths([string]$theme) {
    [void][PapkaWindow]::ShowWindow($window,9)
    Start-Sleep -Milliseconds 700
    $display = [Windows.Forms.Screen]::PrimaryScreen.Bounds.Width
    foreach ($desired in 640,804,1200) {
        $requested = $desired + 220
        for ($attempt = 0; $attempt -lt 3; $attempt++) {
            Assert-Focus
            if (![PapkaWindow]::MoveWindow($window,0,0,$requested,680,$true)) { throw 'Status: resize failed' }
            Start-Sleep -Milliseconds 900
            $render = Trace-Since 0 | Where-Object key -eq '0' | Select-Object -Last 1
            $measured = [int]$render.status_width
            if ($measured -lt 300) { throw "Missing status width: $measured" }
            if ($measured -eq $desired -or $attempt -eq 2) { break }
            $requested = [Math]::Clamp(($requested+$desired-$measured),600,1600)
        }
        Write-Host "Status $theme logical px: wanted=$desired observed=$measured window-request=$requested"
        if ($measured -ne $desired) { Write-Warning "Cannot claim $desired status pixels on this host" }
        Assert-Names $names[0..1]
        Save-Window "55-$theme-$measured"
        # Ctrl+C above creates a three-second notification. Keep the same
        # selection when it disappears, so controls can be compared in place.
        Start-Sleep -Milliseconds 3300
        Save-Window "55-$theme-$measured-settled"
        if ($requested -gt $display) {
            if (![PapkaWindow]::MoveWindow($window,($display-$requested),0,$requested,680,$true)) {
                throw 'Status: cannot reveal right edge'
            }
            Start-Sleep -Milliseconds 700
            Save-Window "55-$theme-$measured-right"
        }
    }
    [void][PapkaWindow]::ShowWindow($window,3)
    Start-Sleep -Milliseconds 800
    Assert-Focus
}

$statusFolder = [IO.Directory]::CreateDirectory((Join-Path $sample 'status')).FullName
$names = @(('draft-a-' + ('long-'*16) + 'plan.dwg'), 'draft-b.dwg','extra.dwg','other.pdf','untagged.dwg')
foreach ($name in $names) { [IO.File]::WriteAllText((Join-Path $statusFolder $name),'') }
Open-TestFolder $statusFolder
Send-Key '{HOME}'
Send-Key '^i'
Assert-Names @($names[0])
Save-Window '55-long-name'
1..3 | ForEach-Object { Send-Key '+{DOWN}' }
Assert-Names $names[0..3]
Send-Key '%1'
Use-LabelFilter 'Показать только «В работе»'
Send-Key '^a'
Assert-Names $names[0..3]
# The type menu's first row is Drawings, the last row clears a chosen type.
Click-At 264 704
Assert-MenuDepth 1
Send-Key '{HOME}'
Send-Key '{ENTER}'
Send-Key '^a'
Assert-Names $names[0..2]
Send-Key 'd'
Send-Key 'raft'
Send-Key '{DOWN}'
Send-Key '^a'
Assert-Names $names[0..1]
Save-StatusWidths 'dark'
Send-Key '^,'
Send-Key ' '
Send-Key '{ENTER}'
Start-Sleep -Seconds 2
Save-StatusWidths 'light'
Send-Key '{ESC}'
Send-Key '^a'
Assert-Names $names[0..2]
Click-At 264 704
Assert-MenuDepth 1
Send-Key '{END}'
Send-Key '{ENTER}'
Send-Key '^a'
Assert-Names $names[0..3]
Use-LabelFilter 'Показать все файлы, без отбора по метке'
Send-Key '^a'
Assert-Names $names
Write-Host 'Status: quick, type and label filters cleared individually'

# Same hosted 1024 × 768 desktop as the status checks above. Create a
# named extension filter, then verify actual clipboard targets and reset.
Click-At 264 704
Assert-MenuDepth 1
Send-Key '{END}'
Send-Key '{ENTER}'
Click-At 320 210
Send-Key 'Design'
Click-At 530 210
[Windows.Forms.Clipboard]::SetText('*.PDF, .p3d')
Send-Key '^v'
Save-Window '60-filter-draft'
Click-At 731 653
Start-Sleep -Seconds 1
Click-At 264 704
Assert-MenuDepth 1
Save-Window '61-filter-menu'
Send-Key '{END}'
Send-Key '{UP}'
Send-Key '{ENTER}'
Send-Key '^a'
Assert-Names @('other.pdf')
Save-Window '62-filter-result'
Click-At 264 704
Assert-MenuDepth 1
Send-Key '{END}'
Send-Key '{ENTER}'
Send-Key '^a'
Assert-Names $names
Write-Host 'Custom filter selected only other.pdf and End restored all files'
