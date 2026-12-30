# WallMusic

WallMusic est un fond d'écran animé pour Windows 10/11 qui réagit à la musique en cours de lecture :

- les couleurs viennent de la pochette, ou d'un thème ;
- les effets suivent la basse, les médiums et le tempo ;
- les paroles s'affichent synchronisées ;
- une « bulle musicale » accrochée au bord de l'écran permet de piloter la lecture.

Le programme est écrit en Rust, avec Direct3D 11 pour les effets et Direct2D pour le texte et la bulle. Il tient en un seul `.exe` d'environ 0,7 Mo, sans rien à installer. Mesures à 60 images/s sur un écran 2880×1800 : environ 32 Mo de RAM et 6 à 15 % d'un cœur CPU.

## Télécharger

Prenez `WallMusic.exe` dans la dernière [Release](https://github.com/DragonStrike0/WallMusic/releases/latest), placez-le dans un dossier à vous et lancez-le. Son `config.json` est créé à côté au premier démarrage, et les versions suivantes s'installent depuis le menu de l'icône.

## Compiler et lancer

Prérequis : [Rust](https://rustup.rs) (toolchain `x86_64-pc-windows-gnu` ou `msvc`).

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1
dist\WallMusic.exe
```

`config.json` et `wallmusic.log` se trouvent à côté de l'exe. Au premier build, le `config.json` du dépôt y est copié.

Tout se règle depuis l'icône de la zone de notification :

- effet, intensité, vitesse, images par seconde (jusqu'à 60) ;
- couleurs (pochette, thèmes, couleur fixe) ;
- bulle musicale (position, éléments affichés, ouvertures automatiques) ;
- paroles ;
- économie sur batterie, pause pour l'application au premier plan ;
- mises à jour, démarrage avec Windows.

Les modifications faites à la main dans `config.json` s'appliquent dans les 2 secondes, sans redémarrer.

## Réglages

Clic sur l'icône WallMusic (zone de notification) puis **Réglages…** : effet et ses réglages, intensité, vitesse, fluidité, couleurs, bulle musicale, paroles et options système. Chaque changement s'applique tout de suite sur le fond d'écran, qui sert d'aperçu, et il est enregistré dans `config.json`.

- **Fluidité** : de 24 images/s jusqu'au maximum de l'écran (90, 120, 144, 165 Hz…), détecté automatiquement. Quand la musique est en pause, le fond ralentit à 20 images/s.
- **Mode OLED** : le fond de la palette devient noir pur, les zones presque noires sont éteintes (pixels coupés) et toute l'image se décale lentement de quelques pixels pour éviter le marquage.

## Effets

| Effet | Rendu |
|---|---|
| Mon île | Une île en 3D qui pousse avec vos écoutes (voir [Mon île](#mon-île)) |
| Rubans | Vagues lumineuses qui ondulent doucement avec la basse |
| Lave | Bulles en mode écran ; la vitesse suit les médiums |
| Pochette floutée | La pochette en fond, qui respire sur la basse |
| Vinyle | La pochette en haute définition, imprimée sur un disque qui tourne à 33 tours sur une platine ; il ralentit puis s'arrête quand la musique est en pause |
| Champ d'étoiles | Voyage spatial qui accélère sur les beats |
| Aurore boréale | Rideaux de lumière qui s'ouvrent sur la basse |
| Nébuleuse liquide | Fluide coloré par la palette, aux variations lentes |
| Oscilloscope néon | La vraie forme d'onde du son, avec halo |

Chaque effet a ses réglages dans `config.json` (section `effects`), tous facultatifs, plus `speed` pour sa vitesse :

| Effet | Réglages (valeur par défaut) |
|---|---|
| `world` | `distance` (1, recul de la caméra) |
| `ribbon` | `count` (15), `amplitude` (1), `width` (1) |
| `lava` | `size` (1), `glow` (1) |
| `cover` | `zoom` (1), `vignette` (1) |
| `vinyl` | `size` (1), `sheen` (1, reflets du disque) |
| `starfield` | `density` (1), `size` (1) |
| `aurora` | `bands` (3), `brightness` (1) |
| `nebula` | `zoom` (1), `swirl` (1), `brightness` (1) |
| `scope` | `thickness` (1), `height` (1) |

Exemple : `"effects": { "ribbon": { "count": 8, "speed": 0.7 }, "nebula": { "zoom": 1.8 } }`.

## config.json

| Clé | Rôle |
|---|---|
| `general.active_effect` | `ribbon`, `lava`, `cover`, `vinyl`, `starfield`, `aurora`, `nebula`, `scope` |
| `general.hd_covers` | Cherche la pochette en 1000 px sur Deezer puis iTunes (`true` par défaut) |
| `general.wallpaper_mode` | `desktop` (derrière les icônes) ou `window` (fenêtre en arrière-plan) |
| `general.intensity` / `general.fps` / `general.speed` | Force des réactions ; images par seconde (`0` = maximum de l'écran) ; vitesse de tous les effets |
| `general.memory` | Mémoire musicale dans `memory.jsonl` (`true` par défaut) |
| `general.oled` | Mode OLED : noirs purs et léger décalage anti-marquage |
| `general.render_scale` | `auto`, ou de 0.25 à 1.0 : résolution interne des effets. Plus bas = moins de GPU |
| `theme.mode` | `cover` (couleurs de la pochette), `preset` ou `fixed` |
| `theme.preset` | `neon`, `sunset`, `ocean`, `pastel`, `forest`, `mono` |
| `theme.color` | Couleur du mode `fixed`, ex. `#4f78c8` |
| `theme.saturation` / `theme.brightness` | De 0 à 2 (1 = inchangé), appliqués à toutes les couleurs |
| `card.visible` | Affiche la bulle musicale |
| `island.position` | `top`, `top-left`, `top-right` ou `bottom` |
| `island.screen` | `primary`, ou `mouse` pour suivre l'écran où se trouve la souris |
| `island.scale` / `island.opacity` | Taille (0.6 à 1.6) ; opacité (0.3 à 1) |
| `island.open_delay_ms` | Temps de survol avant l'ouverture (150 par défaut) |
| `island.show_lyrics` / `show_times` / `show_volume` | Éléments affichés dans la bulle ouverte |
| `island.pop_on_track` / `pop_on_volume` | Ouvertures automatiques : nouveau morceau, changement de volume |
| `power.battery_saver` / `power.battery_fps` | Sur batterie : images par seconde limitées (30 par défaut, 15 avec l'économiseur Windows) |
| `power.pause_when` | Liste d'exe (ex. `["obs64.exe", "Resolve.exe"]`) qui mettent le fond en pause et cachent la bulle |
| `power.pause_mode` | `foreground` (l'app est au premier plan) ou `running` (l'app est simplement lancée) |
| `updates.enabled` / `updates.repo` | Mises à jour automatiques ; dépôt GitHub `propriétaire/nom` à suivre (vide = dépôt officiel) |
| `text.*` | Polices et tailles. Les polices du dossier `Fonts` (ex. `Bonheur Royale`) sont disponibles |

## Mon île

Chaque artiste écouté fait pousser une plante, à une place qui ne change plus ; l'île s'agrandit avec leur nombre (les 400 plus écoutés au maximum).

- **Taille** : elle suit le temps d'écoute. **Fleurs** : une par écoute, jusqu'à 12. **Couleur** : celle de la pochette.
- **Espèce** : conifère pour un son calme, cristaux pour les basses, arbre en fleurs pour les aigus, arbre rond pour un son équilibré. Elle est choisie en comparant vos artistes entre eux, donc elle peut changer au début.
- **Oubli** : au-delà de trois semaines sans écoute, le feuillage se fane peu à peu. Il reprend ses couleurs dès que vous réécoutez l'artiste.
- **En direct** : la plante de l'artiste en cours s'illumine, les cristaux et les vagues suivent la basse, et la musique allume des aurores la nuit.
- **Heure** : jour, crépuscule et nuit suivent l'horloge du PC et la saison.

L'île se nourrit de la **mémoire musicale** : une ligne par écoute de 20 s ou plus (titre, artiste, lecteur, date, durée, son moyen, couleur) dans `memory.jsonl`, à côté de l'exe. Ce fichier ne quitte jamais votre PC. Pour l'arrêter : menu de l'icône > « Mémoire musicale ». Pour tout effacer : quittez WallMusic et supprimez le fichier. Toute lecture signalée à Windows compte, y compris les vidéos d'un navigateur.

## Bulle musicale

Au repos, c'est un fin trait aux couleurs de la pochette, accroché au bord de l'écran (en haut au centre par défaut), qui ondule sur la basse.

- **Ouverture** : laissez la souris un instant dessus, ou poussez-la contre le bord de l'écran juste à côté. Le trait gonfle légèrement sous la souris, puis devient le lecteur d'un seul mouvement souple : la pochette grandit avec la bulle et les textes se mettent au net. À la fermeture, tout se replie dans le trait.
- **Contenu** : pochette, titre, artiste, ligne de paroles, boutons, volume, barre de progression avec les temps.
- **Nouveau morceau** : elle montre le titre pendant 3 s.
- **Volume changé** (clavier, Windows ou ailleurs) : elle montre le niveau pendant 1,5 s.
- **Récemment joués** : le bouton horloge de la bulle ouverte affiche les derniers morceaux. Un clic en lance la recherche dans le lecteur d'origine (Spotify, Deezer) ou sur YouTube, car Windows ne permet pas de rejouer directement un morceau passé dans une autre application. L'historique est gardé dans `history.json`.
- **Gestes** : clic sur le trait = lecture/pause, molette = volume, clic molette = morceau suivant.
- Elle se cache quand un jeu ou une vidéo est en plein écran. Hors de sa forme, les clics passent aux fenêtres en dessous.

## Mises à jour

Les nouvelles versions sont publiées dans les [Releases](https://github.com/DragonStrike0/WallMusic/releases) du dépôt. Pour suivre un autre dépôt (un fork), renseignez `updates.repo` (`"compte/WallMusic"`) : ses Releases doivent contenir `WallMusic.exe` et un tag de version (`v3.1.0`). `updates.enabled: false` coupe la vérification. WallMusic vérifie 30 secondes après le démarrage puis une fois par jour, et affiche une notification Windows si une version plus récente existe. « Installer la mise à jour » dans le menu la télécharge, remplace l'exe et redémarre.

## Paroles

Les paroles viennent de [LRCLIB](https://lrclib.net), un service gratuit et sans clé. Seuls le titre, l'artiste et la durée du morceau y sont envoyés. Pour couper la fonction, décochez « Paroles » dans le menu.

Les lecteurs ne fournissent qu'une petite miniature de la pochette (souvent 300 px). WallMusic la cherche donc en 1000 px sur Deezer, puis sur iTunes, en n'envoyant que le titre et l'artiste. `general.hd_covers: false` coupe cette recherche.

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
  artwork.rs     pochettes haute définition (Deezer, iTunes)
  image.rs       décodage de la pochette (WIC), flou, palette
  render.rs      rendu Direct3D 11 + paroles Direct2D
  shaders/       effets en HLSL
  island.rs      bulle musicale (goutte) au bord de l'écran
  history.rs     morceaux récemment joués
  memory.rs      mémoire musicale (memory.jsonl)
  world.rs       effet « Mon île » : terrain, plantes, caméra, soleil
  power.rs       batterie, applications qui mettent en pause
  update.rs      mises à jour depuis GitHub
  desktop.rs     intégration derrière les icônes (y compris Windows 11 24H2+)
  autostart.rs   démarrage avec Windows
  config.rs      config.json
```

Options de test :

- `--multi` lance le programme même si une autre instance tourne ;
- `--quit-after N` le ferme au bout de N secondes ;
- `--demo-lyrics` affiche le fond au premier plan avec de fausses paroles, pour juger le rendu ;
- `--demo-island` fait passer la bulle par tous ses états (nouveau morceau, volume, ouverte, récemment joués).
