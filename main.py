"""WallMusic: live wallpaper that reacts to the music playing on Windows.
Run with: python main.py   (or pythonw main.py for no console window)"""
import sys

from wallmusic.app import run

if __name__ == "__main__":
    sys.exit(run())
