<#
.SYNOPSIS
    Build the TinyQuill Android native JNI library (arm64-v8a, 16 KB ELF page-aligned)
    and copy it to android/app/src/main/jniLibs/arm64-v8a/libtinyquill_android.so.
#>
[CmdletBinding()]
param(
    [string]$AndroidSdk = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$manifestPath = Join-Path $repoRoot "android\native\Cargo.toml"
if (-not (Test-Path $manifestPath)) {
    throw "Native manifest not found: $manifestPath"
}

if ([string]::IsNullOrWhiteSpace($AndroidSdk)) {
    if (-not [string]::IsNullOrWhiteSpace($env:ANDROID_HOME)) {
        $AndroidSdk = $env:ANDROID_HOME
    } elseif (-not [string]::IsNullOrWhiteSpace($env:ANDROID_SDK_ROOT)) {
        $AndroidSdk = $env:ANDROID_SDK_ROOT
    } else {
        $AndroidSdk = Join-Path $env:USERPROFILE ".local\android-sdk"
    }
}

$ndkParent = Join-Path $AndroidSdk "ndk"
if (-not (Test-Path $ndkParent)) {
    throw "Android NDK directory not found under: $ndkParent (set ANDROID_HOME or ANDROID_SDK_ROOT)"
}

$ndkDir = Get-ChildItem -Path $ndkParent -Directory |
    Sort-Object {
        try { [version]$_.Name } catch { [version]"0.0.0.0" }
    } -Descending |
    Select-Object -First 1

if ($null -eq $ndkDir) {
    throw "No installed Android NDK versions found under: $ndkParent"
}

$llvmBin = Join-Path $ndkDir.FullName "toolchains\llvm\prebuilt\windows-x86_64\bin"
$linker = Join-Path $llvmBin "aarch64-linux-android28-clang.cmd"
$ar = Join-Path $llvmBin "llvm-ar.exe"
$readelf = Join-Path $llvmBin "llvm-readelf.exe"

foreach ($tool in @($linker, $ar, $readelf)) {
    if (-not (Test-Path $tool)) {
        throw "Required NDK toolchain binary not found: $tool"
    }
}

Write-Host "Using Android NDK: $($ndkDir.Name)"
Write-Host "Building tinyquill_android (aarch64-linux-android, release, 16 KB page alignment)..."

$prevLinker = $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER
$prevAr = $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_AR
$prevCc = $env:CC_aarch64_linux_android
$prevCcAr = $env:AR_aarch64_linux_android
$prevRustflags = $env:RUSTFLAGS

try {
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $linker
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_AR = $ar
    $env:CC_aarch64_linux_android = $linker
    $env:AR_aarch64_linux_android = $ar
    $env:RUSTFLAGS = "-C link-arg=-Wl,-z,max-page-size=16384 -D warnings"

    & cargo build --release --target aarch64-linux-android --manifest-path $manifestPath
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
} finally {
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $prevLinker
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_AR = $prevAr
    $env:CC_aarch64_linux_android = $prevCc
    $env:AR_aarch64_linux_android = $prevCcAr
    $env:RUSTFLAGS = $prevRustflags
}

$builtSo = Join-Path $repoRoot "android\native\target\aarch64-linux-android\release\libtinyquill_android.so"
if (-not (Test-Path $builtSo)) {
    throw "Expected native library not found: $builtSo"
}

$jniLibsDir = Join-Path $repoRoot "android\app\src\main\jniLibs\arm64-v8a"
New-Item -ItemType Directory -Path $jniLibsDir -Force | Out-Null
$destSo = Join-Path $jniLibsDir "libtinyquill_android.so"
Copy-Item -Path $builtSo -Destination $destSo -Force

# Verify ELF LOAD segment alignment >= 0x4000 (16 KB) for Android 15+/17 compatibility.
$phdrs = & $readelf -l $destSo 2>&1
if ($LASTEXITCODE -ne 0) {
    throw "llvm-readelf failed: $phdrs"
}

$loadLines = $phdrs | Where-Object { $_ -match '^\s*LOAD\s+' }
if (-not $loadLines) {
    throw "No ELF LOAD program headers found in $destSo"
}

foreach ($line in $loadLines) {
    if ($line -match '0x([0-9a-fA-F]+)\s*$') {
        $align = [Convert]::ToUInt64($Matches[1], 16)
        if ($align -lt 0x4000) {
            throw "ELF LOAD segment alignment is 0x$($Matches[1]) (< 0x4000 / 16 KB): $line"
        }
    } else {
        throw "Could not parse ELF LOAD alignment from line: $line"
    }
}

$fileInfo = Get-Item $destSo
$sha256 = (Get-FileHash -Path $destSo -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host "Copied: $destSo"
Write-Host "Size:   $($fileInfo.Length) bytes ($([math]::Round($fileInfo.Length / 1MB, 2)) MiB)"
Write-Host "SHA256: $sha256"
Write-Host "ELF:    Verified $($loadLines.Count) LOAD segments >= 0x4000 (16 KB page alignment)."
