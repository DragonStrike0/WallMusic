import copy
import json
import logging
import os

from .paths import CONFIG_PATH

log = logging.getLogger("wallmusic")

DEFAULT_CONFIG = {
    "general": {
        "active_effect": "ribbon",
        "wallpaper_mode": "desktop",  # "desktop" = behind the icons, "window" = bottom-most window
        "intensity": 1.0,             # multiplies the audio reaction
        "fps": 30,
        "render_scale": "auto"      # internal resolution of the effects: "auto" or 0.25..1.0
    },
    "card": {
        "visible": True,
        "always_on_top": True,
        "auto_hide_minutes": 2,       # 0 = never hide
        "x": None,                    # None = bottom right of the primary screen
        "y": None
    },
    "lyrics": {
        "enabled": True,
        "on_wallpaper": True
    },
    "text": {
        "title_size": 32,
        "artist_size": 20,
        "lyrics_size": 18,
        "wallpaper_lyrics_size": 46,
        "font_family_title": "Segoe UI Semibold",
        "font_family_artist": "Segoe UI",
        "font_family_lyrics": "Segoe UI Semibold"
    }
}

# Mutated in place so that `from .config import CONFIG` always sees the current values.
CONFIG = copy.deepcopy(DEFAULT_CONFIG)


def load_config():
    new_conf = copy.deepcopy(DEFAULT_CONFIG)
    if os.path.exists(CONFIG_PATH):
        try:
            with open(CONFIG_PATH, "r", encoding="utf-8") as f:
                user_conf = json.load(f)
            for section in new_conf:
                if isinstance(user_conf.get(section), dict):
                    new_conf[section].update(user_conf[section])
        except Exception as e:
            log.error("config.json illisible, valeurs par défaut utilisées : %s", e)
    CONFIG.clear()
    CONFIG.update(new_conf)
    if not os.path.exists(CONFIG_PATH):
        save_config()


def save_config():
    try:
        with open(CONFIG_PATH, "w", encoding="utf-8") as f:
            json.dump(CONFIG, f, indent=4, ensure_ascii=False)
    except Exception as e:
        log.error("Impossible d'enregistrer config.json : %s", e)


def set_option(section, key, value):
    CONFIG[section][key] = value
    save_config()
