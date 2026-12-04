# A bounded UI capture, using this run's unmodified Dev package and a temporary
# software Vulkan loader. The screenshot still requires visual inspection.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows' -or ![Environment]::Is64BitProcess) {
    throw 'This capture script is restricted to a disposable x64 GitHub-hosted Windows runner'
}
$output = Join-Path $env:GITHUB_WORKSPACE 'evidence/scene-builder'
$client = Join-Path $env:GITHUB_WORKSPACE 'scene-builder-client'
$root = Join-Path $env:RUNNER_TEMP "scene-builder-smoke-$env:GITHUB_RUN_ID-$env:GITHUB_RUN_ATTEMPT"
$install = Join-Path $root 'install'
$log = Join-Path $root 'logs/scene-builder-smoke.log'
$frame = Join-Path $output 'scene-builder.png'
$result = [ordered]@{
    status = 'failed'
    commit = $env:GITHUB_SHA
    fixture = 'AURORA_DEMO_PLACER=local'
    requested_frame = 320
    requested_size = '800,560'
    scope = 'Control layout screenshot; visual review required. No performance or interaction verdict.'
}
New-Item -ItemType Directory -Path $output -Force | Out-Null
function Read-SharedLog {
    if (!(Test-Path -LiteralPath $log -PathType Leaf)) { return '' }
    $stream = [IO.File]::Open($log, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try {
        $reader = [IO.StreamReader]::new($stream)
        try { return $reader.ReadToEnd() } finally { $reader.Dispose() }
    } finally { $stream.Dispose() }
}
$proc = $null
$driverRegistry = $null
$registeredDriver = $false
try {
    $identity = Get-Content -LiteralPath (Join-Path $client 'BUILD-INFO.txt') -Raw
    if ($identity -notmatch ('(?m)^Commit: ' + [regex]::Escape($env:GITHUB_SHA) + '\r?$')) {
        throw 'Downloaded package does not identify this workflow commit'
    }
    if (Test-Path -LiteralPath $root) { throw 'Smoke-test directory already exists' }
    New-Item -ItemType Directory -Path $install | Out-Null
    Copy-Item -Path (Join-Path $client '*') -Destination $install -Recurse
    $exe = Join-Path $install 'aurora-viewer.exe'
    $result.exe_sha256 = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($result.exe_sha256 -ne (Get-FileHash -LiteralPath (Join-Path $client 'aurora-viewer.exe') -Algorithm SHA256).Hash.ToLowerInvariant()) {
        throw 'Temporary executable differs from the downloaded package'
    }
    $bin = Join-Path $env:MESA_UCRT64 'bin'
    $driver = Join-Path $bin 'vulkan_lvp.dll'
    $loader = Join-Path $bin 'vulkan-1.dll'
    $manifest = Join-Path $env:MESA_UCRT64 'share/vulkan/icd.d/lvp_icd.x86_64.json'
    foreach ($path in $driver, $loader, $manifest) {
        if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing official Mesa runtime file: $path" }
    }
    $result.driver_sha256 = (Get-FileHash -LiteralPath $driver -Algorithm SHA256).Hash.ToLowerInvariant()
    $result.loader_sha256 = (Get-FileHash -LiteralPath $loader -Algorithm SHA256).Hash.ToLowerInvariant()
    Copy-Item -LiteralPath $manifest -Destination (Join-Path $output 'driver-manifest.json')
    $target = Join-Path $install 'vulkan-1.dll'
    if (Test-Path -LiteralPath $target) { throw 'Package already contains a Vulkan loader' }
    Copy-Item -LiteralPath $loader -Destination $target
    $env:PATH = "$bin;$env:PATH"
    $env:VK_DRIVER_FILES = $manifest
    $env:VK_LOADER_DEBUG = 'error,warn,driver'
    $env:AURORA_GPU = 'llvmpipe'
    # Elevated Windows processes ignore VK_DRIVER_FILES. Install the signed
    # package's software driver through the loader's documented discovery path:
    # https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderDriverInterface.md#driver-discovery-on-windows
    # This runner is disposable; remove only our new value in finally, preserving
    # any existing driver registration. The downloadable package stays untouched.
    $driverRegistry = [Microsoft.Win32.Registry]::LocalMachine.CreateSubKey('SOFTWARE\Khronos\Vulkan\Drivers')
    if ($driverRegistry.GetValueNames() -contains $manifest) { throw 'Mesa driver registration already exists; refusing to replace it' }
    $driverRegistry.SetValue($manifest, 0, [Microsoft.Win32.RegistryValueKind]::DWord)
    $registeredDriver = $true
    if ($driverRegistry.GetValueKind($manifest) -ne [Microsoft.Win32.RegistryValueKind]::DWord -or $driverRegistry.GetValue($manifest) -ne 0) {
        throw 'Software Vulkan driver registration did not persist correctly'
    }
    $result.driver_discovery = 'temporary-hosted-runner-registration'
    # This existing test-root contract isolates settings, logs and credentials.
    @{
        schema = 1
        feed = 'http://127.0.0.1:1/feed.json'
        public_key = '64b9f63e39ac482952f1ec5fb675b62b2331b272951e8292f5394dd84e099b7c'
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $root 'aurora-update-test.json') -Encoding utf8NoBOM
    $env:AURORA_UPDATE_TEST_ROOT = $root
    $env:AURORA_DEMO = '1'
    $env:AURORA_DEMO_PLACER = 'local'
    $env:AURORA_WINDOW_SIZE = '800,560'
    $env:AURORA_SHADOWS = '0'
    $env:AURORA_LOG_NAME = 'scene-builder-smoke'
    $env:AURORA_CAPTURE = $frame
    # app/bridge.rs seeds this fixture at frame 300; earlier captures miss it.
    $env:AURORA_CAPTURE_FRAMES = '320'
    $env:AURORA_CAPTURE_EXIT = '1'
    $env:RUST_LOG = 'info'
    $proc = Start-Process -FilePath $exe -ArgumentList '--title', '"Test Scene Builder [AUTOMATION - DO NOT TOUCH]"', '--language', 'en' -WorkingDirectory $install -PassThru -RedirectStandardOutput (Join-Path $output 'stdout.txt') -RedirectStandardError (Join-Path $output 'stderr.txt')
    $deadline = [DateTime]::UtcNow.AddMinutes(10)
    do {
        $exited = $proc.WaitForExit(1000)
        $runtimeLog = Read-SharedLog
        if ($runtimeLog -match 'Vulkan lists no graphics card after all retries|no native GPU adapter can present to the window') {
            throw 'No presentable software Vulkan adapter after Mesa registration; inspect the loader diagnostics'
        }
        if (!$exited -and [DateTime]::UtcNow -ge $deadline) { throw 'Timed out after 10 minutes waiting for Scene Builder frame 320' }
    } while (!$exited)
    $result.exit_code = $proc.ExitCode
    if ($proc.ExitCode -ne 0) { throw "Viewer exited with $($proc.ExitCode)" }
    $runtimeLog = Read-SharedLog
    if ($runtimeLog -notmatch 'GPU: ([^\r\n]+\(Vulkan, driver [^\r\n]+)') { throw 'Viewer did not identify its Vulkan adapter' }
    $result.adapter = $Matches[1].Trim()
    if ($result.adapter -notmatch 'llvmpipe|lavapipe') { throw 'Viewer did not use the requested software Vulkan adapter' }
    if ($runtimeLog -notmatch '\bframe 320 captured to ') { throw 'Viewer did not confirm the requested capture frame' }
    if ($runtimeLog -match 'wgpu error:|validation error|GPU device lost|panicked at') { throw "GPU or viewer error: $($Matches[0])" }
    if (!(Test-Path -LiteralPath $frame -PathType Leaf)) { throw 'Requested Scene Builder PNG is missing' }
    Add-Type -AssemblyName System.Drawing
    $png = [Drawing.Bitmap]::new($frame)
    try {
        $result.width = $png.Width
        $result.height = $png.Height
        if ($png.Width -lt 800 -or $png.Height -lt 560) { throw 'Captured window is smaller than the requested layout' }
    } finally { $png.Dispose() }
    $result.png_sha256 = (Get-FileHash -LiteralPath $frame -Algorithm SHA256).Hash.ToLowerInvariant()
    $result.status = 'captured-awaiting-visual-review'
} catch {
    $result.detail = $_.Exception.Message
} finally {
    if ($null -ne $proc) {
        try {
            if (!$proc.HasExited) { $proc.Kill($true); [void]$proc.WaitForExit(10000) }
        } catch {
            $result.status = 'failed'
            $result.process_cleanup_error = $_.Exception.Message
        } finally { $proc.Dispose() }
    }
    if ($null -ne $driverRegistry) {
        try {
            if ($registeredDriver) { $driverRegistry.DeleteValue($manifest, $false) }
        } catch {
            $result.status = 'failed'
            $result.cleanup_error = $_.Exception.Message
        } finally { $driverRegistry.Dispose() }
    }
    if (Test-Path -LiteralPath $log) { Copy-Item -LiteralPath $log -Destination (Join-Path $output 'viewer.log') }
    $result | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $output 'result.json') -Encoding utf8NoBOM
    Get-Content -LiteralPath (Join-Path $output 'result.json')
    "Scene Builder layout capture: **$($result.status)**. Software Vulkan; screenshot requires visual review." >> $env:GITHUB_STEP_SUMMARY
}
if ($result.status -ne 'captured-awaiting-visual-review') { exit 1 }
