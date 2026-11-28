# sight

**Le chat vocal privé pour jouer en ligne : rapide, chiffré, sur invitation.**

sight relie les joueurs directement entre eux quand c'est possible, et passe par votre propre serveur
sinon. La voix est chiffrée de bout en bout : même le serveur ne peut pas l'écouter. Pas de compte,
pas d'entreprise entre vous : une invitation suffit.

| | sight | Discord |
|---|---|---|
| Latence (bouche → oreille, via Internet) | **≈ 100 ms** | 225 ms |
| Chiffrement de bout en bout | ✅ | ✅ |
| Compte nécessaire | Non | Oui |
| Serveur | Le vôtre | Celui de Discord |

→ Détails et méthode : [LATENCE.md](LATENCE.md)

> [!TIP]
> **Casque conseillé.** Sur haut-parleurs, cochez **Annulation d'écho** : vos amis ne s'entendront
> pas en écho, au prix de 8 ms de latence (désactivée par défaut).

---

## Télécharger

Tout est sur la page [**Releases**](../../releases/latest).

| Plateforme | Appli (fenêtre) | Version terminal (minimale) |
|---|---|---|
| Windows | `sight.exe` | `sight-terminal.exe` |
| macOS 12.3+ (Apple Silicon et Intel) | `sight.dmg` | `sight-terminal.dmg` |
| Android 8+ | `sight.apk` | — |

L'appli et la version terminal sont **aussi rapides l'une que l'autre** : la voix passe par le même
code. L'appli est simplement plus confortable.

Tout le monde doit avoir **la même version** (v0.6 ou plus) : entre une v0.6 et une plus ancienne,
on ne s'entend pas. Depuis la v0.9 (avec un serveur à jour), l'appli prévient en rouge quand
quelqu'un dans l'appel n'a pas la même version que vous, et dit laquelle.

### Premier lancement

<details>
<summary><b>Windows</b></summary>

1. Double-cliquer sur le `.exe`.
2. SmartScreen s'affiche → **Informations complémentaires** → **Exécuter quand même**.
3. Le pare-feu demande l'accès → **Autoriser**. Sinon la voix passe toujours par le serveur, un peu
   plus lentement.

</details>

<details>
<summary><b>macOS</b></summary>

1. Ouvrir le `.dmg` et glisser l'appli dans **Applications**, puis la lancer depuis Applications.
2. macOS refuse (appli non signée) → **Réglages Système** → **Confidentialité et sécurité** →
   **Ouvrir quand même**, puis relancer.
3. Accès au micro demandé → **Autoriser**. La version terminal s'ouvre dans le Terminal, c'est donc
   le Terminal qui demande le micro.

</details>

<details>
<summary><b>Android</b></summary>

1. Télécharger `sight.apk` sur le téléphone et l'ouvrir. Autoriser l'installation depuis le
   navigateur si Android le demande.
2. Ensuite l'appli propose elle-même les nouvelles versions : un bouton **Mettre à jour** apparaît
   avant d'entrer dans un appel. La première fois, Android demande d'autoriser sight à installer
   des applis. Seule exception : depuis une version d'avant la v0.11 (appelée « voix », ou signée
   avec l'ancienne clé), **désinstaller d'abord l'ancienne**, puis installer `sight.apk` à la main.

</details>

<details>
<summary><b>Linux</b> (version terminal, à compiler)</summary>

```sh
sudo apt install cmake libasound2-dev
cargo run --release --bin client   # demande l'invitation
```

</details>

---

## Utiliser sight

### L'appli (PC, Mac, Android)

1. Copier l'invitation reçue, puis **Coller**. Seule l'adresse s'affiche, jamais la clé.
2. Écrire **ton nom** : c'est lui que les autres voient. Il est obligatoire.
3. **Rejoindre**.
4. Choisir le micro et la sortie dans les listes, même pendant l'appel. Si l'un d'eux lâche
   (casque débranché, pilote planté), sight passe tout seul sur celui du système, sinon sur le
   suivant qui marche, et l'affiche. Partout, y compris dans la version terminal.

