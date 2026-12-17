import logging
import os
import subprocess
import sys
import time

import win32api
import win32event
import winerror
from PyQt5.QtCore import QTimer
from PyQt5.QtGui import QColor, QFontDatabase, QIcon, QPainter, QPixmap
from PyQt5.QtWidgets import QAction, QActionGroup, QApplication, QMenu, QSystemTrayIcon
from PyQt5.QtCore import Qt

from . import autostart, desktop
from .audio import AUDIO, AudioThread
from .card import SmartCard
from .config import CONFIG, load_config, save_config, set_option
from .effects import available_effects
from .lyrics import LyricsManager
from .media import AsyncBridge, MediaWorker, PlaybackState
from .palette import default_palette
from .paths import CONFIG_PATH, FONTS_DIR, LOG_PATH
from .visualizer import BackgroundVisualizer

log = logging.getLogger("wallmusic")

INTENSITIES = [("Douce", 0.6), ("Normale", 1.0), ("Forte", 1.6)]
FPS_CHOICES = [24, 30, 50, 60]


def setup_logging():
    handlers = [logging.FileHandler(LOG_PATH, mode="w", encoding="utf-8")]
    if sys.stdout is not None:  # no console with pythonw / the .exe
        handlers.append(logging.StreamHandler(sys.stdout))
    logging.basicConfig(level=logging.INFO, format="%(asctime)s [%(levelname)s] %(message)s",
                        datefmt="%H:%M:%S", handlers=handlers)


def load_bundled_fonts():
    if not os.path.isdir(FONTS_DIR):
        return
    for name in os.listdir(FONTS_DIR):
        if name.lower().endswith((".ttf", ".otf")):
            fid = QFontDatabase.addApplicationFont(os.path.join(FONTS_DIR, name))
            if fid >= 0:
                log.info("Police chargée : %s", ", ".join(QFontDatabase.applicationFontFamilies(fid)))


