# WallMusic

WallMusic est un fond d'écran animé pour Windows 10/11 qui réagit à la musique en cours de lecture :

- les couleurs viennent de la pochette ;
- les effets suivent la basse, les médiums et le tempo ;
- les paroles s'affichent synchronisées ;
- une « bulle musicale » accrochée en haut de l'écran permet de piloter la lecture.

Le programme est écrit en Rust, avec Direct3D 11 pour les effets et Direct2D pour le texte et la bulle. Il tient en un seul `.exe` d'environ 0,7 Mo, sans rien à installer. Mesures à 60 images/s sur un écran 2880×1800 : environ 32 Mo de RAM et 6 à 15 % d'un cœur CPU.

## Compiler et lancer

Prérequis : [Rust](https://rustup.rs) (toolchain `x86_64-pc-windows-gnu` ou `msvc`).

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1
dist\WallMusic.exe
```

`config.json` et `wallmusic.log` se trouvent à côté de l'exe. Au premier build, le `config.json` du dépôt y est copié.

Tout se règle depuis l'icône de la zone de notification :

- effet ;
- intensité ;
- images par seconde (jusqu'à 60) ;
- bulle musicale ;
- paroles ;
- démarrage avec Windows.

## Effets

| Effet | Rendu |
|---|---|
| Rubans | Vagues lumineuses qui ondulent doucement avec la basse |
| Lave | Bulles en mode écran ; la vitesse suit les médiums |
| Pochette floutée | La pochette en fond, qui respire sur la basse |
| Spectre circulaire | 16 bandes autour de la pochette, qui tourne |
| Champ d'étoiles | Voyage spatial qui accélère sur les beats |
| Aurore boréale | Rideaux de lumière qui s'ouvrent sur la basse |
| Nébuleuse liquide | Fluide coloré par la palette, aux variations lentes |

## config.json

| Clé | Rôle |
|---|---|
| `general.active_effect` | `ribbon`, `lava`, `cover`, `spectrum`, `starfield`, `aurora`, `nebula` |
| `general.wallpaper_mode` | `desktop` (derrière les icônes) ou `window` (fenêtre en arrière-plan) |
| `general.intensity` / `general.fps` | Force des réactions ; images par seconde |
| `general.render_scale` | `auto`, ou de 0.25 à 1.0 : résolution interne des effets. Plus bas = moins de GPU |
| `card.visible` | Affiche la bulle musicale en haut de l'écran |
| `text.*` | Polices et tailles. Les polices du dossier `Fonts` (ex. `Bonheur Royale`) sont disponibles |

## Bulle musicale

Au repos, c'est un fin trait aux couleurs de la pochette, centré en haut de l'écran principal, qui respire sur la basse.

- **Ouverture** : laissez la souris un instant dessus, ou poussez-la contre le bord haut juste au-dessus. La bulle « tombe » du bord de l'écran avec un ressort.
- **Contenu** : pochette, titre, artiste, ligne de paroles, boutons, volume, barre de progression avec les temps.
- **Nouveau morceau** : elle montre le titre pendant 3 s.
- **Volume changé** (clavier, Windows ou ailleurs) : elle montre le niveau pendant 1,5 s.
- **Gestes** : clic sur le trait = lecture/pause, molette = volume, clic molette = morceau suivant.
- Elle se cache quand un jeu ou une vidéo est en plein écran. Hors de sa forme, les clics passent aux fenêtres en dessous.

## Paroles

Les paroles viennent de [LRCLIB](https://lrclib.net), un service gratuit et sans clé. Seuls le titre, l'artiste et la durée du morceau y sont envoyés. Pour couper la fonction, décochez « Paroles » dans le menu.

Sur le fond d'écran, l'affichage s'inspire de Spotify : plusieurs lignes en gras, la ligne chantée en blanc et un peu plus grande, les autres atténuées, avec un défilement doux d'une ligne à l'autre. Tant que des paroles sont affichées, l'image passe en pleine résolution pour que le texte reste net (environ 30 Mo de plus), puis revient à la résolution réduite.

## Structure

```
src/
  main.rs        point d'entrée
  app.rs         boucle principale, menu, écrans, surveillance de l'Explorateur
  audio.rs       capture WASAPI, FFT, auto-gain, beats, tempo
  fft.rs         FFT radix-2
  media.rs       session média Windows (titre, pochette, position, commandes)
  lyrics.rs      paroles synchronisées (LRCLIB)
  image.rs       décodage de la pochette (WIC), flou, palette
  render.rs      rendu Direct3D 11 + paroles Direct2D
  shaders/       effets en HLSL
  island.rs      bulle musicale en haut de l'écran
  desktop.rs     intégration derrière les icônes (y compris Windows 11 24H2+)
  autostart.rs   démarrage avec Windows
  config.rs      config.json
```

Options de test :

- `--multi` lance le programme même si une autre instance tourne ;
- `--quit-after N` le ferme au bout de N secondes ;
- `--demo-lyrics` affiche le fond au premier plan avec de fausses paroles, pour juger le rendu ;
- `--demo-island` fait passer la bulle par tous ses états (nouveau morceau, volume, ouverte).
