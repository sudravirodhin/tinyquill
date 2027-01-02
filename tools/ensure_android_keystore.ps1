<#
.SYNOPSIS
    Ensure a persistent local Android release keystore exists outside the git repo
    and write the gitignored android/keystore.properties file. Never prints passwords.
#>
[CmdletBinding()]
param(
    [string]$KeystorePath = "",
    [string]$KeyAlias = "tinyquill-release",
    [switch]$Force
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$androidDir = Join-Path $repoRoot "android"
$propsPath = Join-Path $androidDir "keystore.properties"

if ([string]::IsNullOrWhiteSpace($KeystorePath)) {
    if (-not [string]::IsNullOrWhiteSpace($env:TINYQUILL_ANDROID_KEYSTORE)) {
        $KeystorePath = $env:TINYQUILL_ANDROID_KEYSTORE
    } else {
        $KeystorePath = Join-Path $env:USERPROFILE ".local\tinyquill-android\release.jks"
    }
}

function Resolve-Keytool {
    if (-not [string]::IsNullOrWhiteSpace($env:JAVA_HOME)) {
        $candidate = Join-Path $env:JAVA_HOME "bin\keytool.exe"
        if (Test-Path $candidate) { return $candidate }
    }
    $cmd = Get-Command keytool -ErrorAction SilentlyContinue
    if ($null -ne $cmd) { return $cmd.Source }

    $fallback = Join-Path $env:USERPROFILE ".local\jdk-21\bin\keytool.exe"
    if (Test-Path $fallback) { return $fallback }

    throw "keytool.exe not found. Set JAVA_HOME or install JDK 21."
}

function New-RandomSecret([int]$Length = 32) {
    $alphabet = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
    $bytes = New-Object byte[] $Length
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try {
        $rng.GetBytes($bytes)
    } finally {
        $rng.Dispose()
    }
    $chars = for ($i = 0; $i -lt $Length; $i++) {
        $alphabet[$bytes[$i] % $alphabet.Length]
    }
    return (-join $chars)
}

$keystoreExists = Test-Path $KeystorePath
$propsExists = Test-Path $propsPath

if ($keystoreExists -and $propsExists -and -not $Force) {
    if ((Get-Item $KeystorePath).Length -gt 0 -and (Get-Item $propsPath).Length -gt 0) {
        Write-Host "Android release keystore and android/keystore.properties already present (skipping generation)."
        return
    }
}

if ($keystoreExists -and -not $propsExists -and -not $Force) {
    throw "Keystore already exists at '$KeystorePath', but '$propsPath' is missing. Restore keystore.properties or re-run with -Force to regenerate."
}

$keytool = Resolve-Keytool
$keystoreDir = Split-Path -Parent $KeystorePath
New-Item -ItemType Directory -Path $keystoreDir -Force | Out-Null
New-Item -ItemType Directory -Path $androidDir -Force | Out-Null

if ($Force -and (Test-Path $KeystorePath)) {
    Remove-Item -Path $KeystorePath -Force
}

$storePass = New-RandomSecret 32
$envVarName = "TQ_KEYSTORE_PASS_TMP"
$prevPassEnv = [Environment]::GetEnvironmentVariable($envVarName, "Process")

try {
    [Environment]::SetEnvironmentVariable($envVarName, $storePass, "Process")
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $null = & $keytool `
            -genkeypair `
            -keystore $KeystorePath `
            -storetype PKCS12 `
            -alias $KeyAlias `
            -keyalg RSA `
            -keysize 4096 `
            -validity 10000 `
            -dname "CN=TinyQuill Android, O=TinyQuill, C=US" `
            -storepass:env $envVarName `
            -keypass:env $envVarName 2>&1
    } finally {
        $ErrorActionPreference = $prevEap
    }
    if ($LASTEXITCODE -ne 0) {
        throw "keytool failed with exit code $LASTEXITCODE"
    }
} finally {
    [Environment]::SetEnvironmentVariable($envVarName, $prevPassEnv, "Process")
}

$normalizedStoreFile = ($KeystorePath -replace '\\', '/')
$propsContent = @(
    "storeFile=$normalizedStoreFile"
    "storePassword=$storePass"
    "keyAlias=$KeyAlias"
    "keyPassword=$storePass"
) -join "`n"

[System.IO.File]::WriteAllText($propsPath, $propsContent + "`n", [System.Text.UTF8Encoding]::new($false))

Write-Host "Generated persistent Android release keystore at: $KeystorePath"
Write-Host "Wrote gitignored signing config: android/keystore.properties"
