import sys
import asyncio
import copy
import json
import logging
import math
import os
import random
import subprocess
import time
from collections import deque
from datetime import datetime, timezone
from io import BytesIO

import numpy as np
import pyaudiowpatch as pyaudio
import win32api
import win32con
import win32gui
from PIL import Image

logging.basicConfig(level=logging.INFO, format="%(asctime)s [%(levelname)s] %(message)s", datefmt="%H:%M:%S")
log = logging.getLogger("wallmusic")

# --- AUDIO CONTROL (PYCAW) ---
try:
    from ctypes import cast, POINTER
    from comtypes import CLSCTX_ALL, CoInitialize
    from pycaw.pycaw import AudioUtilities, IAudioEndpointVolume

    VOLUME_AVAILABLE = True
except ImportError:
    VOLUME_AVAILABLE = False
    log.warning("Pour le volume, installez : pip install pycaw comtypes")

from PyQt5.QtWidgets import (QApplication, QWidget, QVBoxLayout, QHBoxLayout, QLabel,
                             QSystemTrayIcon, QMenu, QAction, QPushButton, QSlider)
from PyQt5.QtCore import Qt, QThread, pyqtSignal, QObject, QTimer, QPointF
from PyQt5.QtGui import (QPainter, QColor, QBrush, QPixmap, QLinearGradient, QRadialGradient,
                         QPen, QPainterPath, QIcon, QFontDatabase)
from winsdk.windows.media.control import (
    GlobalSystemMediaTransportControlsSessionManager as MediaManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus)
from winsdk.windows.storage.streams import DataReader

# --- CONFIGURATION ---
BASE_DIR = os.path.dirname(os.path.abspath(__file__))
CONFIG_PATH = os.path.join(BASE_DIR, "config.json")
FONTS_DIR = os.path.join(BASE_DIR, "Fonts")

DEFAULT_CONFIG = {
    "general": {
        "active_effect": "ribbon",   # "ribbon" or "lava"
        "wallpaper_mode": "desktop"  # "desktop" = behind the icons, "window" = bottom-most window
    },
    "text": {
        "title_size": 32,
        "artist_size": 20,
        "font_family_title": "Segoe UI Semibold",
        "font_family_artist": "Segoe UI"
    }
}
CONFIG = copy.deepcopy(DEFAULT_CONFIG)


def load_config():
    """Rebuild CONFIG from the defaults + config.json (keys removed from the file fall back to defaults)."""
    global CONFIG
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
    else:
        try:
            with open(CONFIG_PATH, "w", encoding="utf-8") as f:
                json.dump(new_conf, f, indent=4)
        except Exception as e:
            log.error("Impossible de créer config.json : %s", e)
    CONFIG = new_conf


load_config()

CHUNK = 1024
FFT_SIZE = 2048


def default_palette():
    return {
        "bg": QColor(15, 20, 30),
        "main": QColor(30, 30, 40),
        "highlight": QColor(255, 255, 255),
        "shadow": QColor(0, 20, 50),
        "accent": QColor(80, 120, 200)
    }


def load_bundled_fonts():
    if not os.path.isdir(FONTS_DIR):
        return
    for name in os.listdir(FONTS_DIR):
        if name.lower().endswith((".ttf", ".otf")):
            fid = QFontDatabase.addApplicationFont(os.path.join(FONTS_DIR, name))
            if fid >= 0:
                log.info("Police chargée : %s", ", ".join(QFontDatabase.applicationFontFamilies(fid)))


# --- MEDIA CONTROLS ---
def send_media_key(key_code):
    win32api.keybd_event(key_code, 0, 0, 0)
    win32api.keybd_event(key_code, 0, win32con.KEYEVENTF_KEYUP, 0)


# --- PALETTE ---
def _vivid(c, min_s=0.35, min_v=0.45):
    h, s, v, _ = c.getHsvF()
    return QColor.fromHsvF(max(h, 0.0), max(s, min_s) if s > 0.05 else s, max(v, min_v))


def get_palette_from_image(image_bytes):
    """Pick a dominant colour and a contrasting accent instead of a muddy 1x1 average."""
    try:
        img = Image.open(BytesIO(image_bytes)).convert("RGB")
        img.thumbnail((64, 64))
        q = img.quantize(colors=6, method=Image.Quantize.MEDIANCUT)
        raw_pal = q.getpalette()
        colors = []
        for count, idx in sorted(q.getcolors(), reverse=True):
            c = QColor(*raw_pal[idx * 3: idx * 3 + 3])
            colors.append((count, c))
        if not colors:
            return default_palette()

        # Main: frequent AND colourful. Accent: most different hue among the rest.
        def score(item):
            count, c = item
            return count * (0.25 + c.hsvSaturationF()) * (0.3 + c.valueF())

        main = max(colors, key=score)[1]
        mh = main.hsvHueF()
        others = [c for _, c in colors if c != main]

        def hue_dist(c):
            if c.hsvHueF() < 0 or mh < 0:
                return c.hsvSaturationF() * 0.5
            d = abs(c.hsvHueF() - mh)
            return min(d, 1 - d) + c.hsvSaturationF() * 0.3

        accent = max(others, key=hue_dist) if others else main.lighter(130)
        main, accent = _vivid(main), _vivid(accent, 0.4, 0.6)
        return {
            "bg": main.darker(450),
            "main": main,
            "highlight": main.lighter(170),
            "shadow": main.darker(150),
            "accent": accent
        }
    except Exception as e:
        log.warning("Palette impossible à extraire : %s", e)
        return default_palette()


