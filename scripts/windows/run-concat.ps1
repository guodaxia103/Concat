# SPDX-License-Identifier: AGPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

[CmdletBinding()]
param(
    [ValidateSet("quick", "app", "release")]
    [string]$Profile = "quick",
    [string]$Project,
    [switch]$SkipBuild,
    [switch]$CheckOnly
)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$workspace = Join-Path $root "src"
$buildRoot = Join-Path $workspace "target"
if ($env:CARGO_TARGET_DIR) {
    $buildRoot = $env:CARGO_TARGET_DIR
    if (![IO.Path]::IsPathRooted($buildRoot)) { $buildRoot = Join-Path $workspace $buildRoot }
}
$target = Join-Path $buildRoot $Profile
$exe = Join-Path $target "concat.exe"

# Read the PE import table without loading the DLLs or requiring a compiler on the runtime PC.
function Read-NativeImports([string]$Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        $stream = $reader.BaseStream
        $stream.Position = 0x3c
        $pe = $reader.ReadUInt32()
        $stream.Position = $pe
        if ($reader.ReadUInt32() -ne 0x4550) { throw "Invalid PE header: $Path" }
        $machine = $reader.ReadUInt16()
        $sections = $reader.ReadUInt16()
        $stream.Position = $pe + 20
        $headerSize = $reader.ReadUInt16()
        $stream.Position = $pe + 24
        $directory = switch ($reader.ReadUInt16()) {
            0x20b { 112 }
            0x10b { 96 }
            default { throw "Invalid optional header: $Path" }
        }
        $stream.Position = $pe + 24 + $directory + 8
        $imports = $reader.ReadUInt32()
        $size = $reader.ReadUInt32()
        $ranges = for ($i = 0; $i -lt $sections; $i++) {
            $stream.Position = $pe + 24 + $headerSize + $i * 40 + 12
            [pscustomobject]@{ Start=$reader.ReadUInt32(); Length=$reader.ReadUInt32(); Offset=$reader.ReadUInt32() }
        }
        function Resolve-FileOffset($Address) {
            foreach ($r in $ranges) {
                if ($Address -ge $r.Start -and $Address -lt ($r.Start + $r.Length)) {
                    return $r.Offset + ($Address - $r.Start)
                }
            }
            throw "Invalid import address: $Path"
        }
        $names = if ($imports) {
            $start = Resolve-FileOffset $imports
            for ($i = 0; $i + 20 -le $size; $i += 20) {
                $stream.Position = $start + $i + 12
                $address = $reader.ReadUInt32()
                if (!$address) { break }
                $stream.Position = Resolve-FileOffset $address
                $name = [Text.Encoding]::ASCII.GetString($reader.ReadBytes(256)).Split([char]0)[0]
                if ($name -match '^(avcodec|avdevice|avfilter|avformat|avutil|swresample|swscale|postproc)-[0-9]+\.dll$') { $name }
            }
        }
        [pscustomobject]@{ Machine=$machine; Dlls=@($names | Where-Object { $_ }) }
    } finally { $reader.Dispose() }
}

$bins = @(
    if ($env:FFMPEG_DIR) { Join-Path $env:FFMPEG_DIR "bin" }
    $env:Path.Split(';') | ForEach-Object { $_.Trim('" ') } | Where-Object { $_ -and [IO.Path]::IsPathRooted($_) }
) | Select-Object -Unique

if (-not $SkipBuild) {
    $dev = $bins | Where-Object {
        $base = Split-Path $_ -Parent
        $base -and (Test-Path -LiteralPath "$base\include\libavcodec\avcodec.h") -and
            (Test-Path -LiteralPath "$base\lib\avcodec.lib") -and (Test-Path "$_\avcodec-*.dll")
    } | Select-Object -First 1
    if (-not $dev) { throw "Set FFMPEG_DIR to an FFmpeg development installation with headers and import libraries." }
    $env:FFMPEG_DIR = Split-Path $dev -Parent
    if (!$env:LIBCLANG_PATH) {
        $clang = $bins | Where-Object { Test-Path -LiteralPath "$_\libclang.dll" } | Select-Object -First 1
        if (!$clang -and (Get-Command python -ErrorAction SilentlyContinue)) {
            $clang = & python -c "import importlib.util as u,pathlib; m=u.find_spec('clang'); print(next((p.parent for p in pathlib.Path(m.origin).parent.rglob('libclang.dll')), '') if m else '')"
            $detectExit = $LASTEXITCODE
            if ($detectExit -ne 0) { throw "libclang lookup failed" }
        }
        $env:LIBCLANG_PATH = $clang
    }
    if (!(Test-Path -LiteralPath "$env:LIBCLANG_PATH\libclang.dll")) { throw "Set LIBCLANG_PATH to the directory containing libclang.dll." }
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

$binary = Read-NativeImports $exe
$ffmpegDlls = @()
# Pick a complete, architecture-compatible family from one directory, including transitive imports.
$candidates = if ($SkipBuild) { @($target) + $bins } else { @($dev) }
foreach ($bin in $candidates) {
    $needed = [Collections.Generic.List[string]]::new()
    foreach ($name in $binary.Dlls) { $needed.Add($name) }
    for ($i = 0; $i -lt $needed.Count; $i++) {
        $source = Join-Path $bin $needed[$i]
        if (!(Test-Path -LiteralPath $source -PathType Leaf)) { break }
        try { $dll = Read-NativeImports $source } catch { Write-Verbose $_; break }
        if ($dll.Machine -ne $binary.Machine) { break }
        foreach ($name in $dll.Dlls) {
            if ($needed -notcontains $name) { $needed.Add($name) }
        }
    }
    if ($i -eq $needed.Count) {
        $ffmpegDlls = $needed.ToArray()
        $ffmpegBin = $bin
        break
    }
}
if (!$ffmpegBin -or !$ffmpegDlls) { throw "No complete FFmpeg runtime for this executable. Required: $($binary.Dlls -join ', ')" }
Write-Host "FFmpeg from $ffmpegBin ($($ffmpegDlls -join ', '))"
if ($target -ne $ffmpegBin) {
    foreach ($name in $ffmpegDlls) {
        $source = Join-Path $ffmpegBin $name
        $dest = Join-Path $target $name
        if (!(Test-Path -LiteralPath $dest) -or (Get-FileHash -LiteralPath $source).Hash -ne (Get-FileHash -LiteralPath $dest).Hash) {
            Copy-Item -LiteralPath $source -Destination $dest -Force
        }
    }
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

if ((Read-NativeImports $directMl).Machine -ne $binary.Machine) { throw "DirectML architecture mismatch" }
$launch = @{ FilePath=$exe; WorkingDirectory=$target; WindowStyle="Normal" }
if ($Project) {
    $resolved = (Resolve-Path -LiteralPath $Project).Path
    $launch.ArgumentList = '--project "' + $resolved + '"'
    Write-Host "Project: $resolved"
}
if ($CheckOnly) { Write-Host "Runtime verified: $exe"; return }
Start-Process @launch | Out-Null
Write-Host "Started Concat from $exe"
