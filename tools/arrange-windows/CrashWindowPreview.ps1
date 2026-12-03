#requires -Version 5.1
$ErrorActionPreference = 'Stop'
$viewer = Join-Path (Join-Path $PSScriptRoot 'Viewer-33') 'aurora-viewer.exe'
if (-not (Test-Path -LiteralPath $viewer -PathType Leaf)) {
    Write-Host "The viewer executable is missing. Extract the complete portable ZIP, or run Build.cmd if you have the build kit."
    exit 1
}

$sessionId = [Guid]::NewGuid().ToString('D')
$root = Join-Path ([IO.Path]::GetTempPath()) "Aurora-Scene-Builder-Preview-$sessionId"
$session = Join-Path $root $sessionId
$process = $null
try {
    [void][IO.Directory]::CreateDirectory($session)
    $encoding = New-Object System.Text.UTF8Encoding($false)
    $record = [ordered]@{
        schema = 1
        pid = 0
        process_started = 0
        started_unix = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        version = 'Scene Builder 33 (preview)'
        profile = 'synthetic session'
        language = 'en'
        font = 'Inter'
        font_scale = 1.0
        theme = @{}
        log_path = 'preview.log'
        demo = $true
        crash_reports = 'Never'
    }
    [IO.File]::WriteAllText((Join-Path $session 'session.json'), ($record | ConvertTo-Json), $encoding)
    $trace = @(
        'Native exception 0xC00000FD'
        'Synthetic preview. Scroll, select, or copy the sample trace.'
        'Fault: preview_module+0x1200'
        'Native stack (modules):'
        foreach ($index in 0..47) {
            '{0:D2}: preview_module+0x{1:x}' -f $index, (0x1200 + 0x10 * $index)
        }
        'Modules:'
        'preview_module code=000000000000'
    )
    [IO.File]::WriteAllLines((Join-Path $session 'native.txt'), [string[]]$trace, $encoding)
    # This synthetic session has no Windows event-log evidence to collect.
    [IO.File]::WriteAllText((Join-Path $session 'os-gpu-events.status'), 'preview', $encoding)

    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = $viewer
    $start.WorkingDirectory = Split-Path -Parent $viewer
    $start.Arguments = '--crash-show ' + $sessionId + ' --title "Scene Builder 33 preview"'
    $start.UseShellExecute = $false
    $start.EnvironmentVariables['AURORA_DEMO'] = '1'
    $start.EnvironmentVariables['AURORA_DEMO_CRASH_DIR'] = $root
    $start.EnvironmentVariables['AURORA_DEMO_CRASH_SEND'] = 'never'
    foreach ($name in @('AURORA_DEMO_CRASH', 'AURORA_CRASH_CAPTURE', 'AURORA_CRASH_CAPTURE_EXIT')) {
        $start.EnvironmentVariables.Remove($name)
    }
    $process = [Diagnostics.Process]::Start($start)
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) { throw "Crash window preview exited with code $($process.ExitCode)." }
} finally {
    if ($null -ne $process) { $process.Dispose() }
    if ([IO.Directory]::Exists($root)) { [IO.Directory]::Delete($root, $true) }
}
