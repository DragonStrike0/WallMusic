"""Offscreen OpenGL renderer: fragment shaders drawn into a framebuffer, read back as a QImage.
Rendering offscreen keeps the wallpaper window a plain raster widget, which embeds reliably behind the icons."""
import logging

from PyQt5.QtGui import (QOpenGLContext, QOffscreenSurface, QOpenGLFramebufferObject, QOpenGLShader,
                         QOpenGLShaderProgram, QOpenGLVersionProfile, QVector2D, QVector3D)

log = logging.getLogger("wallmusic")

VERTEX = """
attribute vec2 pos;
varying vec2 uv;
void main() { uv = pos * 0.5 + 0.5; gl_Position = vec4(pos, 0.0, 1.0); }
"""

COMMON = """
#ifdef GL_ES
precision highp float;
#endif
varying vec2 uv;
uniform vec2 u_res;
uniform float u_time, u_bass, u_mid, u_treble, u_pulse, u_level;
uniform vec3 u_bg, u_c1, u_c2, u_c3;
float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), f.x),
               mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), f.x), f.y);
}
float fbm(vec2 p) {
    float v = 0.0, a = 0.5;
    for (int i = 0; i < 5; i++) { v += a * noise(p); p *= 2.03; a *= 0.5; }
    return v;
}
"""

_QUAD = [QVector2D(-1, -1), QVector2D(1, -1), QVector2D(-1, 1), QVector2D(1, 1)]


class GLRenderer:
    _instance = None

    @classmethod
    def get(cls):
        """The shared renderer, or None when OpenGL is not usable on this machine."""
        if cls._instance is None:
            cls._instance = cls()
        return cls._instance if cls._instance.ok else None

    def __init__(self):
        self.ok = False
        self.programs = {}
        self.fbos = {}
        try:
            self.ctx = QOpenGLContext()
            if not self.ctx.create():
                raise RuntimeError("contexte OpenGL indisponible")
            self.surface = QOffscreenSurface()
            self.surface.setFormat(self.ctx.format())
            self.surface.create()
            if not self.ctx.makeCurrent(self.surface):
                raise RuntimeError("makeCurrent a échoué")
            prof = QOpenGLVersionProfile()
            prof.setVersion(2, 0)
            self.f = self.ctx.versionFunctions(prof)
            if self.f is None:
                raise RuntimeError("fonctions OpenGL 2.0 indisponibles")
            self.f.initializeOpenGLFunctions()
            fmt = self.ctx.format()
            log.info("OpenGL %d.%d prêt pour les effets shader", fmt.majorVersion(), fmt.minorVersion())
            self.ok = True
        except Exception as e:
            log.warning("Effets shader désactivés : %s", e)

    def _program(self, name, frag):
        prog = self.programs.get(name)
        if prog is None:
            prog = QOpenGLShaderProgram()
            ok = (prog.addShaderFromSourceCode(QOpenGLShader.Vertex, VERTEX) and
                  prog.addShaderFromSourceCode(QOpenGLShader.Fragment, COMMON + frag) and prog.link())
            if not ok:
                raise RuntimeError(f"shader {name} : {prog.log()}")
            self.programs[name] = prog
        return prog

    def render(self, name, frag, w, h, uniforms):
        """Draw the fragment shader on a w x h quad and return the QImage."""
        self.ctx.makeCurrent(self.surface)
        fbo = self.fbos.get((w, h))
        if fbo is None:
            fbo = self.fbos[(w, h)] = QOpenGLFramebufferObject(w, h)
        prog = self._program(name, frag)
        fbo.bind()
        self.f.glViewport(0, 0, w, h)
        prog.bind()
        loc = prog.attributeLocation("pos")
        prog.enableAttributeArray(loc)
        prog.setAttributeArray(loc, _QUAD)
        prog.setUniformValue("u_res", QVector2D(w, h))
        for k, v in uniforms.items():
            if isinstance(v, (tuple, list)):
                prog.setUniformValue(k, QVector3D(*v))
            else:
                prog.setUniformValue(k, float(v))
        self.f.glDrawArrays(0x0005, 0, 4)  # GL_TRIANGLE_STRIP
        prog.release()
        img = fbo.toImage()
        fbo.release()
        return img
