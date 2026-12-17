# WallMusic

Fond d'écran animé pour Windows qui réagit à la musique en cours : couleurs tirées de la pochette, effets qui suivent la basse, les médiums, les aigus et le tempo, et paroles synchronisées.

## Version Rust (recommandée)

Le dossier `wallmusic-rs/` est une réécriture complète en Rust, avec Direct3D 11 pour les effets et Direct2D pour la carte. On obtient un seul `.exe` d'environ 0,7 Mo, sans Python ni dépendance. Mesuré à 60 images/s sur un écran 2880×1800 :

| | Python (PyQt5) | Rust |
|---|---|---|
| Mémoire | ~125 Mo | ~32 Mo privés |
| CPU | 25 à 45 % d'un cœur à 30 fps | 6 à 15 % d'un cœur à 60 fps |

```powershell
powershell -ExecutionPolicy Bypass -File wallmusic-rs\build.ps1   # produit wallmusic-rs\dist\WallMusic.exe
```

Elle relit le même `config.json`, placé à côté de l'exe. Changements par rapport à la version Python :

- Plus aucune particule (les points blancs).
- Les rubans et la nébuleuse réagissent en douceur : ils suivent une basse lissée (montée en 0,25 s, retombée en 0,9 s), au lieu de sauter à chaque coup.

## Version Python

### Lancer

```powershell
.venv1\Scripts\pythonw.exe main.py      # sans console
.venv1\Scripts\python.exe main.py       # avec les logs dans la console
```

Ou compiler un `.exe` autonome : `powershell -ExecutionPolicy Bypass -File build.ps1` produit `dist\WallMusic.exe`.

Tout se règle depuis l'icône dans la barre des tâches :

- effet ;
- intensité ;
- images par seconde ;
- carte ;
- paroles ;
- démarrage avec Windows.

## Effets

| Effet | Rendu |
|---|---|
| Rubans | Vagues lumineuses ; l'amplitude suit la basse |
| Lave | Bulles en mode écran ; la vitesse suit les médiums |
| Pochette floutée | La pochette en fond, qui respire sur la basse |
| Spectre circulaire | 16 bandes autour de la pochette, qui tourne |
| Champ d'étoiles | Voyage spatial qui accélère sur les beats |
| Aurore boréale (GPU) | Shader ; les rideaux s'ouvrent sur la basse |
| Nébuleuse liquide (GPU) | Shader de fluide coloré par la palette |

## config.json

| Clé | Rôle |
|---|---|
| `general.wallpaper_mode` | `desktop` (derrière les icônes) ou `window` (fenêtre en arrière-plan) |
| `general.render_scale` | `auto`, ou 0.25 à 1.0 (résolution interne des effets ; plus bas = moins de CPU) |
| `card.auto_hide_minutes` | Masque la carte quand rien ne joue depuis X minutes (0 = jamais) |
| `card.x` / `card.y` | Position de la carte (enregistrée quand on la déplace à la souris) |
| `text.*` | Polices et tailles ; la police `Bonheur Royale` du dossier `Fonts` est disponible |

## Paroles

Les paroles viennent de [LRCLIB](https://lrclib.net) (gratuit, sans clé). Seuls le titre, l'artiste et la durée du morceau y sont envoyés. Pour couper la fonction, décocher « Paroles » dans le menu. Elles ne s'affichent que si l'application qui joue fournit la position de lecture (Spotify, la plupart des navigateurs…).

## Structure

```
main.py                 point d'entrée
wallmusic/
  app.py                contrôleur, menu de la barre des tâches, surveillance de l'Explorateur
  audio.py              capture WASAPI, FFT, auto-gain, beats, tempo
  media.py              session média Windows (titre, pochette, commandes, position)
  lyrics.py             paroles synchronisées (LRCLIB)
  visualizer.py         fond d'écran : effet, transitions, paroles
  card.py               carte flottante
  desktop.py            intégration derrière les icônes du bureau
  gl.py                 rendu des shaders hors écran
  effects/              un fichier par famille d'effets
```

Pour ajouter un effet : créer une classe qui hérite de `Effect` (`effects/base.py`), avec `key`, `label`, `update()` et `draw()`, puis l'ajouter à `ALL_EFFECTS` dans `effects/__init__.py`.
