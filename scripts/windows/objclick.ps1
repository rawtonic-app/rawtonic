<#
Object click (SAM) beside an eight-photo export, for the Windows QA build (G74
OBJW1Q): starts the export, clicks an object ClickDelaySec later through the QA
channel (`ai.object_click`, src/qa/qaControl.ts), and writes markers, the app
log's memory lines, a memory CSV every 0.5 s and the export JPEGs' SHA-256.
It measures, it does not judge: the numbers go into the report by hand.

Run it on the machine itself (the channel listens on 127.0.0.1 only), in
Windows PowerShell 5.1, from the folder of rawtonic-app.exe and the helpers.

State it expects (UI language English: the notice probe reads its English text) (the same as before a Subject click run; this script does not
open sessions or photos itself):
  - the QA app is running with RAWTONIC_QA_PORT set (default 7991),
  - a session with the eight scratch photos is open, the test photo is open in
    Develop and rendered,
  - the eight photos are the selection the Export photos button exports
    (-SelectAll sends Ctrl+A first; the script checks library.multiSelectedPaths).

  . .\qa_control.ps1
  .\objclick.ps1 -Name obj-paired1 -OutDir C:\Users\rawtonic\rawtonic-scratch\<task>\obj-paired1 `
      -ExportDir <a new, empty folder the export writes into (Export panel: choose it as destination)> -Identifier <the build's identifier>
  .\objclick.ps1 -Name obj-solo1 -Solo -OutDir ...          # click only, no export
  .\objclick.ps1 -Name obj-box1 -Gesture box -X 0.3 -Y 0.3 -X2 0.7 -Y2 0.7 ...
  .\objclick.ps1 -Name export1 -ExportOnly ...                # export alone, the control run
  -SettleExport waits up to 30 s with the export dialog open until free RAM stays
  at -SettleFreeGiB (default 6.15) for three readings, so runs start alike.

-X/-Y (and -X2/-Y2 for a box) are shares 0 to 1 of the photo as shown. Put them
on the photo's subject; the default is its centre. Exit 0 = measured; 1 = the
run could not be measured (the reason is in summary.txt); 2 = stopped below the
free-RAM floor (the app is closed then).
#>
param(
    [int]$Port = 7991,
    [Parameter(Mandatory = $true)][string]$Name,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [ValidateSet('point', 'box')][string]$Gesture = 'point',
    [double]$X = 0.5,
    [double]$Y = 0.5,
    [double]$X2 = 0.7,
    [double]$Y2 = 0.7,
    [double]$ClickDelaySec = 3,
    [int]$Photos = 8,
    [switch]$Solo,
    [switch]$ExportOnly,
    [switch]$SettleExport,
    [double]$SettleFreeGiB = 6.15,
    [switch]$SelectAll,
    [string]$ExportDir = '',
    [string]$Identifier = '',
    [string]$LogFile = '',
    [double]$FloorGiB = 1.5,
    [int]$TimeoutSec = 600
)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $here 'qa_control.ps1')

New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$prefix = Join-Path $OutDir $Name
$markers = "$prefix-markers.txt"
$memCsv = "$prefix-memory.csv"
$summary = "$prefix-summary.txt"
if ((Test-Path $markers) -or (Test-Path $memCsv) -or (Test-Path $summary)) { throw "$Name already has results in $OutDir; pick a new -Name" }

function Now { (Get-Date).ToString('yyyy-MM-ddTHH:mm:ss.fff') }
function Epoch { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() }
function Mark([string]$What) { $line = "$(Now) $(Epoch) $What"; $line | Add-Content $markers; Write-Host $line }
$report = New-Object System.Collections.ArrayList
function Note([string]$Line) { [void]$report.Add($Line); Write-Host $Line }
function Fail([string]$Why, [int]$Code = 1) {
    Note "NOT MEASURED: $Why"
    $report | Set-Content $summary
    exit $Code
}

# The app log: the build's identifier names its folder (QA-BUILD.txt carries it).
if (-not $LogFile) {
    if (-not $Identifier) {
        $info = Join-Path $here 'QA-BUILD.txt'
        if (Test-Path $info) {
            $hit = Select-String -Path $info -Pattern '^identifier (\S+)' | Select-Object -First 1
            if ($hit) { $Identifier = $hit.Matches[0].Groups[1].Value }
        }
    }
    $roots = @()
    if ($Identifier) { $roots += (Join-Path $env:LOCALAPPDATA "$Identifier\logs") }
    else { $roots += Get-ChildItem $env:LOCALAPPDATA -Directory -Filter 'cc.rawtonic.qa*' -ErrorAction SilentlyContinue | ForEach-Object { Join-Path $_.FullName 'logs' } }
    $newest = $roots | Where-Object { Test-Path $_ } | ForEach-Object { Get-ChildItem $_ -Filter '*.log' } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $newest) { Fail "no app log found under $($roots -join ', '); pass -LogFile or -Identifier" }
    $LogFile = $newest.FullName
}
function Log-Size { (Get-Item $LogFile).Length }
function Log-Since([long]$Offset) {
    $stream = [IO.File]::Open($LogFile, 'Open', 'Read', 'ReadWrite')
    try {
        [void]$stream.Seek($Offset, 'Begin')
        $reader = New-Object IO.StreamReader($stream, [Text.Encoding]::UTF8)
        $reader.ReadToEnd() -split "`r?`n"
    } finally { $stream.Dispose() }
}

Wait-Qa $Port 30
# The app that serves this QA port, by its PID: an installed Rawtonic runs under the same exe name and is never touched.
$appPid = (Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort $Port -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1).OwningProcess
$appProc = if ($appPid) { Get-Process -Id $appPid -ErrorAction SilentlyContinue }
$appExe = Join-Path $here 'rawtonic-app.exe'
if ($appProc -and $appProc.Path -ne $appExe) { Fail "the process on QA port $Port is $($appProc.Path), not $appExe; run this script from the folder of the QA app" }
if (-not $appPid) { Fail "no process listens on QA port $Port" }
$photo = Invoke-Qa state.get @{ path = 'editor.selectedImage.path' }
$ready = Invoke-Qa state.get @{ path = 'editor.selectedImage.isReady' }
if ($Solo -and $ExportOnly) { Fail '-Solo and -ExportOnly exclude each other' }
if (-not $photo -or $ready -ne $true) { Fail 'no photo is open and ready in Develop (editor.selectedImage)' }
if ($SelectAll -and -not $Solo) {
    Invoke-Qa ui.key @{ key = 'a'; code = 'KeyA'; modifiers = @('control') } | Out-Null
    Start-Sleep -Milliseconds 500
}
if (-not $Solo) {
    if (-not $ExportDir -or -not (Test-Path $ExportDir)) { Fail '-ExportDir must name an existing, empty folder the export writes into (a fresh one per run)' }
    $old = @(Get-ChildItem $ExportDir -Recurse -Filter '*.jpg').Count
    if ($old -gt 0) { Fail "-ExportDir holds $old JPEGs already; use a fresh, empty folder so only this run's files are hashed" }
    $before = Invoke-Qa state.get @{ path = 'process.exportState.status' }
    if ($before -eq 'exporting') { Fail 'an export is still running; wait for it before measuring' }
    $selected = Invoke-Qa state.get @{ path = 'library.multiSelectedPaths'; max_array = 100 }
    $count = @($selected).Count
    if ($count -ne $Photos) { Fail "library.multiSelectedPaths holds $count photos, the export needs $Photos (select them, or -SelectAll)" }
}
Note "run $Name at $(Now): photo $photo, $(if ($Solo) { 'solo' } else { "$Photos-photo export" }), $Gesture at $X,$Y$(if ($Gesture -eq 'box') { " to $X2,$Y2" }), click $ClickDelaySec s after the export request"
Note "app log $LogFile"

# Memory every 0.5 s in a job of its own: a busy webview must not thin the series.
$stopFile = "$prefix-sampler.stop"
$floorFile = "$prefix-sampler.floor"
$floorKB = [int64]($FloorGiB * 1024 * 1024)
$sampler = Start-Job -ArgumentList $memCsv, $stopFile, $floorFile, $floorKB, $appPid -ScriptBlock {
    param($csv, $stop, $floorFlag, $floor, $appPid)
    'time,free_kb,private_bytes' | Set-Content $csv
    while (-not (Test-Path $stop)) {
        $free = (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory
        $private = (Get-Process -Id $appPid -ErrorAction SilentlyContinue | Measure-Object PrivateMemorySize64 -Sum).Sum
        '{0},{1},{2}' -f (Get-Date).ToString('HH:mm:ss.fff'), $free, [int64]$private | Add-Content $csv
        if ($free -lt $floor) { 'floor' | Set-Content $floorFlag; Stop-Process -Id $appPid -Force -ErrorAction SilentlyContinue }
        Start-Sleep -Milliseconds 500
    }
}
function Stop-Sampler {
    'stop' | Set-Content $stopFile
    Wait-Job $sampler -Timeout 10 | Out-Null
    Remove-Job $sampler -Force -ErrorAction SilentlyContinue
}

$logFrom = Log-Size
$exportStatus = $null
$exportSeconds = $null
$clickResult = $null
$clickedAt = $null
$noticeAt = $null
$noticeText = 'Not enough memory to select the object'
$floorHit = $false
$exportAskedAt = $null
# The status of an earlier export stays "success" until this one runs: only a finish after "exporting" counts.
$sawExporting = $false
try {
    if (-not $Solo) {
        Invoke-Qa ui.click @{ selector = '.studio-export-button' } | Out-Null
        Invoke-Qa ui.wait @{ selector = '.studio-export-submit'; timeout_ms = 10000 } | Out-Null
        if ($SettleExport) {
            $until = (Get-Date).AddSeconds(30)
            $stable = 0
            do {
                $free = (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory
                if ($free -ge [int64]($SettleFreeGiB * 1MB)) { $stable++ } else { $stable = 0 }
                if ($stable -ge 3 -or (Test-Path $floorFile)) { break }
                Start-Sleep -Seconds 1
            } until ((Get-Date) -ge $until)
            Mark "export-dialog settle free_kb=$free stable=$stable"
            if ($stable -lt 3 -and -not (Test-Path $floorFile)) {
                Fail "free RAM did not settle at $SettleFreeGiB GiB within 30 s (-SettleExport); not a settled run"
            }
        }
        if (Test-Path $floorFile) { throw 'RAM floor before export' }
        Mark 'export-request'
        $exportAskedAt = Get-Date
        Invoke-Qa ui.click @{ selector = '.studio-export-submit' } | Out-Null
    } else {
        Mark 'solo-start'
        $exportAskedAt = Get-Date
    }
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        if (Test-Path $floorFile) { $floorHit = $true; break }
        if (-not $ExportOnly -and -not $clickedAt -and ((Get-Date) - $exportAskedAt).TotalSeconds -ge $ClickDelaySec) {
            $clickArgs = @{ x = $X; y = $Y }
            if ($Gesture -eq 'box') { $clickArgs.x2 = $X2; $clickArgs.y2 = $Y2 }
            Mark "click ($Gesture $X,$Y)"
            $clickedAt = Get-Date
            Invoke-Qa ai.object_click $clickArgs | Out-Null
        }
        if ($clickedAt -and -not $clickResult) {
            try {
                $r = Invoke-Qa ai.object_click_result
                if ($r -and $r.status -ne 'running') { $clickResult = $r; Mark "object-click $($r.status)" }
            } catch { if ($_ -notmatch 'no webview reply') { throw } }
            if (-not $noticeAt) {
                try {
                    $text = Invoke-Qa ui.text @{ max = 30000 }
                    if ("$text" -like "*$noticeText*") { $noticeAt = Get-Date; Mark 'notice-shown (waiting for memory)' }
                } catch { if ($_ -notmatch 'no webview reply') { throw } }
            }
        }
        if (-not $Solo -and -not $exportStatus) {
            try {
                $s = Invoke-Qa state.get @{ path = 'process.exportState.status' }
                if ($s -eq 'exporting') { $sawExporting = $true }
                if ($sawExporting -and ($s -eq 'success' -or $s -eq 'error')) {
                    $exportStatus = $s
                    $exportSeconds = ((Get-Date) - $exportAskedAt).TotalSeconds
                    Mark "export $s"
                }
            } catch { if ($_ -notmatch 'no webview reply') { throw } }
        }
        if (($clickResult -or $ExportOnly) -and ($Solo -or $exportStatus)) { break }
        Start-Sleep -Milliseconds 500
    }
} catch {
    # The floor ends the app under the channel: its errors are then the floor's.
    if (-not (Test-Path $floorFile)) { throw }
} finally {
    Stop-Sampler
}
if ($floorHit -or (Test-Path $floorFile)) {
    Note "free RAM fell below $FloorGiB GiB: the app is closed"
    # (the sampler already ended the QA app by its PID, independent of the webview)
    Fail "stopped at the free-RAM floor of $FloorGiB GiB" 2
}

# The app log's lines of this run: asks, grants, waits, answers.
$pattern = 'object|Object|memory broker|Batch Export|starts alone|waits for|asks again|\[QA\]|Subject|PANIC|panicked'
$lines = @(Log-Since $logFrom) | Where-Object { $_ -match $pattern }
$lines | Set-Content "$prefix-applog.txt"
$grant = @($lines | Where-Object { $_ -match 'memory is free now after waiting|memory broker: AI object selection .* granted after' }) | Select-Object -First 1
$answer = @($lines | Where-Object { $_ -match 'AI object mask: .*total' }) | Select-Object -First 1
$again = @($lines | Where-Object { $_ -match 'asks again' }).Count
$panics = @($lines | Where-Object { $_ -match 'PANIC|panicked' }).Count

# Memory.
$rows = @(Import-Csv $memCsv)
$minFree = ($rows | ForEach-Object { [int64]$_.free_kb } | Measure-Object -Minimum).Minimum
$peak = ($rows | ForEach-Object { [int64]$_.private_bytes } | Measure-Object -Maximum).Maximum

Note ''
Note "== $Name =="
if ($ExportOnly) { Note 'object click: skipped (export-only control)' } elseif ($clickResult) {
    $elapsed = $clickResult.elapsed_ms
    $started = $clickResult.started_epoch_ms
    $afterRequest = if ($exportAskedAt) { [math]::Round(($clickedAt - $exportAskedAt).TotalSeconds, 1) } else { 'n/a' }
    Note "object click: $($clickResult.status) after $elapsed ms (click $afterRequest s after the export request; webview epoch $started)"
    if ($clickResult.error) { Note "  error: $($clickResult.error)" }
} else {
    Note 'object click: no result before the timeout'
}
Note "waiting-for-memory notice: $(if ($noticeAt) { "shown $([math]::Round(($noticeAt - $clickedAt).TotalSeconds, 1)) s after the click" } else { 'not seen (sampled every 0.5 s while the click ran; the probe reads the English notice, so the UI language must be English)' })"
Note "backend grant line: $(if ($grant) { $grant } else { 'none (it was granted at once, or the run never waited)' })"
Note "backend answer line: $(if ($answer) { $answer } else { 'none' })"
Note "asked again (caches let go while waiting): $again time(s)"
if (-not $Solo) {
    if ($exportStatus) {
        $secs = [math]::Round($exportSeconds, 1)
        Note ('export: {0} after {1} s (request to status; polled every 0.5 s)' -f $exportStatus, $secs)
    } else {
        Note 'export: no finish seen (the status never went through exporting to success or error)'
    }
}
$minGiB = [math]::Round($minFree / 1MB, 2)
$peakGiB = [math]::Round($peak / 1GB, 2)
Note ('free RAM minimum {0} GiB, app Private Bytes peak {1} GiB ({2} samples)' -f $minGiB, $peakGiB, $rows.Count)
Note "panic lines in this run's log: $panics"

# The export's JPEGs, per file name.
if (-not $Solo) {
    if ($ExportDir -and (Test-Path $ExportDir)) {
        $jpegs = @(Get-ChildItem $ExportDir -Recurse -Filter '*.jpg' | Sort-Object Name)
        $jpegs | ForEach-Object { '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name } | Set-Content "$prefix-jpeg-sha256.txt"
        Note "export JPEGs: $($jpegs.Count) hashed in $prefix-jpeg-sha256.txt, expected $Photos (the folder was empty before the run)"
    } else {
        Note 'export JPEGs: not hashed (-ExportDir missing)'
    }
}
Note "files: $prefix-markers.txt -memory.csv -applog.txt -jpeg-sha256.txt"
$report | Set-Content $summary
$ok = ($clickResult -or $ExportOnly) -and ($Solo -or ($exportStatus -eq 'success' -and @($jpegs).Count -eq $Photos))
exit $(if ($ok) { 0 } else { 1 })
