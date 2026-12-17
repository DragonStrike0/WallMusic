import math
from io import BytesIO

from PIL import Image, ImageFilter
from PyQt5.QtCore import QPointF, QRectF, Qt
from PyQt5.QtGui import QBrush, QColor, QImage, QLinearGradient, QPainter, QPainterPath, QPen, QPixmap, QRadialGradient

from .base import Effect


def pil_to_qimage(img):
    img = img.convert("RGBA")
    data = img.tobytes("raw", "RGBA")
    return QImage(data, img.width, img.height, img.width * 4, QImage.Format_RGBA8888).copy()


class CoverEffect(Effect):
    """The cover, huge and blurred, breathing with the bass."""
    key, label = "cover", "Pochette floutée"

    def __init__(self, w, h):
        super().__init__(w, h)
        self.bg = None
        self.t = 0.0

    def set_cover(self, data):
        self.bg = None
        if not data:
            return
        try:
            img = Image.open(BytesIO(data)).convert("RGB")
            # Fill the screen ratio (crop), blur at low resolution (fast, and smoother), then upscale once.
            sw, sh = 160, max(1, int(160 * self.h / self.w))
            scale = max(sw / img.width, sh / img.height)
            img = img.resize((max(1, int(img.width * scale) + 1), max(1, int(img.height * scale) + 1)),
                             Image.BILINEAR)
            left, top = (img.width - sw) // 2, (img.height - sh) // 2
            img = img.crop((left, top, left + sw, top + sh)).filter(ImageFilter.GaussianBlur(6))
            big = pil_to_qimage(img).scaled(int(self.w * 1.15), int(self.h * 1.15),
                                            Qt.IgnoreAspectRatio, Qt.SmoothTransformation)
            self.bg = QPixmap.fromImage(big)
        except Exception:
            self.bg = None

    def update(self, f, audio):
        self.t += 0.01 * f * audio.mood

    def draw(self, p, pal, audio):
        if self.bg is None:
            g = QLinearGradient(0, 0, self.w, self.h)
            g.setColorAt(0, pal["bg"])
            g.setColorAt(1, pal["shadow"])
            p.fillRect(0, 0, self.w, self.h, QBrush(g))
        else:
            s = 1.0 + 0.05 * audio.bass + 0.02 * math.sin(self.t)
            bw, bh = self.bg.width() * s / 1.15, self.bg.height() * s / 1.15
            dx = math.sin(self.t * 0.7) * self.w * 0.02
            dy = math.cos(self.t * 0.5) * self.h * 0.02
            p.drawPixmap(QRectF(self.w / 2 - bw / 2 + dx, self.h / 2 - bh / 2 + dy, bw, bh),
                         self.bg, QRectF(self.bg.rect()))
            dark = QColor(0, 0, 0, int(110 - 50 * audio.pulse))
            p.fillRect(0, 0, self.w, self.h, dark)
        # Vignette
        v = QRadialGradient(self.w / 2, self.h / 2, max(self.w, self.h) * 0.7)
        v.setColorAt(0.5, QColor(0, 0, 0, 0))
        v.setColorAt(1.0, QColor(0, 0, 0, 170))
        p.fillRect(0, 0, self.w, self.h, QBrush(v))


class SpectrumEffect(Effect):
    """Circular spectrum around the cover, rotating with the tempo."""
    key, label = "spectrum", "Spectre circulaire"
    BARS = 96

    def __init__(self, w, h):
        super().__init__(w, h)
        self.R = min(w, h) * 0.15
        self.cover = None
        self.angle = 0.0
        self.cover_angle = 0.0

    def set_cover(self, data):
        self.cover = None
        if not data:
            return
        pix = QPixmap()
        if not pix.loadFromData(data):
            return
        d = int(self.R * 2)
        pix = pix.scaled(d, d, Qt.KeepAspectRatioByExpanding, Qt.SmoothTransformation)
        out = QPixmap(d, d)
        out.fill(Qt.transparent)
        q = QPainter(out)
        q.setRenderHint(QPainter.Antialiasing)
        path = QPainterPath()
        path.addEllipse(0, 0, d, d)
        q.setClipPath(path)
        q.drawPixmap((d - pix.width()) // 2, (d - pix.height()) // 2, pix)
        q.end()
        self.cover = out

    def update(self, f, audio):
        self.angle += 0.15 * f * audio.mood * (1 + audio.mid)
        self.cover_angle += 0.05 * f * audio.mood

    def _bar_values(self, spectrum):
        """16 bands -> BARS/4 values (interpolated), mirrored in 4 quadrants so the ring stays balanced."""
        half = self.BARS // 4
        n = len(spectrum)
        vals = []
        for i in range(half):
            x = i / (half - 1) * (n - 1)
            j = int(x)
            fr = x - j
            a = spectrum[j]
            b = spectrum[min(j + 1, n - 1)]
            vals.append(a * (1 - fr) + b * fr)
        return (vals + vals[::-1]) * 2

    def draw(self, p, pal, audio):
        cx, cy = self.w / 2, self.h / 2
        p.fillRect(0, 0, self.w, self.h, pal["bg"])
        glow = QRadialGradient(cx, cy, self.R * (3.0 + audio.bass))
        ga = QColor(pal["accent"]); ga.setAlpha(int(60 + 90 * audio.bass))
        g0 = QColor(pal["bg"]); g0.setAlpha(0)
        glow.setColorAt(0, ga)
        glow.setColorAt(1, g0)
        p.fillRect(0, 0, self.w, self.h, QBrush(glow))

        r0 = self.R * (1.08 + 0.06 * audio.pulse)
        vals = self._bar_values(list(audio.spectrum))
        p.save()
        p.translate(cx, cy)
        p.rotate(self.angle)
        step = 360.0 / self.BARS
        bar_w = max(3.0, 2 * math.pi * r0 / self.BARS * 0.55)
        main, acc = pal["highlight"], pal["accent"]
        for i, v in enumerate(vals):
            length = 6 + v * self.R * 1.1
            t = i / self.BARS
            k = abs(t - 0.5) * 2
            c = QColor(int(main.red() * k + acc.red() * (1 - k)), int(main.green() * k + acc.green() * (1 - k)),
                       int(main.blue() * k + acc.blue() * (1 - k)), int(150 + 105 * v))
            p.setBrush(c)
            p.setPen(Qt.NoPen)
            p.drawRoundedRect(QRectF(-bar_w / 2, -r0 - length, bar_w, length), bar_w / 2, bar_w / 2)
            p.rotate(step)
        p.restore()

        if self.cover is not None:
            p.save()
            p.translate(cx, cy)
            p.rotate(self.cover_angle)
            s = 1.0 + 0.04 * audio.pulse
            p.scale(s, s)
            p.drawPixmap(QPointF(-self.R, -self.R), self.cover)
            p.restore()
        else:
            p.setBrush(QColor(pal["main"]))
            p.drawEllipse(QPointF(cx, cy), self.R, self.R)
        ring = QColor(255, 255, 255, int(60 + 120 * audio.pulse))
        p.setPen(QPen(ring, 3))
        p.setBrush(Qt.NoBrush)
        p.drawEllipse(QPointF(cx, cy), self.R + 2, self.R + 2)
