# sight

**Le chat vocal privé pour jouer entre amis : deux fois plus rapide que Discord, chiffré de bout
en bout, sur votre propre serveur.**

Une invitation suffit : pas de compte, pas d'entreprise entre vous. sight relie les joueurs
directement quand c'est possible et passe par votre serveur sinon. Même lui ne peut ni écouter la
voix ni lire le chat ou les fichiers.

| | sight | Discord |
|---|---|---|
| Latence (bouche → oreille, via Internet) | **≈ 100 ms** | 225 ms |
| Chiffrement de bout en bout | ✅ | ✅ |
| Compte nécessaire | Non | Oui |
| Serveur | Le vôtre | Celui de Discord |

→ Mesures et méthode : [LATENCE.md](LATENCE.md) · Nouveautés de chaque version : [CHANGELOG.md](CHANGELOG.md)

---

## Télécharger

Tout est sur la page [**Releases**](../../releases/latest).

| Plateforme | Appli | Version terminal (minimale) |
|---|---|---|
| Windows 10+ | `sight.exe` | `sight-terminal.exe` |
| macOS 12.3+ (Apple Silicon et Intel) | `sight.dmg` | `sight-terminal.dmg` |
| Android 8+ | `sight.apk` | — |
| Linux x86-64 (Ubuntu 24.04+, Debian 13+, Fedora 40+…) | `sight-linux` | `sight-terminal-linux` |

Ensuite, **l'appli se met à jour toute seule** : un bouton **Installer** apparaît quand une
nouvelle version sort. Tout le monde dans l'appel doit avoir la même version ; sight prévient en
rouge quand ce n'est pas le cas.

<details>
<summary><b>Premier lancement sur Windows</b></summary>

1. Double-cliquer sur `sight.exe`. Le garder dans un dossier à vous (Téléchargements, Bureau…),
   pas dans Program Files : les mises à jour le remplacent.
2. SmartScreen s'affiche → **Informations complémentaires** → **Exécuter quand même**. Les mises à
   jour suivantes ne le redemandent pas.
3. Le pare-feu demande l'accès → **Autoriser**. Sinon tout passe par le serveur, un peu plus lentement.

</details>

<details>
<summary><b>Premier lancement sur macOS</b></summary>

1. Ouvrir le `.dmg` et glisser sight dans **Applications**.
2. macOS refuse (appli non signée par Apple) → **Réglages Système** → **Confidentialité et
   sécurité** → **Ouvrir quand même**, puis relancer.
3. Autoriser le micro. Après une mise à jour, macOS peut redemander la caméra et l'écran.

</details>

<details>
<summary><b>Premier lancement sur Linux</b></summary>

1. Garder `sight-linux` dans un dossier à vous (pas dans `/usr/bin` : les mises à jour le
   remplacent), le rendre exécutable puis le lancer : `chmod +x sight-linux && ./sight-linux`.
2. Il utilise ce qu'un bureau a d'habitude (ALSA, PipeWire, Vulkan). S'il manque quelque chose,
   sur Debian ou Ubuntu :
   `sudo apt install libasound2t64 libpipewire-0.3-0t64 libgbm1 libxkbcommon-x11-0 mesa-vulkan-drivers`.
3. Sur Wayland, partager l'écran passe par la fenêtre de partage du bureau.

</details>

<details>
<summary><b>Premier lancement sur Android</b></summary>

Télécharger `sight.apk` sur le téléphone et l'ouvrir (autoriser l'installation depuis le
navigateur si Android le demande). Les versions suivantes s'installent depuis l'appli. Seule
exception : depuis une version d'avant la v0.11, désinstaller d'abord l'ancienne.

</details>

---

## En trois gestes

1. **Coller** l'invitation reçue (seule l'adresse s'affiche, jamais la clé).
2. Écrire **ton nom** : c'est lui que les autres voient.
3. **Rejoindre**.

> [!TIP]
> **Casque conseillé.** Sur haut-parleurs, activez **Annulation d'écho** dans les réglages : vos amis
> ne s'entendront pas en écho (8 ms de latence en plus).

---

## Fonctionnalités

✅ disponible · ➖ pas sur cette plateforme

