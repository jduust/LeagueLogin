# build-release.ps1 — builds the League Login release files into dist\
#
#   .\build-release.ps1                  build, sign, add the bridge MSI
#   .\build-release.ps1 -RebuildBridge   also rebuild the bridge MSI from this build
#
# Release files (attach ALL of them to the GitHub release, tag v<version>,
# marked as the latest release, not a pre-release):
#   LeagueLogin-Setup.exe        the installer for new users: a per-user
#                                install, no admin rights (it's the app itself;
#                                see src/install.rs)
#   LeagueLogin-x64.exe          the in-app update for 2.x users (same file)
#   LeagueLogin-x64.exe.sig      its Ed25519 signature (without it 2.x users
#                                only get a "download manually" banner)
#   LeagueLogin-2.0.0-x64.msi    the "bridge" for users still on 1.x: their
#                                updater only installs the first .msi of the
#                                latest release. It's the same 2.0.0 MSI in
#                                every release; 2.0 then updates itself.
#
# The bridge MSI and its WiX source live outside the repo, next to the
# signing key: %USERPROFILE%\.leaguelogin\bridge\  (back that folder up too).
# Without a local copy it's taken from the v2.0.0 GitHub release.
#
# One-time setup:
#   Rust:  https://rustup.rs
#   Key:   cargo run --release --bin release-sign -- keygen
#          (private key in %USERPROFILE%\.leaguelogin\ — back it up!)
#   Only for -RebuildBridge:
#          dotnet tool install --global wix
#          wix extension add --global WixToolset.UI.wixext/6.0.2
#
# Bump the version in Cargo.toml before building.

param([switch]$RebuildBridge)

Set-StrictMode -Version Latest
# Native tools (cargo, wix) write progress to stderr; Windows PowerShell 5.1
# would treat that as an error under "Stop". Exit codes are checked instead.
$ErrorActionPreference = "Continue"

$BridgeVersion = "2.0.0"
$BridgeDir = Join-Path $env:USERPROFILE ".leaguelogin\bridge"
$BridgeName = "LeagueLogin-$BridgeVersion-x64.msi"
$BridgeUrl = "https://github.com/jduust/LeagueLogin/releases/download/v$BridgeVersion/$BridgeName"

Push-Location $PSScriptRoot
try {
    $Version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value
    Write-Host "==> League Login $Version" -ForegroundColor Cyan

    Write-Host "==> cargo build --release" -ForegroundColor Cyan
    cargo build --release --bin LeagueLogin --bin release-sign
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

    $dist = Join-Path $PSScriptRoot "dist"
    if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
    New-Item -ItemType Directory $dist | Out-Null

    $exe = Join-Path $dist "LeagueLogin-x64.exe"
    Copy-Item "target\release\LeagueLogin.exe" $exe
    # The installer is the same program: a name containing "setup" makes it
    # show the install window.
    Copy-Item $exe (Join-Path $dist "LeagueLogin-Setup.exe")

    Write-Host "==> Signing update" -ForegroundColor Cyan
    & "target\release\release-sign.exe" sign $exe $Version
    if ($LASTEXITCODE -ne 0) { throw "signing failed (is the release key in %USERPROFILE%\.leaguelogin?)" }

    $bridge = Join-Path $BridgeDir $BridgeName
    if ($RebuildBridge) {
        if ($Version -ne $BridgeVersion) { throw "the bridge MSI is $BridgeVersion; build it from that version" }
        Write-Host "==> Building bridge MSI from this build" -ForegroundColor Cyan
        Push-Location (Join-Path $BridgeDir "source")
        try {
            wix build LeagueLogin.wxs -ext WixToolset.UI.wixext -arch x64 `
                -d "Version=$BridgeVersion" -d "ExePath=$exe" -o $bridge
            if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
        } finally { Pop-Location }
        Remove-Item (Join-Path $BridgeDir "*.wixpdb") -ErrorAction SilentlyContinue
    }
    if (-not (Test-Path $bridge)) {
        Write-Host "==> Fetching the bridge MSI from the v$BridgeVersion release" -ForegroundColor Cyan
        New-Item -ItemType Directory -Force $BridgeDir | Out-Null
        try { Invoke-WebRequest -UseBasicParsing $BridgeUrl -OutFile $bridge }
        catch { Remove-Item $bridge -ErrorAction SilentlyContinue }
    }
    if (Test-Path $bridge) {
        Copy-Item $bridge $dist
    } else {
        Write-Warning "No bridge MSI: users still on 1.x won't be able to update from this release."
    }

    Write-Host ""
    Write-Host "Release files in $dist :" -ForegroundColor Green
    Get-ChildItem $dist | ForEach-Object { "  {0,-32} {1,8:N0} KB" -f $_.Name, ($_.Length / 1KB) }
    Write-Host ""
    Write-Host "Publish:  gh release create v$Version $dist\* --title `"League Login $Version`"" -ForegroundColor Yellow
}
finally { Pop-Location }
