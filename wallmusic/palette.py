import logging
from io import BytesIO

from PIL import Image
from PyQt5.QtGui import QColor

log = logging.getLogger("wallmusic")


def default_palette():
    return {
        "bg": QColor(15, 20, 30),
        "main": QColor(30, 30, 40),
        "highlight": QColor(255, 255, 255),
        "shadow": QColor(0, 20, 50),
        "accent": QColor(80, 120, 200)
    }


def _vivid(c, min_s=0.35, min_v=0.45):
    h, s, v, _ = c.getHsvF()
    return QColor.fromHsvF(max(h, 0.0), max(s, min_s) if s > 0.05 else s, max(v, min_v))


def get_palette_from_image(image_bytes):
    """Pick a dominant colour and a contrasting accent instead of a muddy 1x1 average."""
    try:
        img = Image.open(BytesIO(image_bytes)).convert("RGB")
        img.thumbnail((64, 64))
        q = img.quantize(colors=6, method=Image.Quantize.MEDIANCUT)
        raw = q.getpalette()
        colors = [QColor(*raw[i * 3: i * 3 + 3]) for _, i in sorted(q.getcolors(), reverse=True)]
        counts = [n for n, _ in sorted(q.getcolors(), reverse=True)]
        if not colors:
            return default_palette()

        def score(i):
            c = colors[i]
            return counts[i] * (0.25 + c.hsvSaturationF()) * (0.3 + c.valueF())

        main = colors[max(range(len(colors)), key=score)]
        mh = main.hsvHueF()
        others = [c for c in colors if c != main]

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