Pendant l'appel, la liste des joueurs s'affiche : l'initiale de celui qui parle est entourée de
vert, et un micro ou un casque barré en rouge signale qui a coupé quoi. Trois boutons ronds en bas :
**Micro**, **Son** et **Raccrocher** (rouges quand ils coupent).
Micro coupé, rien ne part, mais la barre continue de bouger pour montrer que le micro marche. Les
deux se réinitialisent au raccrochage.

À côté de chaque joueur, sa connexion : son ping vers le serveur (le vôtre sur votre ligne),
**direct** si sa voix vous arrive sans passer par le serveur, sinon **relais**, et la part de sa
voix perdue en route quand il parle (« 3 % perdus »). En rouge au-delà de 150 ms ou de 5 % perdus.
Deux joueurs du même nom apparaissent comme « Léa » et « Léa (2) », chacun avec son volume et sa
caméra.

Les réglages sont dans le panneau de gauche sur PC et Mac (le bouton en bas à gauche le cache ou
l'affiche, retenu), et derrière l'icône en haut à droite sur Android. Deux réglages audio retenus : **Réduction de bruit** (+10 ms, activée) et
**Annulation d'écho** (+8 ms, à cocher seulement sans casque). Pour la latence la plus basse,
décochez les deux. Sur PC et Mac, **Thème** : Système (suit le mode clair ou sombre de l'ordinateur),
Clair ou Sombre.

La barre du micro montre votre niveau. Le **trait** est le seuil au-delà duquel la voix est
envoyée : `−` et `+` le règlent (un curseur sur Android). L'appli retient l'invitation et le seuil,
ainsi que les périphériques sur PC et Mac.

Sur Android, l'appel passe comme un appel téléphonique : son volume est celui des appels, réglé à
part du son du jeu ou des vidéos (les touches de volume le changent pendant l'appel). La sortie
propose aussi l'**Écouteur du téléphone**, à porter à l'oreille. Sur Android 12 et plus, un casque
Bluetooth passe en mode « appel » (micro et son ensemble, mono et de moindre qualité, comme au
téléphone), pris dès qu'il se connecte, même en cours d'appel ; son micro apparaît aussi dans la
liste. Débrancher ou éteindre un casque en cours d'appel repasse le micro et la sortie sur
**Automatique**. Pendant un appel téléphonique, sight coupe le micro et le son, puis les remet comme
avant à la fin. L'écran ne se met pas en veille tant que l'appli est affichée pendant un appel.

**Chat** : pendant l'appel, on peut aussi s'écrire (un panneau à droite sur PC et Mac, qui monte du
bas sur Android ; dans la version terminal, tout texte qui n'est pas une commande). Chiffré comme
la voix, le serveur le garde sans pouvoir le lire, et le montre à ceux qui arrivent, tant que
quelqu'un est dans l'appel : quand le dernier part, il est effacé. Il faut un serveur à jour. Son
bouton l'ouvre ou le ferme ; fermé, une pastille compte les messages des autres arrivés depuis. Sur
Android, quand sight n'est pas à l'écran, ces messages arrivent aussi en notification ; la toucher
ouvre le chat.

Un son de deux notes quand quelqu'un rejoint l'appel (montantes) ou le quitte (descendantes),
vous compris.

**Volume de chacun** : sur PC et Mac, `−` et `+` à côté de chaque joueur (de 0 à 200 %) ; sur
Android, toucher le joueur ouvre un curseur. Retenu d'un appel à l'autre, par nom.

Sur Android, **Automatique** suit le casque branché. L'appel continue écran éteint ou dans une autre
appli : la notification « Appel sight en cours » permet de couper le micro ou de raccrocher. Fermer
l'appli raccroche.

### Caméra et partage d'écran

Pendant l'appel, **Caméra** et **Écran** (verts quand ils sont actifs) dans la barre du bas, sur
PC, Mac et Android.

- **Écran** ouvre un panneau : la qualité (720p, 1080p… ou la taille de l'écran), le nombre
  d'images par seconde (15, 30 ou 60) et **Partager aussi le son** (le jeu, une vidéo, sans les
  voix de l'appel). Sur PC et Mac, aussi le choix de l'écran et le débit envoyé.
- La caméra part en 640×360 à 30 images par seconde (environ 0,5 Mbit/s), droite que le
  téléphone soit tenu en portrait ou en paysage. Sur Android, le bouton en haut à droite de
  **Ta caméra** passe de la caméra avant à celle de dos.
- Un téléphone qu'on tourne pendant le partage (un jeu en paysage) : l'image envoyée tourne aussi.
- **PC et Mac** : l'appel s'affiche en grille dans la fenêtre, une tuile par joueur (sa caméra, ou
  son initiale entourée de vert quand il parle) et une par écran partagé, les vôtres compris ; un
  clic en agrandit une. Arrêter le partage depuis le système (barre des menus du Mac) éteint aussi
  le bouton. **Android** : une grille dans l'appli, un toucher affiche
  une vidéo en plein écran.
- Deux modes, choisis tout seuls. Sans vidéo dans l'appel : **performance**, la voix passe le
  plus vite possible. Dès qu'une caméra ou un écran est partagé : **qualité**, les images
  s'affichent à un rythme régulier même si le réseau hoquette (environ 60 ms de mise en
  mémoire), et la voix de celui qui partage attend d'autant pour rester synchro avec son image.
  Quand la vidéo s'arrête, la voix rattrape son retard sans coupure.
- Réseau qui faiblit (images perdues, connexion qui sature) : la vidéo envoyée baisse d'un cran
  (taille et débit), jusqu'à trois fois, en gardant le même nombre d'images par seconde. Elle
  remonte d'un cran après 10 s sans problème.
- La vidéo et le son de l'écran passent par le serveur, chiffrés comme la voix : chacun n'envoie
  son image qu'une fois. Le son d'un écran partagé s'entend aussi dans la version terminal.
- Autorisations demandées la première fois : caméra et enregistrement de l'écran (Mac) ; caméra,
  puis la capture de l'écran à chaque partage (Android, c'est le système qui l'impose).
- Le son de l'écran : Windows 10 (mise à jour de mai 2020) et plus, macOS 13 et plus, Android 10
  et plus. Sur Android, une appli peut refuser qu'on capture son son.

La version terminal ne montre pas la vidéo.

### L'overlay : qui parle, par-dessus le jeu

Comme celui de Discord : une petite liste des joueurs en haut à gauche de l'écran, au premier plan,
où le nom de celui qui parle s'allume en vert.

- **PC et Mac** : affiché pendant les appels, sauf si vous coupez **Overlay en jeu** dans la
  partie Audio (choix retenu). Il ne prend jamais le clavier ni la souris au jeu : les clics le
  traversent. **Opacité du fond de l'overlay** (`−`/`+`, de 0 à 100 %) règle sa transparence.
- **Android** : activer **Overlay en jeu** dans la partie Audio, puis autoriser sight
  dans le réglage qu'Android ouvre. La liste flotte au-dessus du jeu dès que vous quittez l'appli, et
  laisse passer les touches.

> [!NOTE]
> Sur PC, un jeu en **plein écran exclusif** passe par-dessus toutes les fenêtres, l'overlay compris :
> choisir le mode **fenêtré sans bordure** (« borderless ») du jeu. Discord, lui, dessine dans le jeu
> en y injectant du code, ce que sight ne fait pas (et que certains anti-triche refusent).

### La version terminal

- Au lancement, coller l'invitation, écrire son nom, puis choisir le micro et la sortie par leur
  numéro (**Entrée** = périphérique par défaut).
- Une ligne montre en permanence le niveau du micro, le seuil (`|`), si la voix part
  (« ● voix envoyée »), le nombre de connectés et le nom de ceux qui parlent (« ◆ Léa »).
- Pendant l'appel, puis Entrée : `m` change de micro, `s` de sortie, `c` coupe ou rétablit le micro,
  `a` coupe ou rétablit le son, `b` la réduction de bruit, `e` l'annulation d'écho.
- Seuil personnalisé : `sight-terminal 0.02` (défaut `0.01`).
- L'invitation se colle au lancement, ou passe par la variable `SIGHT_INVITE`. Jamais en argument :
  la ligne de commande est visible de tous les utilisateurs de la machine et reste dans l'historique.

> [!TIP]
> Le micro coupe vos mots ? Baissez le seuil. Il laisse passer le bruit ? Montez-le.

---

## Sécurité

- **L'invitation est la clé.** Elle contient un secret de 256 bits : sans elle, impossible d'entrer ou
  d'écouter. Envoyez-la en privé.
- **Chiffrement de bout en bout** (ChaCha20-Poly1305). Le serveur relaie la voix sans pouvoir la lire.
- **Qui est là ?** Le nombre de connectés est toujours affiché : une personne en trop se voit tout
  de suite.
- **Exclure quelqu'un** : `sudo sight-invite --nouvelle` sur le serveur. Tout le monde est coupé, y compris en
  liaison directe, et revient avec la nouvelle invitation.

> [!WARNING]
> L'invitation reste lisible dans le journal système du VPS : toute personne ayant un accès
> administrateur au VPS peut la lire.

---

## Héberger le serveur (VPS Linux)

```sh
# 1. Outils (Debian/Ubuntu)
sudo apt install -y build-essential git
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env

# 2. Code (dépôt privé : `gh auth login` ou un token GitHub)
git clone https://github.com/emmanuellion/sight.git && cd sight
cargo build --release --bin serveur --no-default-features
sudo cp target/release/serveur /usr/local/bin/sight-serveur

# 3. Service qui redémarre tout seul (remplacer IP_DU_VPS)
sudo tee /etc/systemd/system/sight.service >/dev/null <<'UNIT'
[Unit]
Description=Serveur vocal sight
After=network-online.target

[Service]
ExecStart=/usr/local/bin/sight-serveur IP_DU_VPS:4000
DynamicUser=yes
StateDirectory=sight
Restart=always

[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl enable --now sight

# 4. Ouvrir le port UDP (et dans le pare-feu de l'hébergeur s'il en a un)
sudo ufw allow 4000/udp

# 5. L'invitation à envoyer aux joueurs (gardée aux redémarrages et mises à jour)
sudo install -m 755 sight-invite /usr/local/bin/
sudo sight-invite

# 6. (Facultatif) Annoncer sur Discord chaque joueur qui rejoint ou quitte. Un joueur revenu
#    dans les 5 min (connexion coupée, appli relancée), reconnu à son nom, n'est pas annoncé :
#    son départ ne l'est qu'après 5 min d'absence. Ajouter dans [Service]
#    Environment=SIGHT_WEBHOOK=https://discord.com/api/webhooks/…
sudo apt install -y curl
sudo systemctl edit sight && sudo systemctl restart sight
```

| Commande | Effet |
|---|---|
| `sudo sight-invite` | Affiche l'invitation. Elle ne change ni aux redémarrages du serveur ou du VPS, ni aux mises à jour. |
| `sudo sight-invite --nouvelle` | Nouvelle invitation. L'ancienne ne marche plus, les joueurs reviennent avec la nouvelle. |
| `./sight-update` (dans le dossier cloné) | Mise à jour : récupère le code, recompile, remplace le serveur et redémarre. L'invitation reste la même : rien à faire pour les joueurs. Un serveur installé sous l'ancien nom « voix » passe à « sight » au passage, webhook et invitation compris. La première fois : `git fetch && git reset --hard origin/main && ./sight-update`. |

---

## Développer

```sh
cargo test --release                                      # tests
cargo run --release --bin client                       # version terminal
cargo run --release --bin app --features app              # appli de bureau (GPUI)
cargo run --release --bin serveur -- 127.0.0.1:4000       # serveur local
cargo run --release --example latence                     # mesure de latence (LATENCE.md)
```

**Publier une version** : pousser un tag `v*` (par exemple `git tag v0.5.0 && git push origin v0.5.0`).
La CI compile et publie les 5 fichiers de la release.

**Ou sans GitHub Actions**, depuis un Mac avec `rustup` (`brew install rustup`) et Docker : pousser
le tag, puis `release/build.sh v0.8.0`. Les dmg sont compilés sur le Mac, l'exe Windows et l'APK
dans Docker (`release/Dockerfile`), puis les 5 fichiers sont publiés avec `gh`. Ajouter
`--no-publish` pour seulement les compiler dans `dist/<tag>/`.

L'APK est signé avec `~/.android/debug.keystore` du Mac (créé au premier build) : **en garder une
copie**, sans elle chaque joueur Android devra désinstaller une fois. Pour que la CI signe avec la
même clé : `base64 < ~/.android/debug.keystore | gh secret set ANDROID_DEBUG_KEYSTORE`.

<details>
<summary><b>Compiler l'appli Android à la main</b></summary>

SDK Android, NDK et JDK 17+ installés, puis :

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
cargo ndk -P 26 -t arm64-v8a -t x86_64 --link-libcxx-shared -o android/src/main/jniLibs build --release -p sight-android
cd android && ./gradlew assembleDebug   # → build/outputs/apk/debug/sight-debug.apk
```

</details>

<details>
<summary><b>Comment ça marche</b></summary>

- UDP, codec Opus en trames de 10 ms.
- Vidéo : H.264 (OpenH264), découpée en paquets de 1 100 octets chiffrés comme la voix, envoyée au
  serveur qui la redistribue ; le son d'un écran partagé suit le même chemin (Opus à 64 kbit/s). Un morceau perdu : l'image suivante complète est demandée à
  l'envoyeur, rien d'abîmé ne s'affiche entre-temps.
- Réduction de bruit sur le micro (RNNoise) : ventilateur, souffle de la pièce, rue… sont retirés
  avant l'envoi, la voix passe. Coût mesuré : 10 ms de latence. Activée par défaut, désactivable.
- Annulation d'écho (AEC3 de WebRTC, comme Chrome et Meet) : sans casque, le micro entend les
  haut-parleurs ; ce son est retiré avant l'envoi. Coût mesuré : 8 ms, moins de 1 % d'un cœur.
  Désactivée par défaut : à cocher sur haut-parleurs. Les deux désactivées, le micro part tel quel.
- Chaque paquet part à la fois en direct vers les autres joueurs et vers le serveur : le premier
  arrivé est joué, le chemin le plus rapide gagne toujours.
- Coupure réseau (Wi-Fi qui décroche, téléphone qui passe en 4G) : après 6 s sans nouvelles du
  serveur, le client rejoint l'appel tout seul avec la même invitation. Une coupure d'une dizaine
  de secondes ne fait donc pas raccrocher (l'appli affiche « Reconnexion… »). Une invitation révoquée, elle, échoue et l'appel se termine.
- Les paquets de voix rejoués (enregistrés puis renvoyés par un tiers) sont ignorés pendant l'appel.
  Changer d'invitation (`sudo sight-invite --nouvelle`) rend aussi inutilisables les appels enregistrés avant.
- Chaque paquet contient aussi une copie du précédent : un paquet perdu (Wi-Fi qui hoquette) est
  rejoué tel quel depuis le suivant, au lieu d'être remplacé par un son inventé qui rend la voix
  robotique. Discord et Meet font pareil.
- Côté réception, une file d'attente adaptative absorbe les variations du réseau : 10 ms au départ,
  10 ms de plus si des paquets (ou leurs copies) arrivent en retard, de retour à 10 ms après 5 s de
  calme.
- Le code de l'appel (`src/session.rs`) est commun à la version terminal, à l'appli de bureau et à
  Android.

</details>
