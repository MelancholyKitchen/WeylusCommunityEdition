#Requires -Version 5.1
[CmdletBinding()]
param(
    [switch]$Release,
    [string]$FfmpegDir = "",
    [string]$OutDir = "",
    [string]$CargoTargetDir = "",
    [switch]$SkipNpmCi,
    [switch]$SkipCargoCheck,
    [switch]$SkipSmokeTest,
    [switch]$RunTests
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = "Stop"

# Pinned persistent GitHub release asset (the versioned URL on gyan.dev now returns 404).
$FfmpegVersion = "8.0.1"
$FfmpegPackage = "ffmpeg-$FfmpegVersion-full_build-shared"
$FfmpegUrl = "https://github.com/GyanD/codexffmpeg/releases/download/$FfmpegVersion/$FfmpegPackage.zip"
$FfmpegSha256 = "e4a40b46e3a3f3e5f2ed28352bd1fd6c733ae3808a8743682ef7f0d4e20c7d51"

function Invoke-External {
    param(
        [string]$FilePath,
        [string[]]$Arguments,
        [string]$Description
    )
    & $FilePath @Arguments | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "$Description failed with exit code $LASTEXITCODE"
    }
}

function Get-ProcessEnv {
    param([string]$Name)
    return [Environment]::GetEnvironmentVariable($Name, "Process")
}

function Set-ProcessEnvPrepend {
    param([string]$Name, [string]$Value)
    $existing = Get-ProcessEnv $Name
    if ([string]::IsNullOrWhiteSpace($existing)) {
        [Environment]::SetEnvironmentVariable($Name, $Value, "Process")
    } else {
        [Environment]::SetEnvironmentVariable($Name, "$Value;$existing", "Process")
    }
}

function Get-VsWherePath {
    $programFilesX86 = Get-ProcessEnv "ProgramFiles(x86)"
    if ($programFilesX86) {
        $candidate = Join-Path $programFilesX86 "Microsoft Visual Studio\Installer\vswhere.exe"
        if (Test-Path -LiteralPath $candidate) {
            return $candidate
        }
    }
    $cmd = Get-Command vswhere.exe -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    throw "vswhere.exe was not found. Install Visual Studio Build Tools with the Desktop C++ workload and Windows SDK."
}

