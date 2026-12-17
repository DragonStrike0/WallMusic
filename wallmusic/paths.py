import os
import sys

FROZEN = getattr(sys, "frozen", False)

# Read-only resources (fonts) live next to the code, or in the PyInstaller bundle.
RESOURCE_DIR = getattr(sys, "_MEIPASS", os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
# Writable files (config, log) live next to the .exe, or in the project folder.
DATA_DIR = os.path.dirname(sys.executable) if FROZEN else RESOURCE_DIR

FONTS_DIR = os.path.join(RESOURCE_DIR, "Fonts")
CONFIG_PATH = os.path.join(DATA_DIR, "config.json")
LOG_PATH = os.path.join(DATA_DIR, "wallmusic.log")
