from PyQt5.QtCore import QRectF
from PyQt5.QtGui import QPainter

from ..gl import GLRenderer
from .base import Effect

AURORA = """
void main() {
    vec2 p = uv; p.x *= u_res.x / u_res.y;
    vec3 col = u_bg * (0.6 + 0.6 * uv.y);
    vec2 sp = uv * vec2(u_res.x / u_res.y, 1.0) * 260.0;  // star grid tied to the screen, not the pixels
    vec2 cell = floor(sp);
    float star = step(0.997, hash(cell)) * smoothstep(0.35, 0.0, length(fract(sp) - 0.5));
    float tw = 0.5 + 0.5 * sin(u_time * 3.0 + hash(cell) * 40.0);
    col += vec3(star * tw * 0.8 * (0.3 + uv.y));
    for (int i = 0; i < 3; i++) {
        float fi = float(i);
        float t = u_time * (0.05 + 0.03 * fi);
        float x = p.x * (1.0 + 0.4 * fi) + t + fi * 3.1;
        float curtain = fbm(vec2(x, t * 0.5 + fi * 7.0));
        float center = 0.5 + 0.5 * (curtain - 0.5) + 0.1 * fi;
        float d = uv.y - center;
        float band = exp(-d * d * (26.0 - 14.0 * u_bass));
        float rays = 0.55 + 0.45 * fbm(vec2(x * 9.0, uv.y * 1.5 - t * 4.0));
        float upper = smoothstep(-0.2, 0.3, d);
        vec3 c = mix(u_c1, u_c2, clamp(uv.y * 1.2 + 0.3 * sin(fi + t), 0.0, 1.0));
        c = mix(c, u_c3, 0.25 * u_pulse);
        col += c * band * rays * (0.35 + 0.5 * u_mid + 0.3 * u_pulse) * (1.0 - 0.6 * upper);
    }
    col *= 1.0 - 0.35 * length(uv - 0.5);
    gl_FragColor = vec4(col, 1.0);
}
"""

NEBULA = """
void main() {
    vec2 p = uv - 0.5; p.x *= u_res.x / u_res.y;
    float t = u_time * 0.08;
    vec2 q = vec2(fbm(p * 2.0 + t), fbm(p * 2.0 + vec2(5.2, 1.3) - t));
    vec2 r = vec2(fbm(p * 2.0 + 4.0 * q + vec2(1.7, 9.2) + t * 1.5),
                  fbm(p * 2.0 + 4.0 * q + vec2(8.3, 2.8) - t));
    float f = fbm(p * 2.0 + (3.0 + 2.5 * u_bass) * r);
    vec3 col = mix(u_bg, u_c1, clamp(f * f * 2.2, 0.0, 1.0));
    col = mix(col, u_c2, clamp(length(q) * 0.55 * (0.6 + u_mid), 0.0, 1.0));
    col = mix(col, u_c3, clamp(r.x * r.x * 0.6 * (0.25 + u_treble + 0.6 * u_pulse), 0.0, 1.0));
    col *= 0.65 + 0.55 * f + 0.25 * u_pulse;
    col *= 1.0 - 0.45 * length(uv - 0.5);
    gl_FragColor = vec4(col, 1.0);
}
"""


def _rgb(c):
    return (c.redF(), c.greenF(), c.blueF())


class ShaderEffect(Effect):
    frag = ""
    pixels = 1_500_000  # max GPU render size; at the effect size no CPU rescale is needed

    def __init__(self, w, h):
        super().__init__(w, h)
        self.t = 0.0
        s = min(1.0, (self.pixels / float(w * h)) ** 0.5)
        self.rw, self.rh = max(16, int(w * s)), max(16, int(h * s))

    @classmethod
    def available(cls):
        return GLRenderer.get() is not None

    def update(self, f, audio):
        self.t += 0.02 * f * audio.mood * (1.0 + audio.mid)

    def draw(self, p, pal, audio):
        gl = GLRenderer.get()
        if gl is None:
            p.fillRect(0, 0, self.w, self.h, pal["bg"])
            return
        img = gl.render(self.key, self.frag, self.rw, self.rh, {
            "u_time": self.t, "u_bass": audio.bass, "u_mid": audio.mid, "u_treble": audio.treble,
            "u_pulse": audio.pulse, "u_level": audio.level,
            "u_bg": _rgb(pal["bg"]), "u_c1": _rgb(pal["main"]), "u_c2": _rgb(pal["accent"]),
            "u_c3": _rgb(pal["highlight"])})
        if (self.rw, self.rh) == (self.w, self.h):
            p.drawImage(0, 0, img)
        else:
            p.setRenderHint(QPainter.SmoothPixmapTransform)
            p.drawImage(QRectF(0, 0, self.w, self.h), img)


class AuroraEffect(ShaderEffect):
    key, label = "aurora", "Aurore boréale (GPU)"
    frag = AURORA


class NebulaEffect(ShaderEffect):
    key, label = "nebula", "Nébuleuse liquide (GPU)"
    frag = NEBULA