| | Windows | macOS | Linux ⁶ | Android | Terminal |
|---|:---:|:---:|:---:|:---:|:---:|
| **Appel** | | | | | |
| Voix chiffrée de bout en bout, en direct ou par le serveur | ✅ | ✅ | ✅ | ✅ | ✅ |
| Réduction de bruit (ventilateur, rue…) et annulation d'écho | ✅ | ✅ | ✅ | ✅ | ✅ |
| Seuil de voix réglable, micro coupé, son coupé | ✅ | ✅ | ✅ | ✅ | ✅ |
| Micro et sortie au choix, bascule automatique si l'un lâche | ✅ | ✅ | ✅ | ✅ | ✅ |
| Volume de chaque joueur (0 à 200 %), le couper pour soi seul | ✅ | ✅ | ✅ | ✅ | ➖ |
| Qualité de connexion de chacun, en barres de couleur, et son détail (gigue, débit) | ✅ | ✅ | ✅ | ✅ | ➖ |
| Historique de la connexion de chacun sur 5 minutes | ✅ | ✅ | ✅ | ✅ | ➖ |
| Sons d'arrivée, de départ et de mention | ✅ | ✅ | ✅ | ✅ | ✅ |
| Reconnexion automatique après une coupure réseau | ✅ | ✅ | ✅ | ✅ | ✅ |
| Appel en arrière-plan, écran éteint, notification pour raccrocher | ➖ | ➖ | ➖ | ✅ | ➖ |
| **Vidéo** | | | | | |
| Caméra | ✅ | ✅ | ✅ | ✅ | ➖ |
| Partage d'écran (qualité et images/s au choix) | ✅ | ✅ | ✅ | ✅ | ➖ |
| Partager une seule fenêtre, avec le son de son appli | ✅ | ✅ ⁵ | X11, sans le son | ➖ | ➖ |
| Ne plus recevoir la caméra ou l'écran de quelqu'un (pour soi, ménage la connexion) | ✅ | ✅ | ✅ | ✅ | ➖ |
| Recevoir l'écran de quelqu'un en version légère (**Économe**, 0,3 Mbit/s) | ✅ | ✅ | ✅ | ✅ | ➖ |
| Proposition d'alléger les vidéos quand la connexion n'arrive plus à suivre | ✅ | ✅ | ✅ | ✅ | ➖ |
| Son de l'écran partagé | ✅ ¹ | ✅ ² | entendu seulement | ✅ ³ | entendu seulement |
| Grille des vidéos, une en grand d'un clic | ✅ | ✅ | ✅ | ✅ | ➖ |
| **Chat** | | | | | |
| Messages chiffrés, gardés le temps de l'appel | ✅ | ✅ | ✅ | ✅ | ✅ |
| Réponses, réactions avec n'importe quel émoji | ✅ | ✅ | ✅ | ✅ | ➖ |
| Modifier ou supprimer ses messages | ✅ | ✅ | ✅ | ✅ | ➖ |
| Épingler un message en haut du chat | ✅ | ✅ | ✅ | ✅ | ➖ |
| Aperçu des liens (titre, description, image) | ✅ | ✅ | ✅ | ✅ | ➖ |
| « Léa écrit… » | ✅ | ✅ | ✅ | ✅ | ➖ |
| Mentions `@nom` et `@tous` (son et surlignage) | ✅ | ✅ | ✅ | ✅ | son seulement |
| Fichiers, images et vidéos jusqu'à 1 Go | ✅ | ✅ | ✅ | ✅ | ➖ |
| Images, GIF animés et vidéos affichés et lus dans le chat | ✅ | ✅ | ✅ | ✅ | ➖ |
| Glisser ou coller un fichier dans le chat | ✅ | ✅ | ✅ | ✅ ⁴ | ➖ |
| Notifications quand l'appli n'est pas à l'écran | ➖ | ➖ | ➖ | ✅ | ➖ |
| **Confort** | | | | | |
| Overlay « qui parle » par-dessus le jeu | ✅ | ✅ | en partie ⁷ | ✅ | ➖ |
| Thème clair, sombre ou celui du système | ✅ | ✅ | ✅ | ✅ | ➖ |
| Mises à jour intégrées | ✅ | ✅ | ✅ | ✅ | ➖ |