# --- AUDIO STATE (smoothed, GUI thread) ---
class AudioState:
    """Receives raw analysis from the audio thread, exposes smoothed values to the effects."""

    def __init__(self):
        self.level = self.bass = self.mid = self.treble = 0.0
        self.beat = 0.0  # 1.0 on a beat, decays to 0
        self._target = {"level": 0.0, "bass": 0.0, "mid": 0.0, "treble": 0.0}
        self._last_rx = 0.0

    def on_data(self, d):
        self._target = d
        self._last_rx = time.monotonic()
        if d.get("beat"):
            self.beat = 1.0

    def tick(self, dt):
        # WASAPI loopback delivers nothing during silence: fade out instead of freezing.
        if time.monotonic() - self._last_rx > 0.25:
            self._target = {"level": 0.0, "bass": 0.0, "mid": 0.0, "treble": 0.0}
        attack = 1 - math.exp(-dt / 0.03)
        release = 1 - math.exp(-dt / 0.25)
        for k in ("level", "bass", "mid", "treble"):
            cur, tgt = getattr(self, k), self._target.get(k, 0.0)
            setattr(self, k, cur + (tgt - cur) * (attack if tgt > cur else release))
        self.beat *= math.exp(-dt / 0.18)


AUDIO = AudioState()


# --- PARTICULES ---
class ParticleSystem:
    class Particle:
        def __init__(self, w, h):
            self.flash_val = 0.0
            self.reset(w, h)
            self.y = random.randint(0, h)
            self.opacity = random.randint(0, 150)

        def reset(self, w, h):
            self.x = random.randint(0, w)
            self.y = h + random.randint(10, 100)
            self.size = random.randint(2, 5)
            self.speed = random.uniform(0.5, 1.5)
            self.opacity = 0
            self.fade_in = True
            self.base_opacity = random.randint(30, 120)
            self.flash_val = 0.0
            self.sensitivity = random.uniform(0.6, 1.4)

        def update(self, w, h, f, audio):
            self.y -= self.speed * (1 + audio.level * 3 + audio.treble) * f
            self.x += math.sin(self.y * 0.01) * 0.5 * f
            if self.fade_in:
                self.opacity += 2 * f
                if self.opacity >= self.base_opacity: self.fade_in = False
            elif self.y < 0:
                self.opacity -= 2 * f

            if self.y < -50 or self.opacity <= 0:
                self.reset(w, h)

            target_flash = (audio.treble * 120 + audio.beat * 220) * self.sensitivity
            k = 0.2 if target_flash > self.flash_val else 0.05
            self.flash_val += (target_flash - self.flash_val) * min(1.0, k * f)

    def __init__(self, count, w, h):
        self.w, self.h = w, h
        self.particles = [self.Particle(w, h) for _ in range(count)]

    def update(self, f, audio):
        for pt in self.particles:
            pt.update(self.w, self.h, f, audio)

    def draw(self, p):
        p.setPen(Qt.NoPen)
        for pt in self.particles:
            alpha = min(255, max(0, int(pt.opacity + pt.flash_val)))
            p.setBrush(QColor(255, 255, 255, alpha))
            radius = pt.size * (1.0 + pt.flash_val / 150.0)
            p.drawEllipse(QPointF(pt.x, pt.y), radius, radius)


# --- EFFETS VISUELS ---
# update(f, audio): advance the simulation; f = elapsed time in units of 20 ms frames.
# draw(p, pal, audio): paint only, no state change.
class VisualizerEffect:
    def __init__(self, w, h): self.w, self.h = w, h

    def update(self, f, audio): pass

    def draw(self, p, pal, audio): pass


