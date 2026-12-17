import logging
import time

from PyQt5.QtCore import QPoint, QRect, Qt, QTimer
from PyQt5.QtGui import QColor, QFontMetrics, QPainter, QPainterPath, QPen, QPixmap
from PyQt5.QtWidgets import QApplication, QHBoxLayout, QLabel, QPushButton, QSlider, QVBoxLayout, QWidget

from .config import CONFIG, save_config

log = logging.getLogger("wallmusic")

try:
    from ctypes import POINTER, cast

    from comtypes import CLSCTX_ALL, CoInitialize
    from pycaw.pycaw import AudioUtilities, IAudioEndpointVolume

    VOLUME_AVAILABLE = True
except ImportError:
    VOLUME_AVAILABLE = False
    log.warning("Pour le volume, installez : pip install pycaw comtypes")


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


class SmartCard(QWidget):
    """Floating card: cover, title, artist, current lyric line, media buttons, volume, seekable progress bar.
    Drag it anywhere (position is saved). Hides itself when nothing has played for a while."""
    W, H = 840, 250
    BAR_MARGIN = 40
    BAR_ZONE = 22  # clickable height at the bottom

    def __init__(self, playback, worker, lyrics):
        super().__init__()
        self.playback, self.worker, self.lyrics = playback, worker, lyrics
        self.apply_window_flags()
        self.setAttribute(Qt.WA_TranslucentBackground)
        self.setMouseTracking(True)
        self.resize(self.W, self.H)

        self.bg_color = QColor(30, 30, 40)
        self.target_bg = QColor(30, 30, 40)
        self._drag_from = None
        self._dragged = False
        self._bar_hover = False
        self._opacity = 1.0
        self._lyric_text = None
        self._painted_state = None

        self.init_volume_control()
        self.init_layout()
        self.apply_text_style()
        self.restore_position()

        playback.updated.connect(self.on_update)
        playback.track_changed.connect(self.on_track)
        playback.palette_changed.connect(self.update_bg_color)

        self.ui_timer = QTimer(self)
        self.ui_timer.timeout.connect(self.animate_ui)
        self.ui_timer.start(30)
        self.vol_timer = QTimer(self)
        self.vol_timer.timeout.connect(self.sync_volume)
        self.vol_timer.start(1000)
        if CONFIG["card"].get("visible", True):
            self.show()

    # --- setup ---
    def apply_window_flags(self):
        flags = Qt.FramelessWindowHint | Qt.Tool
        if CONFIG["card"].get("always_on_top", True):
            flags |= Qt.WindowStaysOnTopHint
        visible = self.isVisible()
        self.setWindowFlags(flags)
        if visible:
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
            else:
                interface = speakers.Activate(IAudioEndpointVolume._iid_, CLSCTX_ALL, None)
                self.volume_interface = cast(interface, POINTER(IAudioEndpointVolume))
        except Exception as e:
            log.error("Erreur volume : %s", e)

    def init_layout(self):
        main_layout = QHBoxLayout(self)
        main_layout.setContentsMargins(30, 20, 40, 26)
        main_layout.setSpacing(30)

        self.cover = QLabel()
        self.cover.setFixedSize(180, 180)
        self.cover.setStyleSheet("background: transparent;")

        right = QVBoxLayout()
        right.setSpacing(6)
        self.lbl_title = QLabel("En attente")
        self.lbl_artist = QLabel("")
        self.lbl_lyric = QLabel("")
        for lbl in (self.lbl_title, self.lbl_artist, self.lbl_lyric):
            lbl.setMinimumWidth(10)
            lbl.setAttribute(Qt.WA_TransparentForMouseEvents)  # let drags through

        controls = QHBoxLayout()
        controls.setAlignment(Qt.AlignLeft)
        controls.setSpacing(20)
        self.btn_prev = MediaButton("prev")
        self.btn_prev.clicked.connect(lambda: self.worker.command("prev"))
        self.btn_play = MediaButton("play")
        self.btn_play.clicked.connect(lambda: self.worker.command("play_pause"))
        self.btn_next = MediaButton("next")
        self.btn_next.clicked.connect(lambda: self.worker.command("next"))
        for b in (self.btn_prev, self.btn_play, self.btn_next):
            controls.addWidget(b)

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
        controls.addSpacing(30)
        controls.addWidget(self.vol_slider)

        right.addStretch()
        right.addWidget(self.lbl_title)
        right.addWidget(self.lbl_artist)
        right.addWidget(self.lbl_lyric)
        right.addSpacing(8)
        right.addLayout(controls)
        right.addStretch()

        main_layout.addWidget(self.cover)
        main_layout.addLayout(right, 1)

    def text_width(self):
        return self.W - 30 - 180 - 30 - 40

    def apply_text_style(self):
        t = CONFIG["text"]
        self.lbl_title.setStyleSheet(
            f"color: white; font-family: '{t['font_family_title']}'; font-size: {t['title_size']}px; font-weight: 600;")
        self.lbl_artist.setStyleSheet(
            f"color: rgba(255,255,255,180); font-family: '{t['font_family_artist']}'; font-size: {t['artist_size']}px;")
        self.lbl_lyric.setStyleSheet(
            f"color: rgba(255,255,255,210); font-family: '{t['font_family_lyrics']}'; "
            f"font-size: {t['lyrics_size']}px; font-style: italic;")
        self.on_track()

    def _set_elided(self, label, text):
        fm = QFontMetrics(label.font())
        label.setText(fm.elidedText(text or "", Qt.ElideRight, self.text_width()))
        label.setToolTip(text or "")

    # --- position ---
    def default_position(self):
        screen = QApplication.primaryScreen().availableGeometry()
        return QPoint(screen.right() - self.W - 40, screen.bottom() - self.H - 40)

    def restore_position(self):
        x, y = CONFIG["card"].get("x"), CONFIG["card"].get("y")
        pos = self.default_position()
        if isinstance(x, int) and isinstance(y, int):
            r = QRect(x, y, self.W, self.H)
            if any(s.availableGeometry().intersects(r) for s in QApplication.screens()):
                pos = QPoint(x, y)
        self.move(pos)

    # --- data ---
    def on_track(self):
        pb = self.playback
        self._set_elided(self.lbl_title, pb.title or "En attente")
        self._set_elided(self.lbl_artist, pb.artist)
        if pb.cover:
            pix = QPixmap()
            pix.loadFromData(pb.cover)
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

    def on_update(self):
        self.btn_play.icon_name = "pause" if self.playback.playing else "play"
        self.btn_play.update()

    def update_bg_color(self, palette):
        c = QColor(palette["main"])
        h, s, v, _ = c.getHsvF()
        # Keep the card dark enough for white text, even with a pale cover
        self.target_bg = QColor.fromHsvF(max(h, 0.0), s, min(v, 0.42))

    # --- volume ---
    def sync_volume(self):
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

    # --- animation / auto-hide ---
    def wanted_visible(self):
        if not CONFIG["card"].get("visible", True):
            return False
        minutes = float(CONFIG["card"].get("auto_hide_minutes", 0) or 0)
        if minutes > 0 and not self.underMouse() and self.playback.seconds_since_playing() > minutes * 60:
            return False
        return True

    def animate_ui(self):
        r = int(self.bg_color.red() * 0.9 + self.target_bg.red() * 0.1)
        g = int(self.bg_color.green() * 0.9 + self.target_bg.green() * 0.1)
        b = int(self.bg_color.blue() * 0.9 + self.target_bg.blue() * 0.1)
        self.bg_color = QColor(r, g, b)

        target = 1.0 if self.wanted_visible() else 0.0
        if abs(target - self._opacity) > 0.001:
            self._opacity += (target - self._opacity) * 0.12
            if abs(target - self._opacity) < 0.02:
                self._opacity = target
            self.setWindowOpacity(self._opacity)
            if self._opacity == 0.0 and self.isVisible():
                self.hide()
            elif self._opacity > 0 and not self.isVisible():
                self.show()
        elif target == 1.0 and not self.isVisible():
            self.show()

        lyric = ""
        if CONFIG["lyrics"].get("enabled", True):
            cur = self.lyrics.current()
            if cur:
                lyric = cur[0] or "♪"
        if lyric != self._lyric_text:
            self._lyric_text = lyric
            self._set_elided(self.lbl_lyric, lyric)
            self.lbl_lyric.setVisible(bool(lyric))
        # Repaint only when something visible changed (a translucent window is costly to redraw).
        prog = self.playback.progress()
        state = (self.bg_color.rgb(), self._bar_hover,
                 None if prog is None else int(prog * (self.width() - 2 * self.BAR_MARGIN)))
        if self.isVisible() and state != self._painted_state:
            self._painted_state = state
            self.update()

    # --- mouse: drag + seek ---
    def _bar_rect(self):
        return QRect(self.BAR_MARGIN, self.height() - self.BAR_ZONE, self.width() - 2 * self.BAR_MARGIN,
                     self.BAR_ZONE)

    def _in_bar(self, pos):
        return self.playback.dur > 0 and self._bar_rect().contains(pos)

    def mousePressEvent(self, e):
        if e.button() != Qt.LeftButton:
            return
        if self._in_bar(e.pos()):
            frac = (e.pos().x() - self.BAR_MARGIN) / max(1, self.width() - 2 * self.BAR_MARGIN)
            frac = max(0.0, min(1.0, frac))
            self.worker.command("seek", frac * self.playback.dur)
            self.playback.pos, self.playback._rx = frac * self.playback.dur, time.monotonic()
            return
        self._drag_from = e.globalPos() - self.frameGeometry().topLeft()
        self._dragged = False

    def mouseMoveEvent(self, e):
        if self._drag_from is not None and e.buttons() & Qt.LeftButton:
            self.move(e.globalPos() - self._drag_from)
            self._dragged = True
            return
        hover = self._in_bar(e.pos())
        if hover != self._bar_hover:
            self._bar_hover = hover
            self.setCursor(Qt.PointingHandCursor if hover else Qt.ArrowCursor)

    def mouseReleaseEvent(self, e):
        if self._drag_from is not None and self._dragged:
            CONFIG["card"]["x"], CONFIG["card"]["y"] = self.x(), self.y()
            save_config()
        self._drag_from = None

    def leaveEvent(self, e):
        self._bar_hover = False
        self.setCursor(Qt.ArrowCursor)

    # --- painting ---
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

        prog = self.playback.progress()
        if prog is not None:
            thick = 6 if self._bar_hover else 3
            bar_y = self.height() - 8 - thick // 2
            bw = self.width() - 2 * self.BAR_MARGIN
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(255, 255, 255, 50))
            p.drawRoundedRect(self.BAR_MARGIN, bar_y, bw, thick, thick / 2, thick / 2)
            p.setBrush(QColor(255, 255, 255))
            p.drawRoundedRect(self.BAR_MARGIN, bar_y, int(bw * prog), thick, thick / 2, thick / 2)
            if self._bar_hover:
                p.drawEllipse(self.BAR_MARGIN + int(bw * prog) - 7, bar_y + thick // 2 - 7, 14, 14)
