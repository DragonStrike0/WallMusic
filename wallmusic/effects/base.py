import math
import random

from PyQt5.QtCore import QPointF, Qt
from PyQt5.QtGui import QColor


class Effect:
    """
    Base class of the wallpaper effects.
    update(f, audio): advance the simulation; f = elapsed time in units of 20 ms (1.0 = one frame at 50 fps).
    draw(p, pal, audio): paint the whole screen, no state change.
    set_cover(data): cover art bytes (or None) of the new track, for effects that use it.
    audio exposes level, bass, mid, treble, beat, pulse (tempo-locked), spectrum (16 bands), energy, mood.
    """
    key = ""
    label = ""
    particles = True  # draw the floating particles on top

    def __init__(self, w, h):
        self.w, self.h = w, h

    def update(self, f, audio):
        pass

    def draw(self, p, pal, audio):
        pass

    def set_cover(self, data):
        pass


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
            self.y -= self.speed * (1 + audio.level * 3 + audio.treble) * audio.mood * f
            self.x += math.sin(self.y * 0.01) * 0.5 * f
            if self.fade_in:
                self.opacity += 2 * f
                if self.opacity >= self.base_opacity:
                    self.fade_in = False
            elif self.y < 0:
                self.opacity -= 2 * f
            if self.y < -50 or self.opacity <= 0:
                self.reset(w, h)
            target = (audio.treble * 120 + audio.pulse * 220) * self.sensitivity
            k = 0.2 if target > self.flash_val else 0.05
            self.flash_val += (target - self.flash_val) * min(1.0, k * f)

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
