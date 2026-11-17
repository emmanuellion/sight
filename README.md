# voix

Chat vocal pour jouer en ligne : UDP, Opus 10 ms, pair-à-pair avec relais de secours,
chiffré de bout en bout, accessible uniquement sur invitation.

## Joueurs

**Windows** : télécharger `voix.exe` (page *Releases*), double-cliquer, coller l'invitation.
Au premier lancement :
- SmartScreen → « Informations complémentaires » → « Exécuter quand même » ;
- pare-feu → « Autoriser » (sinon pas de pair-à-pair : la voix passe par le serveur, un peu plus lentement).

**macOS** (Apple Silicon et Intel, macOS 11+) : télécharger `voix.dmg` (page *Releases*),
l'ouvrir et glisser `voix` dans Applications, puis lancer `voix` : il s'ouvre dans le Terminal.
Au premier lancement :
- macOS refuse (application non signée) → Réglages Système → Confidentialité et sécurité →
  « Ouvrir quand même », puis relancer `voix` ;
- accès au micro demandé pour le Terminal → « Autoriser ».

**Linux** : `sudo apt install cmake libasound2-dev`, puis `cargo run --release --bin client -- <invitation>`.

**Android** (8.0+) : télécharger `voix.apk` (page *Releases*) sur le téléphone et l'ouvrir ;
autoriser l'installation depuis le navigateur si Android le demande. Coller l'invitation,
« Rejoindre », autoriser le micro. Le micro et l'écoute se choisissent dans leurs listes, même
pendant l'appel (« Automatique » suit le casque branché). L'invitation et le seuil sont retenus.
L'écran reste allumé pendant l'appel : Android coupe le micro des applis en arrière-plan. Pour
installer une nouvelle version, désinstaller d'abord l'ancienne (chaque version est signée avec
une clé différente).

Au lancement (PC/Mac), choisir le micro et la sortie audio par leur numéro (Entrée = périphérique
par défaut). Ensuite, une ligne montre en permanence le niveau du micro, avec `|` pour le seuil
au-delà duquel la voix est envoyée (« ● voix envoyée »), et le nombre de connectés. Pendant
l'appel, `m` puis Entrée change de micro, `s` puis Entrée change de sortie.

Casque obligatoire (pas d'annulation d'écho). Si le micro coupe ou laisse passer le bruit,
ajuster le seuil : `voix.exe <invitation> 0.02` (défaut 0.01).

## Serveur (VPS Linux)

```sh
# 1. Outils (Debian/Ubuntu)
sudo apt install -y build-essential git
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env

# 2. Code (dépôt privé : `gh auth login` ou un token GitHub)
git clone https://github.com/emmanuellion/sight.git && cd sight
cargo build --release --bin serveur --no-default-features
sudo cp target/release/serveur /usr/local/bin/voix-serveur

# 3. Service qui redémarre tout seul (remplacer IP_DU_VPS)
sudo tee /etc/systemd/system/voix.service >/dev/null <<'UNIT'
[Unit]
Description=Serveur vocal voix
After=network-online.target

[Service]
ExecStart=/usr/local/bin/voix-serveur IP_DU_VPS:4000
DynamicUser=yes
Restart=always

[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl enable --now voix

# 4. Ouvrir le port UDP (et aussi dans le pare-feu de l'hébergeur s'il en a un)
sudo ufw allow 4000/udp

# 5. Commande pour créer une invitation
sudo install -m 755 voix-invite /usr/local/bin/
sudo voix-invite
```

`sudo voix-invite` crée une nouvelle invitation, l'affiche et invalide l'ancienne : les joueurs
connectés sont coupés et reviennent avec la nouvelle (la clé de l'invitation chiffre aussi la voix).
Un redémarrage du VPS crée aussi une nouvelle invitation : relancer `sudo voix-invite` pour la voir.

Mise à jour : `git pull && cargo build --release --bin serveur --no-default-features`,
puis recopier le binaire et `sudo systemctl restart voix`.

## Compiler l'appli Android

SDK Android, NDK et JDK 17+ installés, puis :

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
cargo ndk -P 26 -t arm64-v8a -t x86_64 -o android/src/main/jniLibs build --release -p voix-android
cd android && ./gradlew assembleDebug   # → build/outputs/apk/debug/voix-debug.apk
```
