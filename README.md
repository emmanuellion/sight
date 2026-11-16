# voix

Chat vocal pour jouer en ligne : UDP, Opus 10 ms, pair-à-pair avec relais de secours,
chiffré de bout en bout, accessible uniquement sur invitation.

## Joueurs

**Windows** : télécharger `voix.exe` (page *Releases*), double-cliquer, coller l'invitation.
Au premier lancement :
- SmartScreen → « Informations complémentaires » → « Exécuter quand même » ;
- pare-feu → « Autoriser » (sinon pas de pair-à-pair : la voix passe par le serveur, un peu plus lentement).

**macOS / Linux** : `cargo run --release --bin client -- <invitation>`
(Linux : `sudo apt install cmake libasound2-dev` avant).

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

# 5. Récupérer l'invitation
journalctl -u voix -n 5 --no-pager
```

Chaque (re)démarrage du serveur crée une nouvelle invitation et invalide les anciennes :
`sudo systemctl restart voix` exclut tout le monde.

Mise à jour : `git pull && cargo build --release --bin serveur --no-default-features`,
puis recopier le binaire et `sudo systemctl restart voix`.
