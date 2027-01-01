<#
.SYNOPSIS
    Build the TinyQuill Android native library (16 KB arm64-v8a), assemble & verify the signed
    release APK, and optionally sideload it via adb install -r.
.PARAMETER Connect
    Optional ADB wireless target (<host:port>) to connect before installing.
.PARAMETER Serial
    Optional ADB device serial (-s <serial>) if multiple devices are attached.
.PARAMETER BuildOnly
    Build and verify the APK without running adb install.
.PARAMETER SkipNativeBuild
    Reuse existing android/app/src/main/jniLibs/arm64-v8a/libtinyquill_android.so.
#>
[CmdletBinding()]
param(
    [string]$Connect = "",
    [string]$Serial = "",
    [switch]$BuildOnly,
    [switch]$SkipNativeBuild,
    [string]$AndroidSdk = "",
    [string]$JavaHome = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$androidDir = Join-Path $repoRoot "android"

if ([string]::IsNullOrWhiteSpace($AndroidSdk)) {
    if (-not [string]::IsNullOrWhiteSpace($env:ANDROID_HOME)) {
        $AndroidSdk = $env:ANDROID_HOME
    } elseif (-not [string]::IsNullOrWhiteSpace($env:ANDROID_SDK_ROOT)) {
        $AndroidSdk = $env:ANDROID_SDK_ROOT
    } else {
        $AndroidSdk = Join-Path $env:USERPROFILE ".local\android-sdk"
    }
}

if ([string]::IsNullOrWhiteSpace($JavaHome)) {
    if (-not [string]::IsNullOrWhiteSpace($env:JAVA_HOME)) {
        $JavaHome = $env:JAVA_HOME
    } else {
        $JavaHome = Join-Path $env:USERPROFILE ".local\jdk-21"
    }
}

if (-not (Test-Path $AndroidSdk)) {
    throw "Android SDK not found at: $AndroidSdk (set ANDROID_HOME or -AndroidSdk)"
}
if (-not (Test-Path $JavaHome)) {
    throw "JDK not found at: $JavaHome (set JAVA_HOME or -JavaHome)"
}

if (-not $SkipNativeBuild) {
    & (Join-Path $PSScriptRoot "build_android_native.ps1") -AndroidSdk $AndroidSdk
    if ($LASTEXITCODE -ne 0) {
        throw "build_android_native.ps1 failed with exit code $LASTEXITCODE"
    }
}

$prevJava = $env:JAVA_HOME
$prevAndroid = $env:ANDROID_HOME
try {
    $env:JAVA_HOME = $JavaHome
    $env:ANDROID_HOME = $AndroidSdk

    Push-Location $androidDir
    try {
        $gradlew = Join-Path $androidDir "gradlew.bat"
        if (-not (Test-Path $gradlew)) {
            throw "Gradle wrapper not found: $gradlew"
        }
        Write-Host "Building signed release APK via Gradle..."
        & $gradlew assembleRelease
        if ($LASTEXITCODE -ne 0) {
            throw "Gradle assembleRelease failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
} finally {
    $env:JAVA_HOME = $prevJava
    $env:ANDROID_HOME = $prevAndroid
}

$apkPath = Join-Path $androidDir "app\build\outputs\apk\release\app-release.apk"
if (-not (Test-Path $apkPath)) {
    throw "Expected release APK not found: $apkPath"
}

# Locate newest build-tools apksigner
$buildToolsParent = Join-Path $AndroidSdk "build-tools"
$buildToolsDir = Get-ChildItem -Path $buildToolsParent -Directory |
    Sort-Object {
        try { [version]$_.Name } catch { [version]"0.0.0.0" }
    } -Descending |
    Select-Object -First 1

if ($null -eq $buildToolsDir) {
    throw "No Android build-tools found under: $buildToolsParent"
}

$apksigner = Join-Path $buildToolsDir.FullName "apksigner.bat"
if (-not (Test-Path $apksigner)) {
    throw "apksigner not found at: $apksigner"
}

Write-Host "Verifying APK signature with apksigner..."
$prevJava = $env:JAVA_HOME
try {
    $env:JAVA_HOME = $JavaHome
    & $apksigner verify --print-certs $apkPath
    if ($LASTEXITCODE -ne 0) {
        throw "apksigner verify failed with exit code $LASTEXITCODE"
    }
} finally {
    $env:JAVA_HOME = $prevJava
}

$apkInfo = Get-Item $apkPath
$apkSha = (Get-FileHash -Path $apkPath -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host "APK Ready: $apkPath"
Write-Host "Size:      $($apkInfo.Length) bytes ($([math]::Round($apkInfo.Length / 1MB, 2)) MiB)"
Write-Host "SHA256:    $apkSha"

if ($BuildOnly) {
    return
}

# Resolve adb
$adb = $null
$adbCmd = Get-Command adb -ErrorAction SilentlyContinue
if ($adbCmd) {
    $adb = $adbCmd.Source
} else {
    $candidates = @(
        (Join-Path $AndroidSdk "platform-tools\adb.exe"),
        (Join-Path $env:USERPROFILE ".local\platform-tools\adb.exe")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path $candidate) {
            $adb = $candidate
            break
        }
    }
}

if ([string]::IsNullOrWhiteSpace($adb)) {
    throw "adb not found on PATH or in Android SDK platform-tools."
}

if (-not [string]::IsNullOrWhiteSpace($Connect)) {
    Write-Host "Connecting to ADB target $Connect..."
    & $adb connect $Connect
    if ($LASTEXITCODE -ne 0) {
        throw "adb connect $Connect failed"
    }
    if ([string]::IsNullOrWhiteSpace($Serial)) {
        $Serial = $Connect
    }
}

$adbArgs = @()
if (-not [string]::IsNullOrWhiteSpace($Serial)) {
    $adbArgs += @("-s", $Serial)
}
$adbArgs += @("install", "-r", $apkPath)

Write-Host "Installing APK via adb install -r..."
& $adb @adbArgs
if ($LASTEXITCODE -ne 0) {
    throw "adb install -r failed with exit code $LASTEXITCODE"
}
Write-Host "Sideload complete."
