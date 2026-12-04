#Requires -Version 5.1
[CmdletBinding()]
param([switch]$Test, [string]$RustBin, [switch]$Release, [string]$WorkRoot)

$ErrorActionPreference = 'Stop'
$sourceZip = Join-Path $PSScriptRoot 'Aurora-Scene-Builder-35-Source.zip'
$target = 'x86_64-pc-windows-msvc'

# Parse tool output without treating native stderr as a terminating PowerShell 5.1 error.
function Invoke-PlacerRustProbe([string]$Exe, [string[]]$ToolArgs) {
    $ErrorActionPreference = 'Continue'
    try {
        $output = @(& $Exe @ToolArgs 2>&1 | ForEach-Object { $_.ToString() })
        return @{ Code = $LASTEXITCODE; Text = ($output -join "`n") }
    } catch {
        return @{ Code = -1; Text = $_.Exception.Message }
    }
}

function Find-PlacerCargo([string]$Version, [string]$Target, [string]$RustBin) {
    $pin = "$Version-$Target"
    $bins = [Collections.Generic.List[string]]::new()
    $installed = [Collections.Generic.List[string]]::new()
    $managers = [Collections.Generic.List[string]]::new()
    $availableManagers = [Collections.Generic.List[string]]::new()
    $notes = [Collections.Generic.List[string]]::new()
    $tested = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)

    function Add-RustPath($List, [string]$Value) {
        if ([string]::IsNullOrWhiteSpace($Value)) { return }
        $Value = [Environment]::ExpandEnvironmentVariables($Value.Trim().Trim('"'))
        try {
            if ($Value -match '%[^%]+%' -or ![IO.Path]::IsPathRooted($Value)) { return }
            $Value = [IO.Path]::GetFullPath($Value)
        } catch { return }
        if ($List -notcontains $Value) { $List.Add($Value) }
    }
    function Select-RustBin([string]$Dir) {
        if (!$tested.Add($Dir)) { return }
        $cargo = [IO.Path]::Combine($Dir, 'cargo.exe')
        $rustc = [IO.Path]::Combine($Dir, 'rustc.exe')
        if (![IO.File]::Exists($cargo)) { return }
        if (![IO.File]::Exists($rustc)) {
            $notes.Add("$Dir - cargo.exe found without rustc.exe")
            return
        }
        $compiler = Invoke-PlacerRustProbe $rustc @('-vV')
        $release = [regex]::Match($compiler.Text, '(?m)^release:\s*([^\s]+)').Groups[1].Value
        $hostTriple = [regex]::Match($compiler.Text, '(?m)^host:\s*([^\s]+)').Groups[1].Value
        if ($compiler.Code -ne 0 -or $release -ne $Version -or $hostTriple -ne $Target) {
            $detail = if ($compiler.Code -eq 0 -and $release -and $hostTriple) { "rustc $release ($hostTriple)" } else { "rustc -vV failed (exit $($compiler.Code))" }
            $notes.Add("$Dir - $detail")
            return
        }
        $cargoVersion = Invoke-PlacerRustProbe $cargo @('--version')
        $found = [regex]::Match($cargoVersion.Text, '(?m)^cargo\s+([^\s]+)').Groups[1].Value
        if ($cargoVersion.Code -ne 0 -or $found -ne $Version) {
            $notes.Add("$Dir - Cargo version '$found' (exit $($cargoVersion.Code))")
            return
        }
        $env:PATH = $Dir + [IO.Path]::PathSeparator + $env:PATH
        $env:RUSTC = $rustc
        Write-Host "Using Cargo $Version and rustc $release ($hostTriple) from $Dir"
        return $cargo
    }
    if ($RustBin) {
        if (!(Test-Path -LiteralPath $RustBin -PathType Container)) { throw "The -RustBin directory does not exist: $RustBin" }
        Add-RustPath $bins (Convert-Path -LiteralPath $RustBin)
    }
    foreach ($name in 'CARGO_HOME','RUSTUP_HOME') {
        if (![Environment]::GetEnvironmentVariable($name, 'Process')) {
            foreach ($scope in 'User','Machine') {
                $value = [Environment]::GetEnvironmentVariable($name, $scope)
                if ($value) {
                    [Environment]::SetEnvironmentVariable($name,[Environment]::ExpandEnvironmentVariables($value),'Process')
                    break
                }
            }
        }
    }
    if ($env:CARGO_HOME) { Add-RustPath $bins ([IO.Path]::Combine($env:CARGO_HOME,'bin')) }
    foreach ($scope in 'Process','User','Machine') {
        $search = [Environment]::GetEnvironmentVariable('PATH', $scope)
        foreach ($entry in ($search -split [regex]::Escape([string][IO.Path]::PathSeparator))) { Add-RustPath $bins $entry }
    }
    if ($env:USERPROFILE) { Add-RustPath $bins ([IO.Path]::Combine($env:USERPROFILE,'.cargo/bin')) }

    $homes = [Collections.Generic.List[string]]::new()
    Add-RustPath $homes $env:RUSTUP_HOME
    if ($env:USERPROFILE) { Add-RustPath $homes ([IO.Path]::Combine($env:USERPROFILE,'.rustup')) }
    foreach ($dir in $bins) {
        if (![IO.Directory]::Exists($dir)) { continue }
        $manager = [IO.Path]::Combine($dir, 'rustup.exe')
        if ([IO.File]::Exists($manager)) {
            Add-RustPath $managers $manager
        } else {
            $match = Select-RustBin $dir
            if ($match) { return $match }
        }
    }
    foreach ($root in $homes) {
        $tools = [IO.Path]::Combine($root, 'toolchains')
        if (![IO.Directory]::Exists($tools)) { continue }
        Add-RustPath $installed (Join-Path $tools "$pin/bin")
        Add-RustPath $installed (Join-Path $tools "stable-$Target/bin")
        foreach ($dir in @(Get-ChildItem -LiteralPath $tools -Directory -ErrorAction SilentlyContinue)) {
            Add-RustPath $installed (Join-Path $dir.FullName 'bin')
        }
    }
    foreach ($dir in $installed) {
        $match = Select-RustBin $dir
        if ($match) { return $match }
    }
    function Resolve-ManagerTool([string]$Manager,[string]$ToolName) {
        $which = Invoke-PlacerRustProbe $Manager @('which','--toolchain',$ToolName,'cargo')
        if ($which.Code -eq 0) {
            foreach ($line in ($which.Text -split '\r?\n')) {
                $path = $line.Trim()
                if ([IO.File]::Exists($path) -and [IO.Path]::IsPathRooted($path)) {
                    $match = Select-RustBin ([IO.Path]::GetDirectoryName($path))
                    if ($match) { return $match }
                }
            }
        }
    }
    foreach ($manager in $managers) {
        $list = Invoke-PlacerRustProbe $manager @('toolchain','list')
        if ($list.Code -ne 0) { $notes.Add("$manager - toolchain list exited $($list.Code)"); continue }
        $availableManagers.Add($manager)
        foreach ($line in ($list.Text -split '\r?\n')) {
            if ($line -match '^([\w.+-]+)(?:\s+\(|\s*$)') {
                $match = Resolve-ManagerTool $manager $Matches[1]
                if ($match) { return $match }
            }
        }
    }
    if ($availableManagers.Count) {
        $manager = $availableManagers[0]
        Write-Host "Installing the pinned $pin toolchain with $manager"
        $result = Invoke-PlacerRustProbe $manager @('toolchain','install',$pin,'--profile','minimal','--no-self-update')
        if ($result.Text) { Write-Host $result.Text }
        if ($result.Code -ne 0) {
            $detail = if ($notes.Count) { "`n" + ($notes -join "`n") } else { '' }
            throw "rustup could not install $pin (exit $($result.Code)). See its output above.$detail"
        }
        $tested.Clear()
        $match = Resolve-ManagerTool $manager $pin
        if ($match) { return $match }
        $notes.Add("$manager - rustup installed $pin but its compiler and Cargo could not be verified")
    }
    $details = if ($notes.Count) { " Candidates:`n" + ($notes -join "`n") } else { '' }
    throw "Could not find matching Cargo and rustc for $pin. Use Build.cmd -RustBin `"C:\path\to\Rust\bin`" to select an existing toolchain bin or rustup directory.$details"
}


function Find-SourceRoot([string]$folder) {
    if (Test-Path -LiteralPath (Join-Path $folder 'Cargo.lock')) { return $folder }
    $matchesFound = @(Get-ChildItem -LiteralPath $folder -Directory | Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'Cargo.lock') })
    if ($matchesFound.Count -ne 1) { throw 'The source ZIP must contain one Aurora workspace with Cargo.lock.' }
    return $matchesFound[0].FullName
}

function Invoke-PlacerCargo([string]$Cargo, [string[]]$CargoArguments, [string]$Stage, [switch]$Metadata) {
    # Windows PowerShell 5.1 represents redirected native stderr as ErrorRecords.
    # Keep ordinary Cargo progress visible and use the process exit code.
    $ErrorActionPreference = 'Continue'
    $recent = [Collections.Generic.Queue[string]]::new()
    $first = [Collections.Generic.List[string]]::new()
    $detail = [Collections.Generic.List[string]]::new()
    $diagnostic = '^\s*(?:error(?:\[[^\]]+\])?\s*:|fatal error\b|thread\s.+panicked at)|\b(?:fatal error|error)\s+(?:FTK|LNK|MSB|C|RC|D)\d+\s*:|(?:lld-link|rust-lld|ld(?:\.exe)?)\s*:\s*(?:fatal )?error\s*:'
    $cause = '^\s*(?:--- stderr\s*$|thread\s.+panicked at)|\b(?:fatal error|error)\s+(?:FTK|LNK|MSB|C|RC|D)\d+\s*:'
    $nativeDiagnostic = $null
    $extraLines = 0
    $json = $null
    $global:LASTEXITCODE = $null
    & $Cargo @CargoArguments 2>&1 | ForEach-Object {
        $text = $_.ToString()
        if ($Metadata -and $_ -is [string] -and $text.TrimStart().StartsWith('{')) {
            $json = $text
        } else {
            Write-Host $text
            foreach ($line in ($text -split '\r?\n')) {
                $short = if ($line.Length -gt 600) { $line.Substring(0, 600) + ' ...' } else { $line }
                if (!$nativeDiagnostic -and $line -match '\b(?:fatal error|error)\s+(?:FTK|LNK|MSB|C|RC|D)\d+\s*:') {
                    $nativeDiagnostic = $short
                }
                if ($first.Count -eq 0 -and $line -match $diagnostic) {
                    $first.AddRange($recent.ToArray())
                    $first.Add($short)
                } elseif ($first.Count -gt 0 -and $first.Count -lt 14) {
                    $first.Add($short)
                } elseif ($first.Count -ge 14 -and $detail.Count -lt 8) {
                    if ($line -match $cause) { $extraLines = 4 }
                    if ($extraLines -gt 0) { $detail.Add($short); $extraLines-- }
                }
                if ($recent.Count -eq 4) { [void]$recent.Dequeue() }
                $recent.Enqueue($short)
            }
        }
    }
    $code = $LASTEXITCODE
    if ($null -eq $code -or $code -ne 0) {
        if ($nativeDiagnostic) { Write-Host "First native tool error: $nativeDiagnostic" }
        if ($first.Count) {
            Write-Host 'First Cargo diagnostic and context:'
            foreach ($line in $first) { Write-Host $line }
            if ($detail.Count) {
                Write-Host 'Additional compiler or build-script details:'
                foreach ($line in $detail) { Write-Host $line }
            }
        } elseif ($recent.Count) {
            Write-Host 'Last Cargo output:'
            foreach ($line in $recent) { Write-Host $line }
        }
        if ($null -eq $code) { throw "$Stage could not start Cargo." }
        $failure = [Exception]::new("$Stage failed (exit $code).")
        $failure.Data['CargoExitCode'] = $code
        throw $failure
    }
    if ($Metadata) { return $json }
}

function Build-PlacerViewer {
    if (![Environment]::Is64BitOperatingSystem) { throw 'The viewer requires a 64-bit Windows system.' }
    $archiveBuild = Test-Path -LiteralPath $sourceZip -PathType Leaf
    if ($archiveBuild) {
        $expected = ((Get-Content -LiteralPath "$sourceZip.sha256" -TotalCount 1).Trim() -split '\s+')[0]
        $hash = (Get-FileHash -LiteralPath $sourceZip -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($expected -ne $hash) { throw "Source SHA-256 mismatch. Expected $expected. Found $hash." }
        $key = $hash.Substring(0,16)
    } else {
        $root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
        if (!(Test-Path -LiteralPath (Join-Path $root 'ARRANGE_VERSION') -PathType Leaf) -or
            !(Test-Path -LiteralPath (Join-Path $root 'Cargo.lock') -PathType Leaf)) {
            throw 'Extract the entire Scene Builder 35 build kit, or run tools\arrange-windows\Build.cmd inside the Scene Builder 35 checkout.'
        }
        # Keep each checkout's native build outputs in its own short directory.
        $sha = [Security.Cryptography.SHA256]::Create()
        try {
            $digest = $sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($root.ToUpperInvariant()))
            $key = 'g' + [BitConverter]::ToString($digest).Replace('-','').Substring(0,15).ToLowerInvariant()
        } finally { $sha.Dispose() }
    }

    $cache = Join-Path $env:LOCALAPPDATA ('SceneBuilder35\' + $key)
    [IO.Directory]::CreateDirectory($cache) | Out-Null
    $lockPath = Join-Path $cache 'build.lock'
    try { $buildLock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None') }
    catch { throw "Cannot open $lockPath for exclusive use. Close another running build or check write access." }
    try {
        if ($archiveBuild) {
            $unpacked = Join-Path $cache 'source'
            $stamp = Join-Path $unpacked '.placer-source-sha256'
            if (!(Test-Path -LiteralPath $unpacked)) {
                $temp = Join-Path $cache ('extract-' + [Guid]::NewGuid().ToString('N'))
                [IO.Directory]::CreateDirectory($temp) | Out-Null
                try {
                    Add-Type -AssemblyName System.IO.Compression.FileSystem
                    [IO.Compression.ZipFile]::ExtractToDirectory($sourceZip, $temp)
                    [void](Find-SourceRoot $temp)
                    [IO.File]::WriteAllText((Join-Path $temp '.placer-source-sha256'), $hash)
                    [IO.Directory]::Move($temp, $unpacked)
                } finally {
                    if ([IO.Directory]::Exists($temp)) { [IO.Directory]::Delete($temp, $true) }
                }
            }
            if (!(Test-Path -LiteralPath $stamp) -or ([IO.File]::ReadAllText($stamp)).Trim() -ne $hash) {
                throw "Source identity mismatch at $unpacked. Move that directory aside and retry."
            }
            $root = Find-SourceRoot $unpacked
        }
        $tag = ([IO.File]::ReadAllText((Join-Path $root 'ARRANGE_VERSION'))).Trim()
        if ($tag -cne 'v0.9.14+geed10a210.scene-builder.35') { throw "Expected Scene Builder 35 source. Found version '$tag' in $root." }
        $toolchainText = [IO.File]::ReadAllText((Join-Path $root 'rust-toolchain.toml'))
        if ($toolchainText -notmatch '(?m)^\s*channel\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"') { throw 'The pinned Rust compiler version is missing.' }
        $version = $Matches[1]
        $packageFolder = if ($Release) { 'Viewer-35-Release' } else { 'Viewer-35' }
        $profileFolder = if ($Release) { 'release' } else { 'debug' }
        $out = Join-Path $PSScriptRoot $packageFolder
        $running = Get-Process -Name 'aurora-viewer' -ErrorAction SilentlyContinue | Where-Object {
            try { $_.Path -eq (Join-Path $out 'aurora-viewer.exe') } catch { $false }
        }
        if ($running) { throw 'Close this copy of the viewer before rebuilding it.' }

        if ($archiveBuild) { $env:GIT_CEILING_DIRECTORIES = $cache }
        $env:AURORA_VERSION_TAG = $tag
        $env:CARGO_TARGET_DIR = Join-Path $cache 'target'
        Remove-Item Env:AURORA_UPDATE_TEST_VERSION -ErrorAction SilentlyContinue
        # CMake creates a nested Visual Studio scratch project here. A workspace-
        # relative build directory exceeded FileTracker's path limit on Windows.
        if (!$WorkRoot) { $WorkRoot = Join-Path $env:LOCALAPPDATA 'A35' }
        $workPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($WorkRoot)
        $env:CARGO_BUILD_BUILD_DIR = Join-Path $workPath ('35' + $key.Substring(0,14))
        [IO.Directory]::CreateDirectory($env:CARGO_BUILD_BUILD_DIR) | Out-Null
        Write-Host "Cargo intermediates: $env:CARGO_BUILD_BUILD_DIR"
        Push-Location -LiteralPath $root
        try {
            $cargo = Find-PlacerCargo -Version $version -Target $target -RustBin $RustBin
            Write-Host "Using Cargo: $cargo"
            Write-Host "Using rustc: $env:RUSTC"
            Write-Host "Building $tag for $target from $root"
            if ($env:VSCMD_ARG_TGT_ARCH -in @('x64', 'amd64')) {
                Write-Host 'Using the current x64 Visual Studio environment.'
            } else {
                Write-Host 'Using standard Cargo discovery for Visual Studio and the Windows SDK.'
            }
            $features = @()
            if ($Release -or (Get-Command cmake.exe -ErrorAction SilentlyContinue)) {
                $features = @('--features', 'xr-static-loader')
            }
            $metaOutput = Invoke-PlacerCargo $cargo @('metadata', '--locked', '--no-deps', '--format-version', '1') 'Cargo metadata' -Metadata
            $meta = ($metaOutput | ConvertFrom-Json)
            $builtExe = Join-Path $meta.target_directory "$target\$profileFolder\aurora-viewer.exe"
            Write-Host "Cargo profile output: $builtExe"
            $buildArgs = @('build', '--locked', '--target', $target, '-p', 'aurora-viewer') + $features
            if ($Release) { $buildArgs += '--release' }
            Invoke-PlacerCargo $cargo $buildArgs 'Viewer compilation'
            # Check the startup stack reserve from the validated Windows build.
            $peReader = New-Object System.IO.BinaryReader([IO.File]::OpenRead($builtExe))
            try {
                $peReader.BaseStream.Position = 0x3c
                $peOffset = $peReader.ReadInt32()
                $peReader.BaseStream.Position = $peOffset
                if ($peReader.ReadUInt32() -ne 0x4550 -or $peReader.ReadUInt16() -ne 0x8664) { throw 'Expected a Windows x64 executable.' }
                $peReader.BaseStream.Position = $peOffset + 24
                if ($peReader.ReadUInt16() -ne 0x20b) { throw 'Expected an x64 PE32+ optional header.' }
                $peReader.BaseStream.Position = $peOffset + 24 + 72
                if ($peReader.ReadUInt64() -lt 16777216) { throw 'The executable requires a 16 MiB stack reserve.' }
            } finally { $peReader.Dispose() }
            if ($Test) {
                if (!$env:RUST_MIN_STACK) { $env:RUST_MIN_STACK = '16777216' }
                $filters = @('--', '--test-threads=1', 'scene_builder_', 'arrange_', 'build::object_placer', 'build::object_info', 'build::local_draft', 'build::draft_parcels', 'scene::arrange_preview', 'build::placement_', 'placement_group_', 'build::pack_edit', 'build::placer_', 'demo::placer::', 'placer_')
                $testArgs = @('test', '--locked', '--target', $target, '--workspace', '--bin', 'aurora-viewer') + $features + $filters
                Invoke-PlacerCargo $cargo $testArgs 'Scene Builder and workshop regression tests'
                $libraryArgs = @('test', '--locked', '--target', $target, '--workspace', '--lib') + $features
                Invoke-PlacerCargo $cargo $libraryArgs 'Workspace library regression tests'
                $catalogArgs = @('test', '--locked', '--target', $target, '--workspace', '--test', 'catalogs') + $features
                Invoke-PlacerCargo $cargo $catalogArgs 'Translation catalogue regression tests'
            }
            & (Join-Path $root 'scripts\package.ps1') -Exe $builtExe -Out $out -Source $root
            $packagedExe = Join-Path $out 'aurora-viewer.exe'
            & (Join-Path $root 'scripts/verify-version.ps1') -Exe $packagedExe -Tag $env:AURORA_VERSION_TAG
            if ([Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT) {
                $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($packagedExe)
                $fileVersion = $info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart, $info.FilePrivatePart -join '.'
                $productVersion = $info.ProductMajorPart, $info.ProductMinorPart, $info.ProductBuildPart, $info.ProductPrivatePart -join '.'
                if ($fileVersion -ne '0.9.14.35' -or $productVersion -ne '0.9.14.35') {
                    throw "Expected Windows revision 0.9.14.35. Found file $fileVersion and product $productVersion."
                }
            }
            if ($archiveBuild) {
                [IO.File]::WriteAllText((Join-Path $out 'source-sha256.txt'), "$hash  Aurora-Scene-Builder-35-Source.zip`r`n")
            }
        } finally { Pop-Location }
        if ($Release) {
            Write-Host "Ready. Launch $(Join-Path $out 'aurora-viewer.exe')."
        } else {
            Write-Host "Ready. Double-click Run.cmd or launch $(Join-Path $out 'aurora-viewer.exe')."
        }
    } finally { $buildLock.Dispose() }
}

$transcribing = $false
try {
    $logs = Join-Path $PSScriptRoot 'build-logs'
    [void][IO.Directory]::CreateDirectory($logs)
    $log = Join-Path $logs ("Build-{0}-{1}.log" -f (Get-Date -Format 'yyyyMMdd-HHmmss-fff'), $PID)
    Start-Transcript -LiteralPath $log -ErrorAction Stop | Out-Null
    $transcribing = $true
    Write-Host "Build log: $log"
} catch {
    Write-Warning "Could not start the build log: $($_.Exception.Message)"
}
$exitCode = 0
try {
    Build-PlacerViewer
} catch {
    $exitCode = 1
    if ($_.Exception.Data.Contains('CargoExitCode')) { $exitCode = [int]$_.Exception.Data['CargoExitCode'] }
    Write-Host "Build failed: $($_.Exception.Message)"
} finally {
    if ($transcribing) {
        Write-Host "Build log: $log"
        Stop-Transcript -ErrorAction Continue | Out-Null
    }
}
if ($exitCode -ne 0) { exit $exitCode }