class RibbonEffect(VisualizerEffect):
    class Ribbon:
        def __init__(self, h, i, t):
            s = h / t
            self.by = (i * s) + (s / 2)
            self.amp = random.randint(50, 150)
            self.fr = random.uniform(0.002, 0.005)
            self.sp = random.uniform(0.01, 0.03)
            self.ph = random.uniform(0, 6.28)
            self.mfr = random.uniform(0.001, 0.003)
            self.bass_weight = random.uniform(0.4, 1.0)

        def get_path(self, w, amp_scale):
            amp = self.amp * amp_scale
            p = QPainterPath()
            p.moveTo(-50, self.by)
            for x in range(-50, int(w) + 100, 40):
                o = math.sin(x * self.fr + self.ph) * amp + math.cos(x * self.mfr - self.ph) * 50
                p.lineTo(x, self.by + o)
            for x in range(int(w) + 100, -50, -40):
                th = 120 + math.sin(x * 0.005) * 60
                o = math.sin(x * self.fr + self.ph) * amp + math.cos(x * self.mfr - self.ph) * 50
                p.lineTo(x, self.by + o + th)
            p.closeSubpath()
            return p

    def __init__(self, w, h):
        super().__init__(w, h)
        self.ribbons = [self.Ribbon(h, i, 12) for i in range(15)]

    def update(self, f, audio):
        for r in self.ribbons:
            r.ph += r.sp * (1 + audio.level + audio.mid * 2) * f

    def draw(self, p, pal, audio):
        p.fillRect(0, 0, self.w, self.h, pal["bg"])
        cm = QColor(pal["main"]); cm.setAlpha(160)
        cl = QColor(pal["highlight"]); cl.setAlpha(min(255, int(200 + 55 * audio.beat)))
        cs = QColor(pal["shadow"]); cs.setAlpha(120)
        ct = QColor(pal["main"]); ct.setAlpha(0)
        p.setPen(Qt.NoPen)
        for r in self.ribbons:
            path = r.get_path(self.w, 1.0 + audio.bass * 0.7 * r.bass_weight)
            g = QLinearGradient(0, r.by - 100, 0, r.by + 100)
            g.setColorAt(0, ct)
            g.setColorAt(0.3, cm)
            g.setColorAt(0.45, cl)
            g.setColorAt(0.6, cm)
            g.setColorAt(1, cs)
            p.setBrush(QBrush(g))
            p.drawPath(path)


