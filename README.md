# WallMusic

WallMusic est un fond d'écran animé pour Windows 10/11 qui réagit à la musique en cours de lecture :

- les couleurs viennent de la pochette, ou d'un thème ;
- les effets suivent la basse, les médiums et le tempo ;
- les paroles s'affichent synchronisées ;
- une encoche accrochée au bord de l'écran pilote la lecture, compte un minuteur et montre ce qui se passe sur le PC (chargeur, casque, téléchargements…).

Le programme est écrit en Rust, avec Direct3D 11 pour les effets et Direct2D pour le texte et l'encoche. Il tient en un seul `.exe` d'environ 1,2 Mo, sans rien à installer. Mesures à 60 images/s sur un écran 2880×1800 : environ 32 Mo de RAM et 6 à 15 % d'un cœur CPU.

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

- effet, intensité, vitesse, images par seconde (jusqu'au maximum de l'écran) ;
- couleurs (pochette, thèmes, couleur fixe) ;
- minuteur ;
- encoche (position, éléments affichés, ouvertures automatiques) et événements qu'elle montre ;
- paroles ;
- économie sur batterie, pause pour l'application au premier plan ;
- mises à jour, démarrage avec Windows.

Les modifications faites à la main dans `config.json` s'appliquent dans les 2 secondes, sans redémarrer.

## Réglages

Clic sur l'icône WallMusic (zone de notification) puis **Réglages…** : effet et ses réglages, intensité, vitesse, fluidité, couleurs, encoche et ses événements, paroles et options système. Chaque changement s'applique tout de suite sur le fond d'écran, qui sert d'aperçu, et il est enregistré dans `config.json`.

- **Fluidité** : de 24 images/s jusqu'au maximum de l'écran (90, 120, 144, 165 Hz…), détecté automatiquement. Quand la musique est en pause, le fond ralentit à 20 images/s.
- **Mode OLED** : le fond de la palette devient noir pur, les zones presque noires sont éteintes (pixels coupés) et toute l'image se décale lentement de quelques pixels pour éviter le marquage.

## Effets

