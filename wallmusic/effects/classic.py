import math
import random

from PyQt5.QtCore import QPointF, Qt
from PyQt5.QtGui import QBrush, QColor, QLinearGradient, QPainter, QPainterPath, QRadialGradient

from .base import Effect


class RibbonEffect(Effect):
    key, label = "ribbon", "Rubans"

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
            r.ph += r.sp * (1 + audio.level + audio.mid * 2) * audio.mood * f

    def draw(self, p, pal, audio):
        p.fillRect(0, 0, self.w, self.h, pal["bg"])
        cm = QColor(pal["main"]); cm.setAlpha(160)
        cl = QColor(pal["highlight"]); cl.setAlpha(min(255, int(200 + 55 * audio.pulse)))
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


class LavaEffect(Effect):
    key, label = "lava", "Lave"

    class Blob:
        def __init__(self, w, h):
            self.x, self.y, self.r = random.randint(0, w), random.randint(0, h), random.randint(w // 5, w // 3)
            self.dx, self.dy = random.uniform(-0.5, 0.5), random.uniform(-0.5, 0.5)
            self.phase = random.uniform(0, 6.28)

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
        speed = (1 + audio.level + audio.mid * 3) * audio.mood
        for b in self.blobs:
            b.update(self.w, self.h, speed, f)

    def draw(self, p, pal, audio):
        p.fillRect(0, 0, self.w, self.h, pal["bg"])
        p.setCompositionMode(QPainter.CompositionMode_Screen)
        p.setPen(Qt.NoPen)
        c1 = QColor(pal["main"]); c1.setAlpha(min(255, int(120 + 80 * audio.pulse)))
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
