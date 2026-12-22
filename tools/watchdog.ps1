param(
    [string]$Executable = 'C:\Saboteur\The Saboteur\Saboteur.exe',
    [string]$Arguments = '',
    [int]$AttachProcessId = 0,
    [string]$LogPath = '',
    [int]$StartupGraceSeconds = 120,
    [int]$HangThresholdSeconds = 20,
    [int]$PollSeconds = 2,
    [int]$HardTimeoutSeconds = 1200,
    [string]$PerfLog = 'C:\Saboteur\The Saboteur\SaboteurPerformance.log',
    [int]$ClockStallSeconds = 60,
    [string]$DumpDir = ''
)

$ErrorActionPreference = 'Stop'
if ($AttachProcessId -lt 0) { throw 'AttachProcessId must be zero or a positive PID.' }
if ($AttachProcessId -gt 0 -and $Arguments) { throw 'Arguments cannot be used with AttachProcessId.' }
if ($AttachProcessId -eq 0 -and -not (Test-Path -LiteralPath $Executable -PathType Leaf)) { throw "Game executable not found: $Executable" }
if ($StartupGraceSeconds -lt 0 -or $HangThresholdSeconds -lt 2 -or $PollSeconds -lt 1 -or $HardTimeoutSeconds -lt 1) {
    throw 'Timeouts must be nonnegative, with hang threshold >= 2 and poll interval >= 1.'
}
if (-not $LogPath) { $LogPath = Join-Path $PSScriptRoot '..\output\v1\watchdog\watchdog.log' }
$LogPath = [IO.Path]::GetFullPath($LogPath)
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $LogPath) | Out-Null

function Write-Watchdog([string]$Message) {
    $line = '{0:o} {1}' -f [DateTimeOffset]::Now, $Message
    Add-Content -LiteralPath $LogPath -Value $line -Encoding UTF8
    Write-Output $line
}

$start = Get-Date
if (-not $DumpDir) { $DumpDir = Join-Path (Split-Path -Parent $LogPath) 'dumps' }
$perfOffset = if (Test-Path -LiteralPath $PerfLog) { (Get-Item -LiteralPath $PerfLog).Length } else { 0 }
$clockStall = 0

# Returns 'stalled' once the game clock reads +0/s for ClockStallSeconds (probe samples every 5 s), else ''.
function Test-ClockStall {
    if (-not (Test-Path -LiteralPath $PerfLog)) { return '' }
    $len = (Get-Item -LiteralPath $PerfLog).Length
    if ($len -lt $script:perfOffset) { $script:perfOffset = 0 }
    $fs = [IO.File]::Open($PerfLog, 'Open', 'Read', 'ReadWrite')
    try { $fs.Seek($script:perfOffset, 'Begin') | Out-Null; $text = (New-Object IO.StreamReader($fs)).ReadToEnd(); $script:perfOffset = $fs.Position } finally { $fs.Dispose() }
    foreach ($l in ($text -split "`n")) {
        if ($l -match '^\[5s\].*msclock \+([0-9.eE+-]+)/s') {
            if ([double]$Matches[1] -lt 1.0) { $script:clockStall += 5 } else { $script:clockStall = 0 }
        }
    }
    if ($script:clockStall -ge $ClockStallSeconds) { return 'stalled' }
    return ''
}

function Save-Dump($proc) {
    try {
        New-Item -ItemType Directory -Force -Path $DumpDir | Out-Null
        $f = Join-Path $DumpDir ('Saboteur-frozen-{0:yyyyMMdd-HHmmss}.dmp' -f (Get-Date))
        & rundll32.exe comsvcs.dll, MiniDump $proc.Id $f full
        Start-Sleep -Seconds 8
        Write-Watchdog "DUMP $f"
    } catch { Write-Watchdog "DUMP failed: $_" }
}
if ($AttachProcessId -gt 0) {
    $process = Get-Process -Id $AttachProcessId -ErrorAction Stop
    $processPath = $process.Path
    $hash = if ($processPath -and (Test-Path -LiteralPath $processPath -PathType Leaf)) {
        (Get-FileHash -LiteralPath $processPath -Algorithm SHA256).Hash.ToLowerInvariant()
    } else { 'unavailable' }
    Write-Watchdog "ATTACH pid=$($process.Id) exe='$processPath' sha256=$hash startup_grace_s=$StartupGraceSeconds hang_s=$HangThresholdSeconds hard_timeout_s=$HardTimeoutSeconds"
} else {
    $hash = (Get-FileHash -LiteralPath $Executable -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($Arguments) {
        $process = Start-Process -FilePath $Executable -ArgumentList $Arguments -WorkingDirectory (Split-Path -Parent $Executable) -PassThru
    } else {
        $process = Start-Process -FilePath $Executable -WorkingDirectory (Split-Path -Parent $Executable) -PassThru
    }
    Write-Watchdog "START pid=$($process.Id) exe='$Executable' sha256=$hash startup_grace_s=$StartupGraceSeconds hang_s=$HangThresholdSeconds hard_timeout_s=$HardTimeoutSeconds"
}
$pidValue = $process.Id
$runTimer = [Diagnostics.Stopwatch]::StartNew()
$unresponsiveSince = $null
$result = 'exited'

try {
    while ($true) {
        Start-Sleep -Seconds $PollSeconds
        $process.Refresh()
        if ($process.HasExited) {
            Write-Watchdog "EXIT pid=$pidValue code=$($process.ExitCode) elapsed_s=$([int]((Get-Date)-$start).TotalSeconds)"
            break
        }

        if ($runTimer.Elapsed.TotalSeconds -ge $HardTimeoutSeconds) {
            $result = 'hard-timeout'
            Write-Watchdog "KILL pid=$pidValue reason=hard-timeout elapsed_s=$([int]$runTimer.Elapsed.TotalSeconds)"
            & taskkill.exe /PID $pidValue /T /F | Out-Null
            break
        }

        if ($runTimer.Elapsed.TotalSeconds -ge 15 -and (Test-ClockStall) -eq 'stalled') {
            $result = 'clock-stalled'
            Write-Watchdog "FROZEN pid=$pidValue reason=game-clock-stalled stall_s=$clockStall (window responding=$($process.Responding))"
            Save-Dump $process
            Write-Watchdog "KILL pid=$pidValue reason=clock-stalled"
            & taskkill.exe /PID $pidValue /T /F | Out-Null
            break
        }
        if ($runTimer.Elapsed.TotalSeconds -lt $StartupGraceSeconds) { continue }
        $process.Refresh()
        $responsive = $process.MainWindowHandle -ne [IntPtr]::Zero -and $process.Responding
        if ($responsive) {
            $unresponsiveSince = $null
            continue
        }
        if ($null -eq $unresponsiveSince) {
            $unresponsiveSince = [Diagnostics.Stopwatch]::StartNew()
            Write-Watchdog "UNRESPONSIVE pid=$pidValue hwnd=$($process.MainWindowHandle)"
        } elseif ($unresponsiveSince.Elapsed.TotalSeconds -ge $HangThresholdSeconds) {
            $result = 'unresponsive'
            Write-Watchdog "KILL pid=$pidValue reason=unresponsive duration_s=$([int]$unresponsiveSince.Elapsed.TotalSeconds)"
            & taskkill.exe /PID $pidValue /T /F | Out-Null
            break
        }
    }
} finally {
    Write-Watchdog "DONE pid=$pidValue result=$result log='$LogPath'"
}