¹ Windows 10 (mai 2020) et plus · ² macOS 13 et plus · ³ Android 10 et plus, si l'appli partagée
le permet · ⁴ coller une image ou en insérer une depuis le clavier : Android 12 et plus ·
⁵ pas encore essayé sur un Mac · ⁶ nouveau, encore peu essayé · ⁷ X11 : par-dessus le jeu, mais
les clics ne le traversent pas ; Wayland ne laisse pas une appli se placer au-dessus des autres

---

## Pendant l'appel

**Les joueurs.** L'initiale de celui qui parle s'entoure de vert ; un micro ou un casque barré dit
qui a coupé quoi. À côté de chacun, sa connexion en barres : 3 vertes (bonne), 2 orange (plus de
80 ms ou 2 % de voix perdue), 1 rouge (plus de 150 ms ou 5 %). Le survol en donne le détail : ping,
**direct** ou **relais** (par le serveur), part de la voix perdue.

**Le chat.** Un panneau à droite sur PC et Mac, qui monte du bas sur Android (on le referme en le
glissant vers le bas). Fermé, une pastille compte les messages des autres ; un « @ » rouge si
quelqu'un vous a mentionné.

- **Répondre** et **réagir** : au survol d'un message sur PC et Mac, par un appui long sur Android.
  Les derniers émojis utilisés sont proposés en premier, **+** ouvre tous les autres avec une
  recherche (« cœur », « rire »…). Toucher une réaction à nouveau la retire.
- **Modifier** ou **supprimer** un de ses messages, au même endroit. Les autres voient « (modifié) »
  ou « Message supprimé ».
- **Épingler** un message (n'importe lequel, par n'importe qui) : il reste en haut du chat.
- **Liens** : l'appli de celui qui envoie un lien en lit la page et ajoute un aperçu (titre,
  description, image). Les autres ne visitent rien : l'image passe par le serveur, chiffrée.