class LavaEffect(VisualizerEffect):
    class Blob:
        def __init__(self, w, h):
            self.x, self.y, self.r = random.randint(0, w), random.randint(0, h), random.randint(w // 5, w // 3)
            self.dx, self.dy, self.phase = random.uniform(-0.5, 0.5), random.uniform(-0.5, 0.5), random.uniform(0, 6.28)

        def update(self, w, h, s, f):
            self.x += self.dx * s * f
            self.y += self.dy * s * f
            self.phase += 0.05 * f
            if self.x < -self.r or self.x > w + self.r: self.dx = -self.dx
            if self.y < -self.r or self.y > h + self.r: self.dy = -self.dy

    def __init__(self, w, h):
        super().__init__(w, h)
        self.blobs = [self.Blob(w, h) for _ in range(6)]

    def update(self, f, audio):
        speed = 1 + audio.level + audio.mid * 3
        for b in self.blobs:
            b.update(self.w, self.h, speed, f)

    def draw(self, p, pal, audio):
        p.fillRect(0, 0, self.w, self.h, pal["bg"])
        p.setCompositionMode(QPainter.CompositionMode_Screen)
        p.setPen(Qt.NoPen)
        c1 = QColor(pal["main"]); c1.setAlpha(min(255, int(120 + 80 * audio.beat)))
        c2 = QColor(pal["accent"]); c2.setAlpha(40 + int(40 * audio.bass))
        c3 = QColor(pal["bg"]); c3.setAlpha(0)
        for b in self.blobs:
            r = (b.r + math.sin(b.phase) * 20) * (1 + audio.bass * 0.25)
            g = QRadialGradient(b.x, b.y, r)
            g.setColorAt(0, c1)
            g.setColorAt(0.6, c2)
            g.setColorAt(1, c3)
            p.setBrush(QBrush(g))
            p.drawEllipse(QPointF(b.x, b.y), r, r)
        p.setCompositionMode(QPainter.CompositionMode_SourceOver)


EFFECTS = {"ribbon": RibbonEffect, "ribbons": RibbonEffect, "lava": LavaEffect}


# --- THREADS ---
class AudioThread(QThread):
    """WASAPI loopback capture + FFT analysis. Emits ~43 dicts/s while sound is playing."""
    audio_signal = pyqtSignal(dict)

    NO_DATA_REOPEN_S = 5.0  # no data for this long: device may have changed, reopen the default one

    def __init__(self):
        super().__init__()
        self._running = True

    def stop(self):
        self._running = False

    def _open(self, pa):
        d = pa.get_default_wasapi_loopback()
        log.info("Capture audio : %s (%d Hz, %d canaux)", d["name"], int(d["defaultSampleRate"]),
                 d["maxInputChannels"])
        s = pa.open(format=pyaudio.paInt16, channels=d["maxInputChannels"], rate=int(d["defaultSampleRate"]),
                    input=True, input_device_index=d["index"], frames_per_buffer=CHUNK)
        return s, int(d["defaultSampleRate"]), d["maxInputChannels"]

    def run(self):
        while self._running:
            pa = pyaudio.PyAudio()  # recreated each time so PortAudio sees new devices
            stream = None
            try:
                stream, rate, channels = self._open(pa)
                self._capture(stream, rate, channels)
            except Exception as e:
                log.warning("Erreur audio, nouvelle tentative : %s", e)
                self.msleep(1000)
            finally:
                try:
                    if stream is not None:
                        stream.stop_stream()
                        stream.close()
                except Exception:
                    pass
                pa.terminate()

    def _capture(self, stream, rate, channels):
        freqs = np.fft.rfftfreq(FFT_SIZE, 1.0 / rate)
        bands = {
            "bass": (freqs >= 20) & (freqs < 150),
            "mid": (freqs >= 150) & (freqs < 2000),
            "treble": (freqs >= 2000) & (freqs < 10000),
        }
        window = np.hanning(FFT_SIZE).astype(np.float32)
        buf = np.zeros(FFT_SIZE, dtype=np.float32)
        peaks = {"level": 1e-3, "bass": 1e-3, "mid": 1e-3, "treble": 1e-3}
        peak_floor = {"level": 0.01, "bass": 0.5, "mid": 0.2, "treble": 0.05}
        bass_hist = deque(maxlen=43)
        last_beat = -1.0
        audio_t = 0.0  # audio clock in seconds (independent of processing speed)
        last_data = time.monotonic()

        while self._running:
            if stream.get_read_available() < CHUNK:
                if time.monotonic() - last_data > self.NO_DATA_REOPEN_S:
                    return  # silence or dead device: reopen on the current default device
                self.msleep(5)
                continue
            raw = np.frombuffer(stream.read(CHUNK, exception_on_overflow=False), dtype=np.int16)
            last_data = time.monotonic()
            audio_t += CHUNK / rate

            mono = raw.reshape(-1, channels).mean(axis=1).astype(np.float32) / 32768.0
            buf = np.roll(buf, -len(mono))
            buf[-len(mono):] = mono

            rms = float(np.sqrt(np.mean(mono ** 2)))
            if rms < 1e-4:  # digital silence
                self.audio_signal.emit({"level": 0.0, "bass": 0.0, "mid": 0.0, "treble": 0.0, "beat": False})
                continue

            spec = np.abs(np.fft.rfft(buf * window))
            vals = {"level": rms}
            for name, mask in bands.items():
                vals[name] = float(np.sqrt(np.mean(spec[mask] ** 2)))

            # Auto-gain: divide by a decaying peak (halves in ~3 s), with a floor so noise stays small.
            out = {}
            for k, v in vals.items():
                peaks[k] = max(v, peaks[k] * 0.995, peak_floor[k])
                out[k] = min(1.0, v / peaks[k])

            # Beat: bass energy clearly above its average over the last second.
            avg = (sum(bass_hist) / len(bass_hist)) if bass_hist else 0.0
            bass_hist.append(vals["bass"])
            beat = (len(bass_hist) > 10 and vals["bass"] > avg * 1.5 and out["bass"] > 0.35
                    and audio_t - last_beat > 0.25)
            if beat:
                last_beat = audio_t
            out["beat"] = beat
            self.audio_signal.emit(out)


def _to_utc(dt):
    if dt.tzinfo is None:
        return dt.replace(tzinfo=timezone.utc)
    return dt


class MediaWorker(QObject):
    data_signal = pyqtSignal(dict)
    palette_signal = pyqtSignal(dict)

    def __init__(self):
        super().__init__()
        self._running = True

    def stop(self):
        self._running = False

    @staticmethod
    def _timeline(sess, playing):
        """Returns (position_s, duration_s), position extrapolated since the app's last update."""
        try:
            tl = sess.get_timeline_properties()
            start = tl.start_time.total_seconds()
            dur = tl.end_time.total_seconds() - start
            if dur <= 0:
                return 0.0, 0.0
            pos = tl.position.total_seconds() - start
            if playing:
                try:
                    pos += (datetime.now(timezone.utc) - _to_utc(tl.last_updated_time)).total_seconds()
                except Exception:
                    pass
            return max(0.0, min(pos, dur)), dur
        except Exception:
            return 0.0, 0.0

    async def _read_thumbnail(self, info):
        st = await info.thumbnail.open_read_async()
        buf = bytearray(st.size)
        r = DataReader(st.get_input_stream_at(0))
        await r.load_async(st.size)
        r.read_bytes(buf)
        return bytes(buf)

    async def loop(self):
        mgr = None
        last_key = None
        while self._running:
            try:
                if mgr is None:
                    mgr = await MediaManager.request_async()
                # Asked every time so switching apps (Spotify -> browser...) is followed.
                sess = mgr.get_current_session()
                info = await sess.try_get_media_properties_async() if sess else None
                if not info:
                    if last_key is not None:
                        self.palette_signal.emit(default_palette())
                    last_key = None
                    self.data_signal.emit({"playing": False, "t": "En attente", "a": "", "c": None,
                                           "pos": 0.0, "dur": 0.0})
                else:
                    playing = sess.get_playback_info().playback_status == PlaybackStatus.PLAYING
                    pos, dur = self._timeline(sess, playing)
                    d = {"t": info.title, "a": info.artist, "playing": playing, "pos": pos, "dur": dur}
                    key = (info.title, info.artist, sess.source_app_user_model_id)
                    if key != last_key:
                        last_key = key
                        thumb = None
                        if info.thumbnail:
                            try:
                                thumb = await self._read_thumbnail(info)
                            except Exception as e:
                                log.warning("Pochette illisible : %s", e)
                        d["c"] = thumb
                        self.palette_signal.emit(get_palette_from_image(thumb) if thumb else default_palette())
                        log.info("Lecture : %s - %s", info.artist, info.title)
                    else:
                        d["keep_cover"] = True
                    self.data_signal.emit(d)
            except Exception as e:
                log.warning("Erreur média : %s", e)
                mgr = None
            await asyncio.sleep(0.5)


class AsyncBridge(QThread):
    def __init__(self, w):
        super().__init__()
        self.w = w

    def run(self):
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        try:
            loop.run_until_complete(self.w.loop())
        finally:
            loop.close()


# --- CUSTOM BUTTONS ---
class MediaButton(QPushButton):
    def __init__(self, icon_name, parent=None):
        super().__init__(parent)
        self.setFixedSize(64, 64)
        self.setCursor(Qt.PointingHandCursor)
        self.icon_name = icon_name
        self.setStyleSheet("background: transparent; border: none;")

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        if self.underMouse():
            p.setBrush(QColor(255, 255, 255, 40))
            p.setPen(Qt.NoPen)
            p.drawEllipse(0, 0, 64, 64)

        white = QColor(255, 255, 255)
        p.setPen(Qt.NoPen)
        p.setBrush(white)
        path = QPainterPath()
        if self.icon_name == "play":
            path.moveTo(24, 16); path.lineTo(48, 32); path.lineTo(24, 48)
        elif self.icon_name == "pause":
            p.drawRect(20, 16, 8, 32)
            p.drawRect(36, 16, 8, 32)
        elif self.icon_name == "next":
            path.moveTo(20, 16); path.lineTo(40, 32); path.lineTo(20, 48)
            p.drawRect(42, 16, 5, 32)
        elif self.icon_name == "prev":
            path.moveTo(44, 16); path.lineTo(24, 32); path.lineTo(44, 48)
            p.drawRect(18, 16, 5, 32)
        if not path.isEmpty():
            path.closeSubpath()
            p.fillPath(path, white)


# --- WIDGET SMART CARD ---
class SmartCard(QWidget):
    def __init__(self):
        super().__init__()
        self.setWindowFlags(Qt.FramelessWindowHint | Qt.Tool | Qt.WindowStaysOnTopHint)
        self.setAttribute(Qt.WA_TranslucentBackground)

        self.W, self.H = 840, 240
        self.setGeometry(0, 0, self.W, self.H)

        self.bg_color = QColor(30, 30, 40)
        self.target_bg = QColor(30, 30, 40)
        self.pos_s, self.dur_s, self.playing, self.rx_time = 0.0, 0.0, False, time.monotonic()

        self.init_volume_control()
        self.init_layout()
        self.apply_text_style()

        self.ui_timer = QTimer(self)
        self.ui_timer.timeout.connect(self.animate_ui)
        self.ui_timer.start(30)
        self.vol_timer = QTimer(self)
        self.vol_timer.timeout.connect(self.sync_volume)
        self.vol_timer.start(1000)
        self.show()

    def init_volume_control(self):
        self.volume_interface = None
        if not VOLUME_AVAILABLE:
            return
        try:
            CoInitialize()
            speakers = AudioUtilities.GetSpeakers()
            if hasattr(speakers, "EndpointVolume"):  # pycaw >= 2024
                self.volume_interface = speakers.EndpointVolume
            else:  # older pycaw
                interface = speakers.Activate(IAudioEndpointVolume._iid_, CLSCTX_ALL, None)
                self.volume_interface = cast(interface, POINTER(IAudioEndpointVolume))
            log.info("Contrôle du volume OK")
        except Exception as e:
            log.error("Erreur volume : %s", e)

    def init_layout(self):
        main_layout = QHBoxLayout(self)
        main_layout.setContentsMargins(30, 20, 40, 20)
        main_layout.setSpacing(30)

        self.cover = QLabel()
        self.cover.setFixedSize(180, 180)
        self.cover.setStyleSheet("background: transparent;")

        right_layout = QVBoxLayout()
        right_layout.setSpacing(8)

        self.lbl_title = QLabel("En attente")
        self.lbl_artist = QLabel("")

        controls_layout = QHBoxLayout()
        controls_layout.setAlignment(Qt.AlignLeft)
        controls_layout.setSpacing(20)

        self.btn_prev = MediaButton("prev")
        self.btn_prev.clicked.connect(lambda: send_media_key(win32con.VK_MEDIA_PREV_TRACK))
        self.btn_play = MediaButton("play")
        self.btn_play.clicked.connect(lambda: send_media_key(win32con.VK_MEDIA_PLAY_PAUSE))
        self.btn_next = MediaButton("next")
        self.btn_next.clicked.connect(lambda: send_media_key(win32con.VK_MEDIA_NEXT_TRACK))
        for b in (self.btn_prev, self.btn_play, self.btn_next):
            controls_layout.addWidget(b)

        self.vol_slider = QSlider(Qt.Horizontal)
        self.vol_slider.setFixedWidth(160)
        self.vol_slider.setRange(0, 100)
        self.sync_volume()
        self.vol_slider.valueChanged.connect(self.change_volume)
        self.vol_slider.setStyleSheet("""
            QSlider::groove:horizontal { height: 8px; background: rgba(255,255,255,50); border-radius: 4px; }
            QSlider::handle:horizontal { background: white; width: 20px; height: 20px; margin: -6px 0; border-radius: 10px; }
            QSlider::sub-page:horizontal { background: white; border-radius: 4px; }
        """)
        controls_layout.addSpacing(30)
        controls_layout.addWidget(self.vol_slider)

        right_layout.addStretch()
        right_layout.addWidget(self.lbl_title)
        right_layout.addWidget(self.lbl_artist)
        right_layout.addSpacing(15)
        right_layout.addLayout(controls_layout)
        right_layout.addStretch()

        main_layout.addWidget(self.cover)
        main_layout.addLayout(right_layout)

    def apply_text_style(self):
        t = CONFIG["text"]
        self.lbl_title.setStyleSheet(
            f"color: white; font-family: '{t['font_family_title']}'; font-size: {t['title_size']}px; font-weight: 600;")
        self.lbl_artist.setStyleSheet(
            f"color: rgba(255,255,255,180); font-family: '{t['font_family_artist']}'; font-size: {t['artist_size']}px;")

    def sync_volume(self):
        """Follow volume changes made elsewhere (keyboard keys, Windows mixer...)."""
        if not self.volume_interface or self.vol_slider.isSliderDown():
            return
        try:
            v = int(round(self.volume_interface.GetMasterVolumeLevelScalar() * 100))
            if v != self.vol_slider.value():
                self.vol_slider.blockSignals(True)
                self.vol_slider.setValue(v)
                self.vol_slider.blockSignals(False)
        except Exception as e:
            log.debug("Lecture volume impossible : %s", e)

    def change_volume(self, value):
        if self.volume_interface:
            try:
                self.volume_interface.SetMasterVolumeLevelScalar(value / 100, None)
            except Exception as e:
                log.warning("Réglage volume impossible : %s", e)

    def update_content(self, d):
        self.playing = d.get("playing", False)
        self.btn_play.icon_name = "pause" if self.playing else "play"
        self.btn_play.update()
        self.pos_s, self.dur_s, self.rx_time = d.get("pos", 0.0), d.get("dur", 0.0), time.monotonic()

        if "t" in d:
            self.lbl_title.setText(d["t"] or "")
            self.lbl_artist.setText(d["a"] or "")
            if not d.get("keep_cover", False):
                if d.get("c"):
                    pix = QPixmap()
                    pix.loadFromData(d["c"])
                    s = 180
                    rounded = QPixmap(s, s)
                    rounded.fill(Qt.transparent)
                    p = QPainter(rounded)
                    p.setRenderHint(QPainter.Antialiasing)
                    path = QPainterPath()
                    path.addRoundedRect(0, 0, s, s, 24, 24)
                    p.setClipPath(path)
                    p.drawPixmap(0, 0, pix.scaled(s, s, Qt.KeepAspectRatioByExpanding, Qt.SmoothTransformation))
                    p.end()
                    self.cover.setPixmap(rounded)
                else:
                    self.cover.clear()

    def update_bg_color(self, palette):
        self.target_bg = QColor(palette["main"])

    def progress(self):
        if self.dur_s <= 0:
            return None
        pos = self.pos_s + ((time.monotonic() - self.rx_time) if self.playing else 0.0)
        return max(0.0, min(1.0, pos / self.dur_s))

    def animate_ui(self):
        r = int(self.bg_color.red() * 0.9 + self.target_bg.red() * 0.1)
        g = int(self.bg_color.green() * 0.9 + self.target_bg.green() * 0.1)
        b = int(self.bg_color.blue() * 0.9 + self.target_bg.blue() * 0.1)
        self.bg_color = QColor(r, g, b)
        self.update()

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        bg = QColor(self.bg_color)
        bg.setAlpha(200)
        p.setBrush(bg)
        p.setPen(QPen(QColor(255, 255, 255, 40), 2))
        path = QPainterPath()
        path.addRoundedRect(1, 1, self.width() - 2, self.height() - 2, 40, 40)
        p.drawPath(path)

        prog = self.progress()
        if prog is not None:
            bar_y = self.height() - 5
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(255, 255, 255, 50))
            p.drawRect(40, bar_y, self.width() - 80, 3)
            p.setBrush(QColor(255, 255, 255))
            p.drawRect(40, bar_y, int((self.width() - 80) * prog), 3)


