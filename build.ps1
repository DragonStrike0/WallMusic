# Builds dist\WallMusic.exe (single ~1.2 MB file, no console, no runtime to install).
# Needs Rust (rustup, x86_64-pc-windows-gnu or msvc toolchain).
# Usage: powershell -ExecutionPolicy Bypass -File build.ps1
$ErrorActionPreference = "Stop"
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Push-Location $PSScriptRoot
try {
    # Rust keeps source paths in its error messages: without this the exe would contain the name of the Windows account.
    $env:RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~ --remap-path-prefix=$PSScriptRoot=WallMusic"
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    $dist = Join-Path $PSScriptRoot "dist"
    New-Item -ItemType Directory -Force $dist | Out-Null
    Copy-Item target\release\wallmusic.exe (Join-Path $dist "WallMusic.exe") -Force
    Copy-Item Fonts (Join-Path $dist "Fonts") -Recurse -Force
    # First build: start from the config.json of the repository.
    $cfg = Join-Path $dist "config.json"
    if (-not (Test-Path $cfg) -and (Test-Path config.json)) { Copy-Item config.json $cfg }
    Write-Host "OK: $dist\WallMusic.exe (config.json and wallmusic.log are created next to it)"
} finally { Pop-Location }
