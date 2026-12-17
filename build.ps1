# Builds dist\WallMusic.exe (single file, no console).
# Usage: powershell -ExecutionPolicy Bypass -File build.ps1
$ErrorActionPreference = "Stop"
$py = Join-Path $PSScriptRoot ".venv1\Scripts\python.exe"
& $py -m pip install -q -r (Join-Path $PSScriptRoot "requirements.txt") pyinstaller
& $py -m PyInstaller --noconfirm --clean --onefile --windowed `
    --name WallMusic `
    --icon assets\wallmusic.ico `
    --add-data "Fonts;Fonts" `
    --collect-submodules winsdk.windows.media.control `
    --collect-submodules winsdk.windows.storage.streams `
    --hidden-import comtypes.stream `
    --hidden-import PyQt5._QOpenGLFunctions_2_0 `
    main.py
Write-Host "OK: dist\WallMusic.exe (config.json and wallmusic.log will be created next to it)"