# --- DESKTOP (WALLPAPER) INTEGRATION ---
def find_wallpaper_host():
    """
    Returns (parent_hwnd, insert_after_hwnd) to put a window behind the desktop icons, or None.
    Classic Windows 10/11: a WorkerW is created behind the icons when Progman gets message 0x052C.
    Windows 11 24H2+: the WorkerW is a child of Progman; the window goes into Progman, under SHELLDLL_DefView.
    """
    progman = win32gui.FindWindow("Progman", None)
    if not progman:
        return None
    try:
        win32gui.SendMessageTimeout(progman, 0x052C, 0xD, 0x1, win32con.SMTO_NORMAL, 1000)
        win32gui.SendMessageTimeout(progman, 0x052C, 0, 0, win32con.SMTO_NORMAL, 1000)
    except Exception as e:
        log.warning("Progman ne répond pas : %s", e)

    # 24H2+ layout
    defview = win32gui.FindWindowEx(progman, 0, "SHELLDLL_DefView", None)
    child_worker = win32gui.FindWindowEx(progman, 0, "WorkerW", None)
    if defview and child_worker:
        return progman, defview

    # Classic layout: the WorkerW right after the top-level window that holds SHELLDLL_DefView
    found = []

    def enum(hwnd, _):
        if win32gui.FindWindowEx(hwnd, 0, "SHELLDLL_DefView", None):
            w = win32gui.FindWindowEx(0, hwnd, "WorkerW", None)
            if w:
                found.append(w)
        return True

    win32gui.EnumWindows(enum, None)
    if found:
        return found[0], None
    return None