- **Mentionner** : `@nom` (Tab complète sur PC et Mac, des suggestions s'affichent sur Android), ou
  cliquer sur le nom de quelqu'un dans le chat. `@tous` pour tout le monde.
- **Partager un fichier** : le trombone, glisser le fichier sur le chat ou coller une image.
  Les images des autres s'affichent directement ; le reste se télécharge d'un clic. Un gros
  fichier ne ralentit jamais la voix.
- Le serveur garde messages et fichiers tant que quelqu'un est dans l'appel, sans pouvoir les
  lire, et les efface quand le dernier part.

**Caméra et écran.** Les boutons **Caméra** et **Écran** de la barre du bas (verts quand ils sont
actifs). **Écran** ouvre un panneau : l'écran entier ou **une fenêtre** seule (PC et Mac), qualité
(720p, 1080p ou taille réelle), images par seconde (15, 30 ou 60) et **Partager aussi le son** (le
jeu, une vidéo, sans les voix de l'appel ; pour une fenêtre, le son de son appli seulement). Sur
Android, la caméra passe de l'avant à l'arrière d'un toucher.

**Connexion faible ?** Sur l'écran partagé de quelqu'un, **Économe** le reçoit en version légère
(5 images par seconde, le texte reste lisible, environ 0,3 Mbit/s au lieu de plusieurs), avec son
son. Le bouton en forme d'œil, sur une caméra ou un écran, arrête de le recevoir. Dans les deux
cas, le serveur ne vous envoie que ça, sans rien changer pour celui qui partage ni pour les autres.
Quand les images arrivent mal, sight propose de lui-même d'**alléger** les vidéos. Le haut-parleur
à côté du volume d'un joueur le coupe pour vous seul. Le survol de ses barres de connexion montre
le détail et les 5 dernières minutes.

**L'overlay.** Une petite liste des joueurs en haut à gauche de l'écran, par-dessus le jeu, où celui
qui parle s'allume en vert. Les clics le traversent. Sur Android, l'activer dans les réglages puis
autoriser sight à s'afficher par-dessus les autres applis.

> [!NOTE]
> Sur PC, un jeu en **plein écran exclusif** passe par-dessus toutes les fenêtres : choisir le mode
> **fenêtré sans bordure** du jeu. Discord, lui, injecte du code dans le jeu, ce que sight ne fait
> pas (et que certains anti-triche refusent).

**Les réglages.** Le panneau de gauche sur PC et Mac (le bouton en bas à gauche le replie), l'icône
en haut à droite sur Android. Micro, sortie, seuil de voix (le trait sur la barre du micro),
réduction de bruit, annulation d'écho, overlay, thème. Tout est retenu, comme le volume de chacun.

<details>
<summary><b>Sur Android</b></summary>

- L'appel passe comme un appel téléphonique : les touches de volume règlent son volume, à part de
  celui du jeu. La sortie propose aussi l'**Écouteur du téléphone**.
- Un casque Bluetooth passe en mode appel (micro et son ensemble) dès qu'il se connecte.
- L'appel continue écran éteint ou dans une autre appli ; la notification « Appel sight en cours »
  permet de couper le micro ou de raccrocher. Un vrai appel téléphonique coupe le micro et le son
  le temps de l'appel.

</details>

<details>
<summary><b>La version terminal</b></summary>

- Au lancement : coller l'invitation, écrire son nom, choisir le micro et la sortie par leur numéro
  (**Entrée** = par défaut). L'invitation peut aussi passer par la variable `SIGHT_INVITE`, jamais
  en argument (visible de tous les utilisateurs de la machine).
- Une ligne montre le niveau du micro, le seuil (`|`), le nombre de connectés et qui parle.
- Puis Entrée : `m` change de micro, `s` de sortie, `c` coupe le micro, `a` le son, `b` la réduction
  de bruit, `e` l'annulation d'écho. Tout autre texte part dans le chat.
- Seuil personnalisé : `sight-terminal 0.02` (défaut `0.01`). Le micro coupe vos mots ? Baissez-le.

</details>

---

## Sécurité

- **L'invitation est la clé** : un secret de 256 bits, sans lequel on ne peut ni entrer ni écouter.
  Envoyez-la en privé.
- **Chiffrement de bout en bout** (ChaCha20-Poly1305) de la voix, de la vidéo, du chat et des
  fichiers. Le serveur relaie et garde sans pouvoir lire.
- **Qui est là ?** Le nombre de connectés est toujours affiché.
- **Exclure quelqu'un** : `sudo sight-invite --nouvelle` sur le serveur. Tout le monde est coupé,
  y compris en direct, et revient avec la nouvelle invitation.

> [!WARNING]
> L'invitation est lisible dans le journal système du VPS par quiconque y est administrateur.

---

## Héberger le serveur (VPS Linux)

```sh
# 1. Outils (Debian/Ubuntu)
sudo apt install -y build-essential git curl
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env

# 2. Code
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

# 5. L'invitation à envoyer aux joueurs
sudo install -m 755 sight-invite /usr/local/bin/
sudo sight-invite
```

| Commande | Effet |
|---|---|
| `sudo sight-invite` | Affiche l'invitation. Elle survit aux redémarrages et aux mises à jour. |
| `sudo sight-invite --nouvelle` | Nouvelle invitation : l'ancienne ne marche plus. |
| `./sight-update` (dans le dossier cloné) | Met le serveur à jour (code, compilation, redémarrage). L'invitation ne change pas. La première fois : `git fetch && git reset --hard origin/main && ./sight-update`. |

Les fichiers partagés vont dans `/var/lib/sight/fichiers` (4 Go au plus par appel) et sont effacés
quand l'appel se vide.

<details>
<summary><b>Annoncer les arrivées et départs sur Discord</b></summary>

Ajouter dans `[Service]` (`sudo systemctl edit sight`, puis `sudo systemctl restart sight`) :

```ini
Environment=SIGHT_WEBHOOK=https://discord.com/api/webhooks/…
```

Un joueur revenu dans les 5 minutes (connexion coupée, appli relancée) n'est pas annoncé.

</details>

---

## Développer

```sh
cargo test --release --features app                   # tous les tests
cargo run --release --bin app --features app          # appli de bureau (GPUI)
cargo run --release --bin client                      # version terminal
cargo run --release --bin serveur -- 127.0.0.1:4000   # serveur local
cargo run --release --example latence                 # mesure de latence (LATENCE.md)
```

**Publier une version** : pousser un tag `v*` (`git tag v0.13.0 && git push origin v0.13.0`). La
CI compile et publie les 7 fichiers, écrit les notes de la release à partir des commits depuis la
version précédente et met [CHANGELOG.md](CHANGELOG.md) à jour sur `main`. Chaque point du
changelog est un message de commit, coupé aux ` ; ` : les écrire pour les joueurs. La CI ayant
poussé ce commit, faire `git pull` avant de pousser à nouveau.

Sans GitHub Actions, depuis un Mac avec `rustup` et Docker : pousser le tag, puis
`release/build.sh v0.13.0` (`--no-publish` pour seulement compiler dans `dist/<tag>/`). Les deux
fichiers Linux ne viennent que de la CI.

L'APK est signé avec `~/.android/sight.keystore` (mot de passe dans `~/.android/sight.pass`) ; la
CI avec les secrets `SIGHT_KEYSTORE_BASE64` et `SIGHT_KEYSTORE_PASSWORD`. **En garder une copie** :
sans elle, plus aucune mise à jour ne s'installe par-dessus l'appli.

<details>
<summary><b>Linux et Android à la main</b></summary>

```sh
# Linux (Debian, Ubuntu) : la version terminal ne demande que cmake et libasound2-dev
sudo apt install build-essential pkg-config cmake libasound2-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libxcb1-dev libwayland-dev libpipewire-0.3-dev libgbm-dev \
  libfontconfig-dev libfreetype-dev libclang-dev
cargo run --release --bin app --features app
cargo run --release --bin client

# Android : SDK, NDK et JDK 17+ installés
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
cargo ndk -P 26 -t arm64-v8a -t x86_64 --link-libcxx-shared -o android/src/main/jniLibs build --release -p sight-android
cd android && ./gradlew assembleDebug   # → build/outputs/apk/debug/sight-debug.apk
```

</details>

<details>
<summary><b>Comment ça marche</b></summary>

- **Voix** : UDP, Opus en trames de 10 ms. Chaque paquet part à la fois en direct vers les autres
  et vers le serveur : le premier arrivé est joué. Il contient aussi une copie du précédent, pour
  rejouer un paquet perdu au lieu d'inventer un son robotique. Côté réception, une file adaptative
  (10 ms au départ) absorbe les variations du réseau.
- **Micro** : réduction de bruit RNNoise (+10 ms, activée par défaut) et annulation d'écho AEC3 de
  WebRTC (+8 ms, désactivée par défaut).
- **Vidéo** : H.264 (OpenH264) en paquets chiffrés. À deux, elle part en direct quand le chemin
  direct est aussi bon que le serveur : chacun mesure les deux chemins (pertes, retard) sur les
  paquets envoyés par les deux, et repasse par le serveur dès que le direct perd 5 points de plus
  ou arrive 15 ms plus tard. À trois ou plus, le serveur la redistribue : chacun ne l'envoie
  qu'une fois. Réseau qui faiblit : la qualité baisse d'un cran, jusqu'à trois fois, et remonte
  après 10 s de calme. Avec de la vidéo, la voix attend l'image pour rester synchro (≈ 60 ms).
- **Fichiers** : morceaux de 1 200 octets chiffrés avec une clé propre au fichier, transmise dans
  le chat. Le nombre de morceaux en vol suit le délai (comme LEDBAT, celui des mises à jour de
  Windows et macOS) : il baisse dès qu'une file d'attente dépasse 25 ms, la voix passe d'abord.
- **Coupure réseau** : après 6 s sans nouvelles du serveur, le client rejoint l'appel tout seul
  avec la même invitation. Une invitation révoquée échoue et l'appel se termine.
- **Rejeu** : les paquets enregistrés puis renvoyés par un tiers sont ignorés.
- **Mises à jour** : l'appli lit la dernière release GitHub et la télécharge avec `curl`. Le
  fichier n'est pas marqué « venu d'Internet », donc ni Gatekeeper ni SmartScreen ne le bloquent :
  pas besoin de certificat Apple ou Microsoft. Seul HTTPS en garantit l'origine, comme pour un
  téléchargement à la main.
- Le code de l'appel (`src/session.rs`) est commun à la version terminal, à l'appli de bureau et à
  Android.

</details>