| Effet | Rendu |
|---|---|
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
| `general.oled` | Mode OLED : noirs purs et léger décalage anti-marquage |
| `general.render_scale` | `auto`, ou de 0.25 à 1.0 : résolution interne des effets. Plus bas = moins de GPU |
| `theme.mode` | `cover` (couleurs de la pochette), `preset` ou `fixed` |
| `theme.preset` | `neon`, `sunset`, `ocean`, `pastel`, `forest`, `mono` |
| `theme.color` | Couleur du mode `fixed`, ex. `#4f78c8` |
| `theme.saturation` / `theme.brightness` | De 0 à 2 (1 = inchangé), appliqués à toutes les couleurs |
| `card.visible` | Affiche l'encoche |
| `island.position` | `top`, `top-left`, `top-right` ou `bottom` |
| `island.screen` | `primary`, ou `mouse` pour suivre l'écran où se trouve la souris |
| `island.scale` / `island.opacity` | Taille (0.6 à 1.6) ; opacité (0.3 à 1) |
| `island.open_delay_ms` | Temps de survol avant l'ouverture (150 par défaut) |
| `island.show_lyrics` / `show_times` / `show_volume` | Éléments affichés dans l'encoche ouverte |
| `island.pop_on_track` / `pop_on_volume` | Ouvertures automatiques : nouveau morceau, changement de volume |
| `island.hide_windows_volume` | Masque la fenêtre de volume de Windows quand l'encoche montre le volume (`true` par défaut) |
| `island.link` | Effet de l'encoche sur le fond d'écran, de 0 (coupé) à 2 (1 par défaut) |
| `island.compact` | Garde une pastille (pochette, égaliseur) pendant la musique, à la place du trait (`false` par défaut) |
| `island.timer_sound` | Sonnerie à la fin du minuteur |
| `island.events.*` | Événements montrés : `battery`, `audio`, `privacy`, `network`, `drives`, `downloads` (activés), `caps_lock`, `notifications` (désactivés) |
| `power.battery_saver` / `power.battery_fps` | Sur batterie : images par seconde limitées (30 par défaut, 15 avec l'économiseur Windows) |
| `power.pause_when` | Liste d'exe (ex. `["obs64.exe", "Resolve.exe"]`) qui mettent le fond en pause et cachent l'encoche |
| `power.pause_mode` | `foreground` (l'app est au premier plan) ou `running` (l'app est simplement lancée) |
| `updates.enabled` / `updates.repo` | Mises à jour automatiques ; dépôt GitHub `propriétaire/nom` à suivre (vide = dépôt officiel) |
| `text.*` | Polices et tailles. Les polices du dossier `Fonts` (ex. `Bonheur Royale`) sont disponibles |

## Encoche

Au repos, c'est un fin trait aux couleurs de la pochette, accroché au bord de l'écran (en haut au centre par défaut), qui ondule sur la basse. Il s'ouvre, change de forme et se replie d'un seul mouvement souple, à la manière de la Dynamic Island de l'iPhone.

- **Ouverture** : laissez la souris un instant dessus, ou poussez-la contre le bord de l'écran juste à côté.
- **Lecteur** : pochette, titre, artiste, ligne de paroles, boutons, volume, barre de progression avec les temps.
- **Sans musique** : elle s'ouvre sur l'heure, la date, la batterie (PC et casque Bluetooth) et le minuteur.
- **Récemment joués** : le bouton horloge affiche les derniers morceaux. Un clic en lance la recherche dans le lecteur d'origine (Spotify, Deezer) ou sur YouTube, car Windows ne permet pas de rejouer directement un morceau passé dans une autre application. L'historique est gardé dans `history.json`.
- **Gestes** : clic sur le trait = lecture/pause, molette = volume, clic molette = morceau suivant, clic droit = menu.

### Le fond d'écran répond

L'encoche et le fond ne font qu'un : l'image s'écarte autour d'elle comme de l'eau, et ce qui s'y passe se propage sur tout l'écran.

| Dans l'encoche | Sur le fond |
|---|---|
| Elle s'ouvre, change de forme, une bulle se détache | Une onde part d'elle et traverse l'image |
| Nouveau morceau | Les nouvelles couleurs se répandent depuis l'encoche, comme de l'encre |
| Chargeur branché | Une lueur verte monte jusqu'au niveau de la batterie |
| Batterie faible | Deux respirations rouges sur les bords |
| Fin du minuteur | Les bords pulsent en orange tant qu'il sonne |
| Plus d'Internet | Les couleurs s'éteignent (20 s au plus) et reviennent en vague avec la connexion |
| Autres événements | Une onde de leur couleur |

Tout se fait dans le shader de l'effet affiché, sans passe supplémentaire : rien n'est calculé quand rien ne bouge. Si les animations de Windows sont désactivées, seules les lueurs restent. Réglage : « Effet sur le fond », ou `island.link`.

### Minuteur

Il se lance depuis l'encoche (bouton chronomètre) ou le menu de l'icône. Le temps restant reste visible dans une pastille : un clic met en pause, le survol ouvre les commandes. Si de la musique joue en même temps, la pochette se détache dans une petite bulle à côté.

Il continue pendant la veille et après un redémarrage de WallMusic (`timer.json`). À la fin, l'encoche s'ouvre et sonne 25 s au plus, même par-dessus une application en plein écran (sauf pendant une présentation).

### Événements

| Événement | Ce que montre l'encoche |
|---|---|
| Batterie | Chargeur branché ou débranché, batterie pleine, batterie faible (20, 10 et 5 %) |
| Sortie audio | Nom du casque ou des enceintes, et batterie des appareils Bluetooth |
| Micro et caméra | L'application qui commence à les utiliser, puis un point orange (micro) ou vert (caméra) tant que ça dure |
| Connexion | Perte d'Internet de plus de 4 s, et retour |
| Clés USB et disques | Nom du disque ; un clic l'ouvre |
| Téléchargements | Fichier terminé dans le dossier Téléchargements ; un clic le montre dans l'Explorateur |
| Verrouillage majuscules | Activé ou désactivé (option) |
| Notifications de Windows | Titre et texte (option). Rien ne s'affiche en mode « Ne pas déranger » |

Chaque événement se coupe séparément. Tout est lu sur le PC, rien n'est envoyé ni enregistré.

### Discrétion

- Les alertes passent chacune à leur tour. Celles du même sujet se remplacent, et celles qui ont trop attendu sont oubliées. La souris posée dessus les garde à l'écran.
- Une alerte qui s'ouvre sous la souris devient translucide et laisse passer les clics jusqu'à ce que la souris s'éloigne.
- L'encoche ne s'ouvre pas quand vous déplacez une fenêtre ou un fichier vers le bord.
- Elle se cache quand un jeu ou une vidéo est en plein écran. Seules la fin du minuteur et une batterie à 10 % ou moins passent.
- Si les animations de Windows sont désactivées, elle bouge sans rebond.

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
  island.rs      encoche au bord de l'écran : vues, mouvements, souris
  link.rs        lien entre l'encoche et le fond (ondes, lueurs)
  popups.rs      masque la fenêtre de volume de Windows à son ouverture
  activity.rs    file des alertes, minuteur, règles de la batterie
  system.rs      surveillance de Windows (batterie, son, micro, réseau, disques, téléchargements)
  draw.rs        icônes, anneaux, batterie, chiffres de l'encoche
  history.rs     morceaux récemment joués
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
- `--demo-island [N]` fait passer l'encoche par tous ses états, à partir de la seconde N ;
- `--test-mouse` remplace la position de la souris par celle reçue en messages, pour tester le survol ;
- `WALL_SHEET=dossier cargo test sheet -- --ignored` rend hors écran des images de l'effet de l'encoche sur le fond.