def refresh_desktop_wallpaper():
    """Make Explorer redraw the normal wallpaper (removes the last frame after quitting)."""
    try:
        path = win32gui.SystemParametersInfo(win32con.SPI_GETDESKWALLPAPER)
        win32gui.SystemParametersInfo(win32con.SPI_SETDESKWALLPAPER, path, 0)
    except Exception as e:
        log.debug("Rafraîchissement du fond impossible : %s", e)


def foreground_covers(screen_rect):
    """True when the foreground window is fullscreen or maximized on this screen (wallpaper hidden)."""
    try:
        fg = win32gui.GetForegroundWindow()
        if not fg or win32gui.GetClassName(fg) in ("Progman", "WorkerW", "Shell_TrayWnd"):
            return False
        l, t, r, b = win32gui.GetWindowRect(fg)
        cx, cy = (l + r) // 2, (t + b) // 2
        if not screen_rect.contains(cx, cy):
            return False
        if win32gui.IsZoomed(fg):
            return True
        return (l <= screen_rect.left() and t <= screen_rect.top()
                and r >= screen_rect.right() + 1 and b >= screen_rect.bottom() + 1)
    except Exception:
        return False


# --- FOND VISUALIZER ---
class BackgroundVisualizer(QWidget):
    FPS_PLAYING, FPS_IDLE, FPS_HIDDEN = 50, 25, 2

    def __init__(self, screen):
        super().__init__()
        self.screen_rect = screen.geometry()
        self.w, self.h = self.screen_rect.width(), self.screen_rect.height()
        self.setWindowFlags(Qt.FramelessWindowHint | Qt.Tool | Qt.WindowStaysOnBottomHint)
        # Opaque: the effect paints the full background, a layered (translucent) window would cost a lot.
        self.setAttribute(Qt.WA_OpaquePaintEvent)
        self.setAttribute(Qt.WA_NoSystemBackground)
        self.setAttribute(Qt.WA_TransparentForMouseEvents)
        self.setGeometry(self.screen_rect)
        self.palette_now, self.target_palette = default_palette(), default_palette()
        self.load_effect()
        self.particles = ParticleSystem(30, self.w, self.h)
        self.playing = False
        self.embedded = False
        self.last_t = time.monotonic()

        self.timer = QTimer(self)
        self.timer.setTimerType(Qt.PreciseTimer)
        self.timer.timeout.connect(self.animate)
        self.timer.start(1000 // self.FPS_PLAYING)
        self.check_timer = QTimer(self)
        self.check_timer.timeout.connect(self.check_state)
        self.check_timer.start(1000)
        self.show()

        if CONFIG["general"].get("wallpaper_mode", "desktop") == "desktop":
            self.embed_in_desktop()
        if not self.embedded:
            self.push_to_bottom()

    def embed_in_desktop(self):
        host = find_wallpaper_host()
        if not host:
            log.warning("Impossible de trouver le bureau, mode fenêtre utilisé")
            return
        parent, insert_after = host
        hwnd = int(self.winId())
        if insert_after:  # 24H2+: Progman composes its children, the window must be layered
            ex = win32gui.GetWindowLong(hwnd, win32con.GWL_EXSTYLE)
            win32gui.SetWindowLong(hwnd, win32con.GWL_EXSTYLE, ex | win32con.WS_EX_LAYERED)
            win32gui.SetLayeredWindowAttributes(hwnd, 0, 255, win32con.LWA_ALPHA)
        style = win32gui.GetWindowLong(hwnd, win32con.GWL_STYLE)
        win32gui.SetWindowLong(hwnd, win32con.GWL_STYLE, (style & ~win32con.WS_POPUP) | win32con.WS_CHILD)
        win32gui.SetParent(hwnd, parent)
        # Child coordinates are relative to the host, which starts at the virtual-screen origin.
        vx = win32api.GetSystemMetrics(win32con.SM_XVIRTUALSCREEN)
        vy = win32api.GetSystemMetrics(win32con.SM_YVIRTUALSCREEN)
        win32gui.SetWindowPos(hwnd, insert_after or 0, self.screen_rect.x() - vx, self.screen_rect.y() - vy,
                              self.w, self.h,
                              win32con.SWP_NOACTIVATE | win32con.SWP_SHOWWINDOW |
                              (0 if insert_after else win32con.SWP_NOZORDER))
        self.embedded = True
        log.info("Fond animé placé derrière les icônes du bureau (%s)", "24H2+" if insert_after else "classique")

    def push_to_bottom(self):
        try:
            win32gui.SetWindowPos(int(self.winId()), win32con.HWND_BOTTOM, 0, 0, 0, 0,
                                  win32con.SWP_NOMOVE | win32con.SWP_NOSIZE | win32con.SWP_NOACTIVATE)
        except Exception:
            pass

    def load_effect(self):
        mode = CONFIG["general"].get("active_effect", "ribbon")
        self.effect = EFFECTS.get(mode, RibbonEffect)(self.w, self.h)

    def set_playing(self, d):
        self.playing = d.get("playing", False)

    def update_pal(self, p):
        self.target_palette = p

    def check_state(self):
        if not self.embedded:
            self.push_to_bottom()
        if foreground_covers(self.screen_rect):
            fps = self.FPS_HIDDEN
        elif self.playing or AUDIO.level > 0.02:
            fps = self.FPS_PLAYING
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

    def animate(self):
        now = time.monotonic()
        dt = min(0.1, now - self.last_t)
        self.last_t = now
        f = dt / 0.02  # 1.0 = one frame at the original 50 fps
        idle_audio = AUDIO if AUDIO.level > 0.01 else _IdleAudio
        self.effect.update(f, idle_audio)
        self.particles.update(f, AUDIO)
        t = 1 - (1 - 0.05) ** f
        for k in self.palette_now:
            self.palette_now[k] = self.lerp_c(self.palette_now[k], self.target_palette[k], t)
        if self.timer.interval() < 1000 // self.FPS_HIDDEN:
            self.update()

    def paintEvent(self, e):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        self.effect.draw(p, self.palette_now, AUDIO)
        self.particles.draw(p)


class _IdleAudio:
    """Gentle motion when nothing is playing."""
    level, bass, mid, treble, beat = 0.05, 0.0, 0.0, 0.0, 0.0


# --- CONTROLLER ---
class MainController:
    def __init__(self):
        load_bundled_fonts()
        self.visualizers = [BackgroundVisualizer(s) for s in QApplication.screens()]
        self.card = SmartCard()
        screen = QApplication.primaryScreen().geometry()
        self.card.move(screen.x() + screen.width() - self.card.width() - 50,
                       screen.y() + screen.height() - self.card.height() - 100)

        self.audio_timer = QTimer()
        self.audio_timer.timeout.connect(self.tick_audio)
        self.audio_timer.start(15)
        self._audio_t = time.monotonic()

        self.audio = AudioThread()
        self.audio.audio_signal.connect(AUDIO.on_data)
        self.audio.start()

        self.worker = MediaWorker()
        self.worker.data_signal.connect(self.card.update_content)
        self.worker.palette_signal.connect(self.card.update_bg_color)
        for v in self.visualizers:
            self.worker.data_signal.connect(v.set_playing)
            self.worker.palette_signal.connect(v.update_pal)
        self.bridge = AsyncBridge(self.worker)
        self.bridge.start()
        self.setup_tray()

    def tick_audio(self):
        now = time.monotonic()
        AUDIO.tick(now - self._audio_t)
        self._audio_t = now

    def setup_tray(self):
        icon_pix = QPixmap(16, 16)
        icon_pix.fill(Qt.transparent)
        p = QPainter(icon_pix)
        p.setBrush(QColor(0, 255, 255))
        p.setPen(Qt.NoPen)
        p.drawEllipse(0, 0, 16, 16)
        p.end()
        self.tray = QSystemTrayIcon(QIcon(icon_pix), self.card)
        self.tray.setToolTip("WallMusic")
        menu = QMenu()
        reload = QAction("Recharger Config", menu)
        reload.triggered.connect(self.reload_config)
        menu.addAction(reload)
        open_conf = QAction("Editer Config", menu)
        open_conf.triggered.connect(lambda: subprocess.Popen(["notepad.exe", CONFIG_PATH]))
        menu.addAction(open_conf)
        quit_app = QAction("Quitter", menu)
        quit_app.triggered.connect(QApplication.instance().quit)
        menu.addAction(quit_app)
        self.menu = menu
        self.tray.setContextMenu(menu)
        self.tray.show()

    def reload_config(self):
        load_config()
        for v in self.visualizers:
            v.load_effect()
        self.card.apply_text_style()
        log.info("Configuration rechargée")

    def shutdown(self):
        log.info("Arrêt...")
        self.audio.stop()
        self.worker.stop()
        self.audio.wait(3000)
        self.bridge.wait(3000)
        embedded = any(v.embedded for v in self.visualizers)
        for v in self.visualizers:
            v.close()
        self.tray.hide()
        if embedded:
            refresh_desktop_wallpaper()


if __name__ == '__main__':
    app = QApplication(sys.argv)
    app.setQuitOnLastWindowClosed(False)
    ctrl = MainController()
    app.aboutToQuit.connect(ctrl.shutdown)
    sys.exit(app.exec_())
