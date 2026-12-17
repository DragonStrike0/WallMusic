import random

from PyQt5.QtCore import QLineF, QPointF, Qt
from PyQt5.QtGui import QPolygonF
from PyQt5.QtGui import QBrush, QColor, QPen, QRadialGradient

from .base import Effect


class StarfieldEffect(Effect):
    """Flying through stars; speed follows the track's energy, jumps on beats."""
    key, label = "starfield", "Champ d'étoiles"
    particles = False
    N = 450

    def __init__(self, w, h):
        super().__init__(w, h)
        self.stars = [self._new(random.uniform(0.05, 1.0)) for _ in range(self.N)]
        self.speed = 0.004

    @staticmethod
    def _new(z=1.0):
        return [random.uniform(-1, 1), random.uniform(-1, 1), z, z, random.random()]  # x, y, z, prev_z, tint

    def update(self, f, audio):
        target = 0.003 * audio.mood + 0.012 * audio.bass + 0.03 * audio.beat
        self.speed += (target - self.speed) * min(1.0, 0.15 * f)
        for s in self.stars:
            s[3] = s[2]
            s[2] -= self.speed * f
            if s[2] <= 0.02:
                s[:] = self._new()

    def draw(self, p, pal, audio):
        cx, cy = self.w / 2, self.h / 2
        p.fillRect(0, 0, self.w, self.h, pal["bg"])
        neb = QRadialGradient(cx, cy, max(self.w, self.h) * 0.6)
        c = QColor(pal["main"]); c.setAlpha(int(70 + 60 * audio.bass))
        c0 = QColor(pal["bg"]); c0.setAlpha(0)
        neb.setColorAt(0, c)
        neb.setColorAt(1, c0)
        p.fillRect(0, 0, self.w, self.h, QBrush(neb))

        scale = max(self.w, self.h) * 0.5
        hi, acc = pal["highlight"], pal["accent"]
        streak = self.speed > 0.006
        # Batched by (colour, brightness, size): a few draw calls instead of one per star.
        buckets = {}
        for x, y, z, pz, tint in self.stars:
            sx, sy = cx + x / z * scale, cy + y / z * scale
            if not (0 <= sx < self.w and 0 <= sy < self.h):
                continue
            near = 1.0 - z
            key = (tint > 0.7, min(3, int(near * 4.5)))
            if streak:
                px, py = cx + x / pz * scale, cy + y / pz * scale
                buckets.setdefault(key, []).append(QLineF(px, py, sx, sy))
            else:
                buckets.setdefault(key, []).append(QPointF(sx, sy))
        for (is_acc, lvl), items in buckets.items():
            base = acc if is_acc else hi
            col = QColor(base.red(), base.green(), base.blue(), (90, 150, 210, 255)[lvl])
            pen = QPen(col, (1.2, 1.8, 2.6, 3.6)[lvl], Qt.SolidLine, Qt.RoundCap)
            p.setPen(pen)
            if streak:
                p.drawLines(items)
            else:
                p.drawPoints(QPolygonF(items))
