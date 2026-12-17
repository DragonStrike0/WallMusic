# Builds wallmusic-rs\dist\WallMusic.exe (single ~0.7 MB file, no console, no runtime to install).
# Needs Rust (rustup, x86_64-pc-windows-gnu or msvc toolchain).
# Usage: powershell -ExecutionPolicy Bypass -File wallmusic-rs\build.ps1
$ErrorActionPreference = "Stop"
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Push-Location $PSScriptRoot
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    $dist = Join-Path $PSScriptRoot "dist"
    New-Item -ItemType Directory -Force $dist | Out-Null
    Copy-Item target\release\wallmusic.exe (Join-Path $dist "WallMusic.exe") -Force
    Copy-Item ..\Fonts (Join-Path $dist "Fonts") -Recurse -Force
    # Keep the settings of the Python version on the first build.
    $cfg = Join-Path $dist "config.json"
    if (-not (Test-Path $cfg) -and (Test-Path ..\config.json)) { Copy-Item ..\config.json $cfg }
    Write-Host "OK: $dist\WallMusic.exe (config.json and wallmusic.log are created next to it)"
} finally { Pop-Location }
