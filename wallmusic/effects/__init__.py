from .base import Effect, ParticleSystem
from .classic import LavaEffect, RibbonEffect
from .cover import CoverEffect, SpectrumEffect
from .shaders import AuroraEffect, NebulaEffect, ShaderEffect
from .space import StarfieldEffect

ALL_EFFECTS = [RibbonEffect, LavaEffect, CoverEffect, SpectrumEffect, StarfieldEffect, AuroraEffect, NebulaEffect]
ALIASES = {"ribbons": "ribbon"}


def available_effects():
    return [e for e in ALL_EFFECTS if not issubclass(e, ShaderEffect) or e.available()]


def effect_class(key):
    key = ALIASES.get(key, key)
    for e in available_effects():
        if e.key == key:
            return e
    return RibbonEffect
