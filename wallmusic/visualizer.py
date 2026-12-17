import math
import time

from PyQt5.QtCore import QRectF, Qt, QTimer
from PyQt5.QtGui import QColor, QFont, QFontMetrics, QImage, QPainter, QPainterPath, QPen
from PyQt5.QtWidgets import QWidget
import logging

from . import desktop
from .audio import AUDIO, IdleAudio, ScaledAudio
from .config import CONFIG
from .effects import ParticleSystem, effect_class
from .palette import default_palette

TRANSITION_S = 1.2
log = logging.getLogger("wallmusic")


class BackgroundVisualizer(QWidget):
    """Full-screen wallpaper for one screen: effect + particles + track transitions + lyrics."""
    FPS_IDLE, FPS_HIDDEN = 25, 2

    def __init__(self, screen, playback, lyrics, palette=None):
        super().__init__()
        self.playback, self.lyrics = playback, lyrics
        self.screen_rect = screen.geometry()
        self.w, self.h = self.screen_rect.width(), self.screen_rect.height()
        self.setWindowFlags(Qt.FramelessWindowHint | Qt.Tool | Qt.WindowStaysOnBottomHint)
        self.setAttribute(Qt.WA_OpaquePaintEvent)
        self.setAttribute(Qt.WA_NoSystemBackground)
        self.setAttribute(Qt.WA_TransparentForMouseEvents)
        self.setGeometry(self.screen_rect)

        # Effects are drawn on the CPU: on large screens they render at a lower internal resolution,
        # then get upscaled (the lyrics stay at full resolution).
        self.rs = self.render_scale()
        self.ew, self.eh = max(16, int(self.w * self.rs)), max(16, int(self.h * self.rs))
        self.buffer = QImage(self.ew, self.eh, QImage.Format_RGB32) if self.rs < 1.0 else None

        self.palette_now = {k: QColor(v) for k, v in (palette or default_palette()).items()}
        self.target_palette = dict(self.palette_now)
        self.particles = ParticleSystem(30, self.ew, self.eh)
        self.effect = None
        self.set_effect(CONFIG["general"].get("active_effect", "ribbon"), transition=False)

        self.snapshot = None
        self.trans = 0.0
        self.host = None
        self.dead = False
        self.last_t = time.monotonic()

        playback.track_changed.connect(self.on_track_changed)
        playback.palette_changed.connect(self.update_pal)

        self.timer = QTimer(self)
        self.timer.setTimerType(Qt.PreciseTimer)
        self.timer.timeout.connect(self.animate)
        self.timer.start(1000 // self.fps_playing())
        self.check_timer = QTimer(self)
        self.check_timer.timeout.connect(self.check_state)
        self.check_timer.start(1000)
        self.show()

        if CONFIG["general"].get("wallpaper_mode", "desktop") == "desktop":
            # Opacity < 1 makes Qt keep the window layered itself (it strips a style set behind its back);
            # Windows 11 24H2 only draws layered windows inside the desktop.
            self.setWindowOpacity(0.999)
            self.host = desktop.embed_window(int(self.winId()), self.screen_rect)
        if not self.host:
            desktop.push_to_bottom(int(self.winId()))

    @property
    def embedded(self):
        return self.host is not None

    # --- settings ---
    def render_scale(self):
        v = CONFIG["general"].get("render_scale", "auto")
        if isinstance(v, (int, float)):
            return max(0.25, min(1.0, float(v)))
        return 0.5 if self.w * self.h > 3_000_000 else 1.0

    @staticmethod
    def fps_playing():
        return max(10, min(144, int(CONFIG["general"].get("fps", 30))))

    def set_effect(self, key, transition=True):
        if transition and self.effect is not None:
            self.start_transition()
        self.effect = effect_class(key)(self.ew, self.eh)
        self.effect.set_cover(self.playback.cover)

    # --- events ---
    def on_track_changed(self):
        self.start_transition()
        self.effect.set_cover(self.playback.cover)

    def start_transition(self):
        if self.isVisible() and not self.dead:
            self.snapshot = self.grab()
            self.trans = 1.0

    def update_pal(self, p):
        self.target_palette = dict(p)

    def kill(self):
        """Explorer died and took our window with it: stop touching it."""
        self.dead = True
        self.timer.stop()
        self.check_timer.stop()

    def check_state(self):
        if self.dead:
            return
        if not self.embedded:
            desktop.push_to_bottom(int(self.winId()))
        elif desktop.keep_embedded(int(self.winId()), self.host):
            log.info("Position derrière les icônes rétablie")
        if desktop.foreground_covers(self.screen_rect):
            fps = self.FPS_HIDDEN
        elif self.playback.playing or AUDIO.level > 0.02:
            fps = self.fps_playing()
        else:
            fps = self.FPS_IDLE
        interval = 1000 // fps
        if self.timer.interval() != interval:
            self.timer.setInterval(interval)

    @staticmethod
    def lerp_c(c1, c2, t):
        return QColor(int(c1.red() * (1 - t) + c2.red() * t),
                      int(c1.green() * (1 - t) + c2.green() * t),
                      int(c1.blue() * (1 - t) + c2.blue() * t))

    def audio_view(self):
        k = float(CONFIG["general"].get("intensity", 1.0))
        return ScaledAudio(AUDIO if AUDIO.level > 0.01 else IdleAudio, k)

    def animate(self):
        now = time.monotonic()
        dt = min(0.1, now - self.last_t)
        self.last_t = now
        f = dt / 0.02
        audio = self.audio_view()
        self.effect.update(f, audio)
        self.particles.update(f, audio)
        t = 1 - (1 - 0.05) ** f
        for k in self.palette_now:
            self.palette_now[k] = self.lerp_c(self.palette_now[k], self.target_palette[k], t)
        if self.trans > 0:
            self.trans = max(0.0, self.trans - dt / TRANSITION_S)
            if self.trans == 0:
                self.snapshot = None
        if self.timer.interval() < 1000 // self.FPS_HIDDEN:
            self.update()

    # --- painting ---
    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        audio = self.audio_view()
        if self.buffer is not None:
            bp = QPainter(self.buffer)
            bp.setRenderHint(QPainter.Antialiasing)
            self.effect.draw(bp, self.palette_now, audio)
            if self.effect.particles:
                self.particles.draw(bp)
            bp.end()
            p.drawImage(self.rect(), self.buffer)  # plain upscale: smooth scaling costs twice as much
        else:
            self.effect.draw(p, self.palette_now, audio)
            if self.effect.particles:
                self.particles.draw(p)
        if CONFIG["lyrics"].get("enabled", True) and CONFIG["lyrics"].get("on_wallpaper", True):
            self.draw_lyrics(p, audio)
        if self.snapshot is not None and self.trans > 0:
            # Ease-out crossfade from the last frame of the previous track/effect
            p.setOpacity(self.trans * self.trans * (3 - 2 * self.trans))
            p.drawPixmap(0, 0, self.snapshot)
            p.setOpacity(1.0)

    def draw_lyrics(self, p, audio):
        cur = self.lyrics.current()
        if not cur:
            return
        line, nxt, into = cur
        size = int(CONFIG["text"].get("wallpaper_lyrics_size", 46))
        family = CONFIG["text"].get("font_family_lyrics", "Segoe UI Semibold")
        y = self.h * 0.84
        box_w = self.w * 0.8

        if line:
            font = QFont(family)
            font.setPixelSize(size)
            appear = min(1.0, into / 0.35)
            scale = 1.0 + 0.04 * audio.pulse
            self._text(p, line, font, y - (1 - appear) * 12, box_w, int(255 * appear), scale)
        if nxt:
            font2 = QFont(family)
            font2.setPixelSize(max(12, int(size * 0.55)))
            self._text(p, nxt, font2, y + size * 1.1, box_w, 110, 1.0)

    def _text(self, p, text, font, y, box_w, alpha, scale):
        fm = QFontMetrics(font)
        text = fm.elidedText(text, Qt.ElideRight, int(box_w))
        path = QPainterPath()
        path.addText(0, 0, font, text)
        br = path.boundingRect()
        p.save()
        p.translate(self.w / 2, y)
        p.scale(scale, scale)
        p.translate(-br.width() / 2 - br.x(), 0)
        p.setPen(QPen(QColor(0, 0, 0, int(alpha * 0.55)), max(3, font.pixelSize() / 9), Qt.SolidLine,
                      Qt.RoundCap, Qt.RoundJoin))
        p.setBrush(Qt.NoBrush)
        p.drawPath(path)
        p.setPen(Qt.NoPen)
        p.setBrush(QColor(255, 255, 255, alpha))
        p.drawPath(path)
        p.restore()