function Import-MsvcEnvironment {
    $vswhere = Get-VsWherePath
    $vsLines = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    $vsInstall = ($vsLines | Select-Object -First 1)
    if ($vsInstall) {
        $vsInstall = $vsInstall.ToString().Trim()
    }
    if (-not $vsInstall -or -not (Test-Path -LiteralPath $vsInstall)) {
        throw "No Visual Studio installation with the MSVC x64 C++ toolset was found."
    }

    $vcvars = Join-Path $vsInstall "VC\Auxiliary\Build\vcvars64.bat"
    if (-not (Test-Path -LiteralPath $vcvars)) {
        throw "vcvars64.bat was not found at $vcvars"
    }

    $batPath = Join-Path (Get-ProcessEnv "TEMP") ("weylus-vcvars-" + [guid]::NewGuid().ToString("N") + ".cmd")
    $batContent = @(
        "@echo off",
        "call `"$vcvars`" >nul",
        "if errorlevel 1 exit /b 1",
        "set"
    )
    Set-Content -LiteralPath $batPath -Value $batContent -Encoding Ascii
    try {
        $envLines = & cmd.exe /d /c $batPath
        if ($LASTEXITCODE -ne 0) {
            throw "vcvars64.bat failed with exit code $LASTEXITCODE"
        }
        foreach ($entry in $envLines) {
            $line = $entry.ToString()
            $separator = $line.IndexOf("=")
            if ($separator -gt 0) {
                $name = $line.Substring(0, $separator)
                $value = $line.Substring($separator + 1)
                [Environment]::SetEnvironmentVariable($name, $value, "Process")
            }
        }
    } finally {
        Remove-Item -LiteralPath $batPath -Force -ErrorAction SilentlyContinue
    }

    if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue)) {
        throw "MSVC cl.exe is still unavailable after importing vcvars64.bat."
    }
    Write-Output "MSVC environment: $vsInstall"
}

function Get-Sha256Hex {
    param([string]$Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Test-FfmpegLayout {
    param([string]$Root)
    if (-not (Test-Path -LiteralPath $Root)) {
        return $false
    }
    $requiredFiles = @(
        "include\libavcodec\avcodec.h",
        "lib\avcodec.lib",
        "lib\avdevice.lib",
        "lib\avfilter.lib",
        "lib\avformat.lib",
        "lib\avutil.lib",
        "lib\swresample.lib",
        "lib\swscale.lib"
    )
    foreach ($relative in $requiredFiles) {
        if (-not (Test-Path -LiteralPath (Join-Path $Root $relative))) {
            return $false
        }
    }
    $binDir = Join-Path $Root "bin"
    foreach ($prefix in @("avcodec-", "avdevice-", "avfilter-", "avformat-", "avutil-", "swresample-", "swscale-")) {
        if (-not (Get-ChildItem -LiteralPath $binDir -Filter "$prefix*.dll" -ErrorAction SilentlyContinue | Select-Object -First 1)) {
            return $false
        }
    }
    return $true
}

function Get-PrebuiltFfmpeg {
    param([string]$ExplicitDir)

    if (-not [string]::IsNullOrWhiteSpace($ExplicitDir)) {
        $resolved = (Resolve-Path -LiteralPath $ExplicitDir).Path
        if (-not (Test-FfmpegLayout $resolved)) {
            throw "-FfmpegDir '$resolved' does not contain a complete full_build-shared layout (include/lib/bin)."
        }
        return $resolved
    }

    $cacheRoot = Join-Path $RepoRoot "deps\dist_windows_prebuilt"
    $downloadDir = Join-Path $cacheRoot "downloads"
    $archivePath = Join-Path $downloadDir "$FfmpegPackage.zip"
    $extractedDir = Join-Path $cacheRoot $FfmpegPackage
    New-Item -ItemType Directory -Force -Path $downloadDir | Out-Null

    if (Test-FfmpegLayout $extractedDir) {
        Write-Host "Using cached FFmpeg: $extractedDir"
        return (Resolve-Path -LiteralPath $extractedDir).Path
    }
    if (Test-Path -LiteralPath $extractedDir) {
        throw "Incomplete FFmpeg cache at $extractedDir. Delete that directory and rerun the script."
    }

    $needDownload = $true
    if (Test-Path -LiteralPath $archivePath) {
        $existingHash = Get-Sha256Hex $archivePath
        if ($existingHash -eq $FfmpegSha256) {
            $needDownload = $false
        } else {
            Write-Warning "Cached archive hash mismatch; downloading a fresh copy."
            Remove-Item -LiteralPath $archivePath -Force
        }
    }

    if ($needDownload) {
        $partialPath = "$archivePath.partial-$PID"
        Write-Host "Downloading $FfmpegUrl"
        try {
            $curl = Get-Command curl.exe -ErrorAction SilentlyContinue
            if ($curl) {
                Invoke-External $curl.Source @("-fL", "--retry", "3", "--connect-timeout", "20", "-o", $partialPath, $FfmpegUrl) "FFmpeg download"
            } else {
                Invoke-WebRequest -UseBasicParsing -Uri $FfmpegUrl -OutFile $partialPath
            }
            $actualHash = Get-Sha256Hex $partialPath
            if ($actualHash -ne $FfmpegSha256) {
                throw "FFmpeg SHA256 mismatch: expected $FfmpegSha256, got $actualHash"
            }
            Move-Item -LiteralPath $partialPath -Destination $archivePath -Force
        } finally {
            Remove-Item -LiteralPath $partialPath -Force -ErrorAction SilentlyContinue
        }
    }

    $stagingDir = Join-Path $cacheRoot (".extract-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $stagingDir | Out-Null
    try {
        # Call Windows bsdtar explicitly so GNU tar earlier in PATH cannot reject ZIP files.
        $bsdtar = Join-Path (Get-ProcessEnv "SystemRoot") "System32\tar.exe"
        if (-not (Test-Path -LiteralPath $bsdtar)) {
            $bsdtarCmd = Get-Command tar.exe -ErrorAction SilentlyContinue
            if (-not $bsdtarCmd) {
                throw "tar.exe was not found; Windows 10/11 bsdtar is required to extract the ZIP archive."
            }
            $bsdtar = $bsdtarCmd.Source
        }
        Invoke-External $bsdtar @("-xf", $archivePath, "-C", $stagingDir) "FFmpeg extraction"
        $stagedRoot = Join-Path $stagingDir $FfmpegPackage
        if (-not (Test-FfmpegLayout $stagedRoot)) {
            throw "Extracted archive did not contain the expected $FfmpegPackage directory layout."
        }
        Move-Item -LiteralPath $stagedRoot -Destination $extractedDir
    } finally {
        Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
    }

    if (-not (Test-FfmpegLayout $extractedDir)) {
        throw "FFmpeg installation failed validation at $extractedDir"
    }
    return (Resolve-Path -LiteralPath $extractedDir).Path
}

function Invoke-SmokeChecks {
    param([string]$StagedExe, [string]$OriginalPath)

    # Prove the staged directory loads DLLs on its own without the FFmpeg cache on PATH.
    [Environment]::SetEnvironmentVariable("PATH", $OriginalPath, "Process")

    $versionOutput = & $StagedExe --version
    if ($LASTEXITCODE -ne 0 -or ($versionOutput -join "`n") -notmatch "(?i)weylus") {
        throw "Smoke check failed: '$StagedExe --version' exited with $LASTEXITCODE"
    }
    Write-Output "Smoke --version: $($versionOutput -join ' ')"

    $jsOutput = & $StagedExe --print-lib-js
    $jsText = $jsOutput -join "`n"
    if ($LASTEXITCODE -ne 0 -or $jsText.Length -lt 10000 -or -not $jsText.Contains("function run")) {
        throw "Smoke check failed: embedded lib.js is missing or incomplete."
    }
    Write-Output "Smoke --print-lib-js: embedded JS length = $($jsText.Length)"

    $stamp = [guid]::NewGuid().ToString("N")
    $stdoutFile = Join-Path (Get-ProcessEnv "TEMP") "weylus-smoke-$stamp.out.log"
    $stderrFile = Join-Path (Get-ProcessEnv "TEMP") "weylus-smoke-$stamp.err.log"
    $proc = $null
    try {
        $proc = Start-Process -FilePath $StagedExe -WorkingDirectory (Split-Path $StagedExe) -ArgumentList @(
            "--no-gui", "--bind-address", "127.0.0.1", "--web-port", "0"
        ) -RedirectStandardOutput $stdoutFile -RedirectStandardError $stderrFile -PassThru
        Start-Sleep -Seconds 3
        $proc.Refresh()
        if ($proc.HasExited) {
            $errText = Get-Content -LiteralPath $stderrFile -Raw -ErrorAction SilentlyContinue
            $outText = Get-Content -LiteralPath $stdoutFile -Raw -ErrorAction SilentlyContinue
            throw "Smoke --no-gui exited early (code $($proc.ExitCode)). stderr=$errText stdout=$outText"
        }
        Write-Output "Smoke --no-gui: server stayed running for 3 seconds (PID $($proc.Id))."
    } finally {
        if ($proc -ne $null) {
            $proc.Refresh()
            if (-not $proc.HasExited) {
                Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
                Wait-Process -Id $proc.Id -Timeout 10 -ErrorAction SilentlyContinue
            }
        }
        Remove-Item -LiteralPath $stdoutFile, $stderrFile -Force -ErrorAction SilentlyContinue
    }
}

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot
try {
    $originalPath = Get-ProcessEnv "PATH"
    Import-MsvcEnvironment

    $resolvedFfmpeg = Get-PrebuiltFfmpeg $FfmpegDir
    $ffmpegBin = Join-Path $resolvedFfmpeg "bin"
    Write-Output "FFmpeg directory: $resolvedFfmpeg"

    if ([string]::IsNullOrWhiteSpace($CargoTargetDir)) {
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try {
            $hashBytes = $sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($RepoRoot.ToLowerInvariant()))
            $hashHex = -join ($hashBytes[0..3] | ForEach-Object { $_.ToString("x2") })
        } finally {
            $sha.Dispose()
        }
        $cargoRoot = Join-Path ([Environment]::GetFolderPath("LocalApplicationData")) "Weylus\cargo-target\$hashHex"
    } else {
        $cargoRoot = [IO.Path]::GetFullPath($CargoTargetDir)
    }
    New-Item -ItemType Directory -Force -Path $cargoRoot | Out-Null
    [Environment]::SetEnvironmentVariable("CARGO_TARGET_DIR", $cargoRoot, "Process")
    Write-Output "Cargo target directory: $cargoRoot"

    # Scrub absolute local user/workspace paths from panic strings and PDB metadata in release binaries.
    $unitSep = [string][char]31
    $userProf = $env:USERPROFILE
    $userProfFwd = $userProf.Replace("\", "/")
    $repoFwd = $RepoRoot.Replace("\", "/")
    $cargoFwd = $cargoRoot.Replace("\", "/")
    $encodedRustFlags = @(
        "--remap-path-prefix=$userProf=/builder",
        "--remap-path-prefix=$userProfFwd=/builder",
        "--remap-path-prefix=$RepoRoot=/workspace",
        "--remap-path-prefix=$repoFwd=/workspace",
        "--remap-path-prefix=$cargoRoot=/cargo-target",
        "--remap-path-prefix=$cargoFwd=/cargo-target",
        "-Clink-arg=/PDBALTPATH:%_PDB%"
    ) -join $unitSep
    [Environment]::SetEnvironmentVariable("CARGO_ENCODED_RUSTFLAGS", $encodedRustFlags, "Process")

    [Environment]::SetEnvironmentVariable("WEYLUS_FFMPEG_DIR", $resolvedFfmpeg, "Process")
    Set-ProcessEnvPrepend "INCLUDE" (Join-Path $resolvedFfmpeg "include")
    Set-ProcessEnvPrepend "LIB" (Join-Path $resolvedFfmpeg "lib")
    Set-ProcessEnvPrepend "PATH" $ffmpegBin

    $npmCmd = Get-Command npm.cmd -ErrorAction SilentlyContinue
    if (-not $npmCmd) {
        throw "npm.cmd was not found. Install Node.js >= 18 and reopen the terminal."
    }
    if (-not $SkipNpmCi) {
        Invoke-External $npmCmd.Source @("ci", "--ignore-scripts") "npm ci"
    } elseif (-not (Test-Path -LiteralPath (Join-Path $RepoRoot "node_modules\typescript\bin\tsc"))) {
        throw "-SkipNpmCi was specified, but local TypeScript is missing. Run npm ci first."
    }
    Invoke-External $npmCmd.Source @("run", "typecheck") "TypeScript typecheck"
    Invoke-External $npmCmd.Source @("run", "build") "TypeScript emit (www/static/lib.js)"

    $cargoArgs = @("--locked", "--features", "ffmpeg-system")
    if ($Release) {
        $cargoArgs += "--release"
    }
    if (-not $SkipCargoCheck) {
        Invoke-External "cargo.exe" (@("check") + $cargoArgs) "cargo check"
    }
    Invoke-External "cargo.exe" (@("build") + $cargoArgs) "cargo build"
    if ($RunTests) {
        Invoke-External "cargo.exe" (@("test") + $cargoArgs) "cargo test"
    }

    $profileName = if ($Release) { "release" } else { "debug" }
    $builtExe = Join-Path $cargoRoot "$profileName\weylus.exe"
    if (-not (Test-Path -LiteralPath $builtExe)) {
        throw "Expected executable was not produced at $builtExe"
    }

    if ([string]::IsNullOrWhiteSpace($OutDir)) {
        $stagingOut = Join-Path $RepoRoot "target\weylus-windows\$profileName"
    } else {
        $stagingOut = [IO.Path]::GetFullPath($OutDir)
    }
    New-Item -ItemType Directory -Force -Path $stagingOut | Out-Null
    $stagedExe = Join-Path $stagingOut "weylus.exe"
    $runningStaged = @(Get-Process weylus -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $stagedExe })
    if ($runningStaged.Count -gt 0) {
        $pids = ($runningStaged | ForEach-Object { $_.Id }) -join ","
        throw "Cannot overwrite running $stagedExe (PID: $pids). Stop it first (e.g. Desktop Weylus-iPad-Stop.cmd) and rerun the script."
    }
    Copy-Item -LiteralPath $builtExe -Destination $stagedExe -Force
    Get-ChildItem -LiteralPath $ffmpegBin -Filter "*.dll" | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $stagingOut $_.Name) -Force
    }
    $ffmpegLicense = Join-Path $resolvedFfmpeg "LICENSE"
    if (Test-Path -LiteralPath $ffmpegLicense) {
        Copy-Item -LiteralPath $ffmpegLicense -Destination (Join-Path $stagingOut "FFmpeg-LICENSE.txt") -Force
    }

    if (-not $SkipSmokeTest) {
        Invoke-SmokeChecks $stagedExe $originalPath
    }

    # Also mirror to LocalAppData outside the repository: endpoint security software can block
    # CreateSyntheticPointerDevice for executables located inside the local repository workspace.
    $mirrorDir = Join-Path ([Environment]::GetFolderPath("LocalApplicationData")) "Weylus\dist\$profileName"
    $mirrorExe = Join-Path $mirrorDir "weylus.exe"
    $runningMirror = @(Get-Process weylus -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $mirrorExe })
    if ($runningMirror.Count -gt 0) {
        Write-Warning "Skipping mirror update because $mirrorExe is running. Stop it to update."
    } else {
        New-Item -ItemType Directory -Force -Path $mirrorDir | Out-Null
        Copy-Item -LiteralPath $builtExe -Destination $mirrorExe -Force
        Get-ChildItem -LiteralPath $ffmpegBin -Filter "*.dll" | ForEach-Object {
            Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $mirrorDir $_.Name) -Force
        }
        if (Test-Path -LiteralPath $ffmpegLicense) {
            Copy-Item -LiteralPath $ffmpegLicense -Destination (Join-Path $mirrorDir "FFmpeg-LICENSE.txt") -Force
        }
        Write-Output "RUNNABLE_MIRROR=$mirrorDir (recommended to launch from here outside workspace)"
    }

    Write-Output "SUCCESS: staged executable and DLLs at $stagingOut"
} finally {
    Pop-Location
}
