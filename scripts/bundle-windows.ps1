# Build and package a portable Splice folder + zip for Windows x64 (MSVC).
#
# Usage (from any directory):
#   $env:MPV_PREFIX = "C:\mpv"        # directory containing bin\libmpv-2.dll or libmpv-2.dll
#   .\scripts\bundle-windows.ps1
#   .\scripts\bundle-windows.ps1 -Version 0.5.2 -Edition dev
#   # Release-style build with the self-updater configured at compile time:
#   .\scripts\bundle-windows.ps1 -UpdateFeed https://github.com/LeoSM-07/splice/releases/latest/download/latest.json `
#       -UpdatePubkey <base64 Ed25519 public key> -BuildNumber 123
#
# Outputs an unsigned portable zip: splice.exe (with embedded icon/version resource),
# libmpv-2.dll, THIRD-PARTY-NOTICES.txt and LICENSE.txt. No code signing is performed (the user
# chose not to buy an Authenticode certificate); SmartScreen will warn. For local testing you can
# self-sign the exe with a self-created certificate (New-SelfSignedCertificate + Set-AuthenticodeSignature),
# but that is not trusted on other machines and is not part of this script.
#
# Output: target\bundle-windows\<AppName>\ and dist\Splice-<version>-windows-x64.zip
# The dev edition builds "Splice Dev" (separate support directory, no updater).
#
# See scripts/windows-installer.nsi for the untested NSIS installer skeleton and docs/windows.md.
# The self-updater is compiled in only when update feed/pubkey (params or env) are provided.
#requires -Version 5.1
[CmdletBinding()]
param(
    [string]$Version = "",
    [ValidateSet("release", "dev")]
    [string]$Edition = "release",
    [string]$Profile = "release",
    [string]$MpvPrefix = $env:MPV_PREFIX,
    [string]$UpdateFeed = "",
    [string]$UpdatePubkey = "",
    [string]$UpdateChannel = "",
    [string]$BuildNumber = "",
    [string]$Target = "x86_64-pc-windows-msvc",
    [switch]$NoBuild
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

if (-not $Version) {
    $line = Select-String -Path "Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1
    if (-not $line) { throw "could not read the version from Cargo.toml" }
    $Version = $line.Matches[0].Groups[1].Value
}

$env:SPLICE_EDITION = if ($Edition -eq "dev") { "dev" } else { "release" }
# Optional compile-time updater settings (or inherit SPLICE_UPDATE_* from the environment).
if ($UpdateFeed) { $env:SPLICE_UPDATE_FEED = $UpdateFeed }
if ($UpdatePubkey) { $env:SPLICE_UPDATE_PUBKEY = $UpdatePubkey }
if ($UpdateChannel) { $env:SPLICE_UPDATE_CHANNEL = $UpdateChannel }
if ($BuildNumber) { $env:SPLICE_BUILD_NUMBER = $BuildNumber }
$appName = if ($Edition -eq "dev") { "Splice Dev" } else { "Splice" }
$outDir = Join-Path "target" (Join-Path $Target $Profile)

if (-not $NoBuild) {
    if ($Profile -eq "release") {
        cargo build --locked --release --target $Target --bin splice
    } else {
        cargo build --locked --profile $Profile --target $Target --bin splice
    }
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

$exe = Join-Path $outDir "splice.exe"
if (-not (Test-Path $exe)) {
    throw "$exe is missing; build first (or drop -NoBuild)"
}

$stage = Join-Path "target\bundle-windows" $appName
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item $exe (Join-Path $stage "splice.exe")

# libmpv-2.dll is imported by name (raw-dylib), so it must sit beside splice.exe.
$candidates = @()
if ($MpvPrefix) {
    $candidates += @(
        (Join-Path $MpvPrefix "bin\libmpv-2.dll"),
        (Join-Path $MpvPrefix "lib\libmpv-2.dll"),
        (Join-Path $MpvPrefix "libmpv-2.dll")
    )
}
$candidates += @("libmpv-2.dll", "vendor\mpv\libmpv-2.dll")
$dll = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $dll) {
    throw "libmpv-2.dll not found. Extract a Windows x64 libmpv dev package and set `$env:MPV_PREFIX to its folder."
}
Copy-Item $dll (Join-Path $stage "libmpv-2.dll")

Copy-Item "LICENSE" (Join-Path $stage "LICENSE.txt")
$notices = if (Test-Path "THIRD-PARTY-NOTICES.windows.txt") { "THIRD-PARTY-NOTICES.windows.txt" } else { "THIRD-PARTY-NOTICES.txt" }
if (Test-Path $notices) {
    Copy-Item $notices (Join-Path $stage "THIRD-PARTY-NOTICES.txt")
}
Write-Host "NOTE: Splice Windows builds are unsigned; Windows SmartScreen will warn on first run."

$dist = "dist"
if (-not (Test-Path $dist)) { New-Item -ItemType Directory -Path $dist | Out-Null }
$zip = Join-Path $dist ("Splice-{0}-windows-x64.zip" -f $Version)
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
Write-Host "Staged $stage"
Write-Host "Wrote $zip"