class MainController:
    def __init__(self, app):
        self.app = app
        load_bundled_fonts()
        self.palette = default_palette()

        self.playback = PlaybackState()
        self.playback.palette_changed.connect(self._remember_palette)
        self.lyrics = LyricsManager(self.playback)
        self.lyrics.enabled = CONFIG["lyrics"].get("enabled", True)

        self.worker = MediaWorker()
        self.worker.data_signal.connect(self.playback.on_data)
        self.worker.palette_signal.connect(self.playback.palette_changed)
        self.bridge = AsyncBridge(self.worker)

        self.visualizers = []
        self.create_visualizers()
        self.card = SmartCard(self.playback, self.worker, self.lyrics)

        self._audio_t = time.monotonic()
        self.audio_timer = QTimer()
        self.audio_timer.timeout.connect(self.tick_audio)
        self.audio_timer.start(15)
        self.audio = AudioThread()
        self.audio.audio_signal.connect(AUDIO.on_data)
        self.audio.start()
        self.bridge.start()

        # Explorer restarts destroy the window we put behind the icons: watch and rebuild.
        self._waiting_desktop = 0
        self.watchdog = QTimer()
        self.watchdog.timeout.connect(self.check_desktop)
        self.watchdog.start(2000)
        app.screenAdded.connect(lambda s: self.rebuild_visualizers("écran ajouté"))
        app.screenRemoved.connect(lambda s: self.rebuild_visualizers("écran retiré"))

        self.setup_tray()

    # --- visualizers ---
    def _remember_palette(self, p):
        self.palette = p

    def create_visualizers(self):
        self.visualizers = [BackgroundVisualizer(s, self.playback, self.lyrics, self.palette)
                            for s in QApplication.screens()]

    def destroy_visualizers(self):
        for v in self.visualizers:
            v.kill()
            try:
                self.playback.track_changed.disconnect(v.on_track_changed)
                self.playback.palette_changed.disconnect(v.update_pal)
            except TypeError:
                pass
            v.deleteLater()
        self.visualizers = []

    def rebuild_visualizers(self, reason):
        log.info("Recréation du fond animé (%s)", reason)
        for v in self.visualizers:
            v.release()
        self.destroy_visualizers()
        QTimer.singleShot(500, self.create_visualizers)

    def check_desktop(self):
        if self._waiting_desktop:
            if desktop.desktop_ready():
                self._waiting_desktop += 1
                if self._waiting_desktop >= 3:  # give Explorer ~4 s to finish starting
                    self._waiting_desktop = 0
                    log.info("Bureau de retour, recréation du fond animé")
                    self.create_visualizers()
            return
        if any(v.embedded and not desktop.host_alive(v.host) for v in self.visualizers):
            log.warning("L'Explorateur Windows a redémarré")
            self.destroy_visualizers()
            self._waiting_desktop = 1

    def tick_audio(self):
        now = time.monotonic()
        AUDIO.tick(now - self._audio_t)
        self._audio_t = now

    # --- tray ---
    def setup_tray(self):
        icon_pix = QPixmap(32, 32)
        icon_pix.fill(Qt.transparent)
        p = QPainter(icon_pix)
        p.setRenderHint(QPainter.Antialiasing)
        p.setBrush(QColor(0, 220, 255))
        p.setPen(Qt.NoPen)
        p.drawEllipse(2, 2, 28, 28)
        p.setBrush(QColor(255, 255, 255))
        for i, hgt in enumerate((8, 16, 11)):
            p.drawRoundedRect(8 + i * 6, 16 - hgt // 2, 4, hgt, 2, 2)
        p.end()
        self.tray = QSystemTrayIcon(QIcon(icon_pix), self.app)
        self.tray.setToolTip("WallMusic")
        self.menu = QMenu()
        self.build_menu()
        self.tray.setContextMenu(self.menu)
        self.tray.show()

    def _check(self, menu, label, checked, slot):
        a = QAction(label, menu)
        a.setCheckable(True)
        a.setChecked(checked)
        a.toggled.connect(slot)
        menu.addAction(a)
        return a

    def _radio(self, menu, items, current, slot):
        group = QActionGroup(menu)
        for label, value in items:
            a = QAction(label, menu)
            a.setCheckable(True)
            a.setChecked(value == current)
            a.triggered.connect(lambda _=False, v=value: slot(v))
            group.addAction(a)
            menu.addAction(a)

    def build_menu(self):
        m = self.menu
        m.clear()
        g, c, ly = CONFIG["general"], CONFIG["card"], CONFIG["lyrics"]

        effects = m.addMenu("Effet")
        current = {"ribbons": "ribbon"}.get(g.get("active_effect"), g.get("active_effect"))
        self._radio(effects, [(e.label, e.key) for e in available_effects()], current, self.set_effect)

        inten = m.addMenu("Intensité")
        cur_i = min(INTENSITIES, key=lambda x: abs(x[1] - float(g.get("intensity", 1.0))))[1]
        self._radio(inten, INTENSITIES, cur_i, lambda v: set_option("general", "intensity", v))

        fps = m.addMenu("Images par seconde")
        self._radio(fps, [(str(n), n) for n in FPS_CHOICES], int(g.get("fps", 30)), self.set_fps)

        m.addSeparator()
        self._check(m, "Afficher la carte", c.get("visible", True), self.set_card_visible)
        self._check(m, "Carte au premier plan", c.get("always_on_top", True), self.set_card_on_top)
        a = QAction("Replacer la carte en bas à droite", m)
        a.triggered.connect(self.reset_card_position)
        m.addAction(a)
        m.addSeparator()
        self._check(m, "Paroles", ly.get("enabled", True), self.set_lyrics)
        self._check(m, "Paroles sur le fond d'écran", ly.get("on_wallpaper", True),
                    lambda on: set_option("lyrics", "on_wallpaper", on))
        m.addSeparator()
        self._check(m, "Démarrer avec Windows", autostart.is_enabled(), autostart.set_enabled)
        for label, slot in (("Recharger la config", self.reload_config),
                            ("Éditer la config", lambda: subprocess.Popen(["notepad.exe", CONFIG_PATH])),
                            ("Ouvrir le journal", lambda: os.startfile(LOG_PATH))):
            a = QAction(label, m)
            a.triggered.connect(slot)
            m.addAction(a)
        m.addSeparator()
        q = QAction("Quitter", m)
        q.triggered.connect(self.app.quit)
        m.addAction(q)

    # --- settings actions ---
    def set_effect(self, key):
        set_option("general", "active_effect", key)
        for v in self.visualizers:
            v.set_effect(key)

    def set_fps(self, n):
        set_option("general", "fps", n)
        for v in self.visualizers:
            v.check_state()

    def set_card_visible(self, on):
        set_option("card", "visible", on)
        if on:
            self.playback.last_playing_time = time.monotonic()  # don't auto-hide right away

    def set_card_on_top(self, on):
        set_option("card", "always_on_top", on)
        self.card.apply_window_flags()

    def reset_card_position(self):
        CONFIG["card"]["x"] = CONFIG["card"]["y"] = None
        save_config()
        self.card.restore_position()

    def set_lyrics(self, on):
        set_option("lyrics", "enabled", on)
        self.lyrics.set_enabled(on)

    def reload_config(self):
        mode = CONFIG["general"].get("wallpaper_mode")
        load_config()
        self.card.apply_text_style()
        self.card.apply_window_flags()
        self.card.restore_position()
        self.lyrics.set_enabled(CONFIG["lyrics"].get("enabled", True))
        if CONFIG["general"].get("wallpaper_mode") != mode:
            self.rebuild_visualizers("mode changé")
        else:
            for v in self.visualizers:
                v.set_effect(CONFIG["general"].get("active_effect", "ribbon"))
        self.build_menu()
        log.info("Configuration rechargée")

    def shutdown(self):
        log.info("Arrêt...")
        self.audio.stop()
        self.worker.stop()
        self.audio.wait(3000)
        self.bridge.wait(3000)
        embedded = any(v.embedded for v in self.visualizers)
        for v in self.visualizers:
            v.release()
        self.destroy_visualizers()
        self.tray.hide()
        if embedded:
            desktop.refresh_desktop_wallpaper()


def run():
    # Only one WallMusic at a time (autostart + manual launch...). Checked before opening the log.
    mutex = win32event.CreateMutex(None, False, "WallMusic_single_instance")
    if win32api.GetLastError() == winerror.ERROR_ALREADY_EXISTS:
        return 0
    setup_logging()
    load_config()
    app = QApplication(sys.argv)
    app.setQuitOnLastWindowClosed(False)
    ctrl = MainController(app)
    app.aboutToQuit.connect(ctrl.shutdown)
    rc = app.exec_()
    del mutex
    return rc
