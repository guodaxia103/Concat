# SPDX-License-Identifier: AGPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

[CmdletBinding()]
param(
    [ValidateSet("quick", "app", "release")]
    [string]$Profile = "quick",
    [string]$Project,
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$workspace = Join-Path $root "src"
$target = Join-Path $workspace "target\$Profile"
$exe = Join-Path $target "concat.exe"

# Resolve the two native build inputs before Cargo starts. This keeps a fresh
# checkout reproducible even when the parent terminal did not export them.
$ffmpegBin = $null
$ffmpegRoot = $null
if ($env:FFMPEG_DIR) {
    $candidate = Join-Path $env:FFMPEG_DIR "bin"
    if (Test-Path (Join-Path $candidate "avcodec-63.dll")) {
        $ffmpegBin = $candidate
        if ((Test-Path (Join-Path $env:FFMPEG_DIR "include")) -and
            (Test-Path (Join-Path $env:FFMPEG_DIR "lib"))) {
            $ffmpegRoot = $env:FFMPEG_DIR
        }
    }
}
if (-not $ffmpegBin) {
    foreach ($entry in ($env:PATH -split ";" | Where-Object { $_ })) {
        if (Test-Path (Join-Path $entry "avcodec-63.dll")) {
            $ffmpegBin = $entry
            $rootCandidate = Split-Path $entry -Parent
            if ((Test-Path (Join-Path $rootCandidate "include")) -and
                (Test-Path (Join-Path $rootCandidate "lib"))) {
                $ffmpegRoot = $rootCandidate
                break
            }
        }
    }
}
if (-not $ffmpegBin) {
    throw "FFmpeg runtime not found. Set FFMPEG_DIR or add its bin directory to PATH."
}
if (-not $ffmpegRoot) {
    $ffmpegRoot = Split-Path $ffmpegBin -Parent
}
$env:FFMPEG_DIR = $ffmpegRoot

if (-not $env:LIBCLANG_PATH) {
    $python = Get-Command python -ErrorAction SilentlyContinue
    if ($python) {
        $detected = & $python.Source -c "import clang, pathlib; print(next((p.parent for p in pathlib.Path(clang.__path__[0]).rglob('libclang.dll')), ''))" 2>$null
        if ($detected -and (Test-Path (Join-Path $detected "libclang.dll"))) {
            $env:LIBCLANG_PATH = $detected
        }
    }
}
if (-not $env:LIBCLANG_PATH) {
    throw "libclang.dll not found. Install LLVM or the Python libclang package, then set LIBCLANG_PATH."
}

if (-not $SkipBuild) {
    Push-Location $workspace
    try {
        & cargo build --profile $Profile -p concat
        $buildExit = $LASTEXITCODE
    }
    finally {
        Pop-Location
    }
    if ($buildExit -ne 0) {
        exit $buildExit
    }
}

if (-not (Test-Path $exe -PathType Leaf)) {
    throw "Concat executable was not produced: $exe"
}

$ffmpegDlls = @(
    "avcodec-63.dll",
    "avdevice-63.dll",
    "avfilter-12.dll",
    "avformat-63.dll",
    "avutil-61.dll",
    "swresample-7.dll",
    "swscale-10.dll"
)
foreach ($name in $ffmpegDlls) {
    $source = Join-Path $ffmpegBin $name
    if (-not (Test-Path $source -PathType Leaf)) {
        throw "FFmpeg DLL is missing: $source"
    }
    Copy-Item $source (Join-Path $target $name) -Force
}

# DirectML is an OS/runtime dependency of the Windows vision path. A stale
# zero-byte placeholder makes the Windows loader report a misleading DLL
# startup failure, so replace it with the installed system copy when present.
$directMl = Join-Path $target "DirectML.dll"
$systemDirectMl = Join-Path $env:SystemRoot "System32\DirectML.dll"
if ((-not (Test-Path $directMl -PathType Leaf)) -or ((Get-Item $directMl).Length -eq 0)) {
    if (Test-Path $systemDirectMl -PathType Leaf) {
        # Cargo/ort can leave a development symlink here. Remove the link
        # itself before staging the real Windows runtime file.
        if ((Get-Item $directMl -ErrorAction SilentlyContinue).LinkType) {
            Remove-Item $directMl -Force
        }
        Copy-Item $systemDirectMl $directMl -Force
    }
}

$missing = @(
    $ffmpegDlls + "DirectML.dll" |
        Where-Object {
            $path = Join-Path $target $_
            -not (Test-Path $path -PathType Leaf) -or ((Get-Item $path).Length -eq 0)
        }
)
if ($missing.Count -gt 0) {
    throw "Concat runtime is incomplete: $($missing -join ', ')"
}

$arguments = @()
if ($Project) {
    $arguments += "--project"
    $arguments += (Resolve-Path $Project).Path
}
Start-Process -FilePath $exe -WorkingDirectory $target -ArgumentList $arguments -WindowStyle Normal | Out-Null
Write-Host "Started Concat from $exe"
if ($Project) {
    Write-Host "Project: $((Resolve-Path $Project).Path)"
}
