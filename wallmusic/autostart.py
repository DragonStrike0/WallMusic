"""Start WallMusic with Windows (HKCU Run key, no admin rights needed)."""
import logging
import os
import sys
import winreg

from .paths import FROZEN, RESOURCE_DIR

log = logging.getLogger("wallmusic")

RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"
NAME = "WallMusic"


def command_line():
    if FROZEN:
        return f'"{sys.executable}"'
    # pythonw = no console window
    exe = sys.executable
    w = os.path.join(os.path.dirname(exe), "pythonw.exe")
    if os.path.exists(w):
        exe = w
    return f'"{exe}" "{os.path.join(RESOURCE_DIR, "main.py")}"'


def is_enabled():
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY) as k:
            value, _ = winreg.QueryValueEx(k, NAME)
            return bool(value)
    except OSError:
        return False


def set_enabled(enabled):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY, 0, winreg.KEY_SET_VALUE) as k:
            if enabled:
                winreg.SetValueEx(k, NAME, 0, winreg.REG_SZ, command_line())
            else:
                try:
                    winreg.DeleteValue(k, NAME)
                except FileNotFoundError:
                    pass
        log.info("Démarrage avec Windows : %s", "activé" if enabled else "désactivé")
        return True
    except OSError as e:
        log.error("Impossible de modifier le démarrage automatique : %s", e)
        return False
