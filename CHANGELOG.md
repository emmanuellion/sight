# Nouveautés

Chaque version de sight, de la plus récente à la plus ancienne. Ce fichier se met à jour
tout seul à chaque nouvelle version (`release/changelog.sh`, lancé par la CI).

## v0.12.0 · 2026-11-28

- Thème clair et sombre (ou celui du système) et panneaux qui glissent sur PC et Mac : chat et réglages repliables par un bouton à côté des contrôles
- Android : chat et réglages en panneaux qui montent du bas, contrôles fixés en bas, messages en bulles, pastille des messages non lus, notification quand sight n'est pas à l'écran

## v0.11.1 · 2026-11-28

- Chat : barre de défilement, bouton pour l'afficher ou le masquer (messages non lus comptés), sur Android dans une boîte de hauteur fixe
- Android : propose et installe les nouvelles versions depuis les releases GitHub, versionCode tiré du tag

## v0.11.0 · 2026-11-28

- Clé de signature Android hors du dépôt (~/.android/sight.keystore, secrets en CI)
- serveur : l'invitation est gardée aux redémarrages et mises à jour (StateDirectory), sight-invite --nouvelle pour en changer

## v0.10.1 · 2026-11-28

- Appli de bureau : le chat s'affiche à droite pendant l'appel (la grille prenait sa place)
- la barre d'espace écrit un espace dans le chat et le nom

## v0.10.0 · 2026-11-28

- Choix du micro et de la sortie audio, niveau du micro affiché en permanence
- Exécutable macOS universel publié avec chaque release
- Appli Android, changement de micro/sortie en cours d'appel, nombre de connectés et logo
- Lanceur Mac qui retire la quarantaine de toute l'app, NDK Android trouvé par la CI
- Serveur qui survit aux paquets vides, client qui raccroche quand le serveur ne répond plus, Android qui ne raccroche plus au changement de thème
- Appli de bureau GPUI pour Windows et macOS à côté de la version terminal, erreurs audio affichées, test de la révocation
- Documentation refaite (README, LATENCE.md) et outil de mesure de latence
- Bascule automatique quand un micro ou une sortie lâche, reconnexion après une coupure réseau, paquets rejoués ignorés, paquet Opus indécodable masqué au lieu de planter
- Copie du paquet précédent dans chaque paquet de voix : un paquet perdu est rejoué au lieu de rendre la voix robotique (incompatible avec les versions précédentes)
- Réduction de bruit du micro (RNNoise), micro des casques Bluetooth sur Android 12+
- Couper le micro ou le son sur toutes les plateformes, appel Android qui continue écran éteint avec une notification pour se muter ou raccrocher
- Noms des joueurs et overlay de qui parle (PC, Mac, Android), annulation d'écho et réduction de bruit au choix selon la latence, ligne d'état du terminal à 80 colonnes, service d'appel Android démarré au premier plan
- Overlay Windows : poignée système de la fenêtre obtenue par le bon trait
- Android : l'appli ne plante plus au lancement, clé de l'invitation masquée
- nouvelle interface (bureau, Android, overlays) : liste des joueurs avec initiales, boutons d'appel ronds, interrupteurs, listes de périphériques repliables
- Android : micro Bluetooth qui capte et son qui revient, le téléphone passe en mode appel avec le casque
- Caméra et partage d'écran (PC, Mac, Android), volume de chaque joueur, overlay qui laisse passer les clics avec opacité réglable
- Android : micro et son coupés pendant un appel téléphonique, retour sur Automatique quand le casque se déconnecte
- sortie audio à toute fréquence (44,1 kHz, Bluetooth en mode appel) sans sifflement
- voix-invite se relance avec sudo
- Windows : le son du partage d'écran compile (fermeture mutable)
- Appli de bureau : l'appel en grille dans la fenêtre (caméras, initiales qui s'allument quand on parle, écrans partagés) et nouvelle interface
- un son quand quelqu'un rejoint ou quitte l'appel
- boutons caméra et écran qui s'éteignent quand le système arrête la capture
- vidéo envoyée sans lag (conversion des couleurs rapide), son propre aperçu à 30 images/s
- Release compilée en local sans GitHub Actions (release/build.sh : dmg sur le Mac, exe Windows et APK dans Docker)
- l'appli Mac Intel se lie avec les outils de macOS 27
- Serveur : annonce sur un webhook Discord (VOIX_WEBHOOK) chaque joueur qui rejoint le vocal
- le client envoie son nom dans le JOIN (les anciens clients s'affichent « Quelqu'un »)
- v0.9 : chat écrit pendant l'appel, son Android en mode appel, webhook sans spam
- Android : la clé de signature dans le dépôt (android/voix.keystore), la même sur toutes les machines et en CI : chaque APK s'installe par-dessus le précédent
- Vidéo : qualité qui s'adapte au réseau et deux modes automatiques
- Renommage : voix devient sight (appli, exécutables sight.exe et sight-terminal.exe, appli Android app.sight, service serveur sight, sight-invite)
- sight-update met le serveur à jour en une commande et migre l'ancien service voix (webhook compris)
- réglages du bureau repris de l'ancien dossier voix
- Cargo.lock : paquets renommés sight et sight-android

## v0.9.0 · 2026-11-27

- Serveur : annonce sur un webhook Discord (VOIX_WEBHOOK) chaque joueur qui rejoint le vocal
- le client envoie son nom dans le JOIN (les anciens clients s'affichent « Quelqu'un »)
- v0.9 : chat écrit pendant l'appel, son Android en mode appel, webhook sans spam

## v0.8.0 · 2026-11-19

- Appli de bureau : l'appel en grille dans la fenêtre (caméras, initiales qui s'allument quand on parle, écrans partagés) et nouvelle interface
- un son quand quelqu'un rejoint ou quitte l'appel
- boutons caméra et écran qui s'éteignent quand le système arrête la capture
- vidéo envoyée sans lag (conversion des couleurs rapide), son propre aperçu à 30 images/s
- Release compilée en local sans GitHub Actions (release/build.sh : dmg sur le Mac, exe Windows et APK dans Docker)
- l'appli Mac Intel se lie avec les outils de macOS 27

## v0.7.0 · 2026-11-18

- Android : micro Bluetooth qui capte et son qui revient, le téléphone passe en mode appel avec le casque
- Caméra et partage d'écran (PC, Mac, Android), volume de chaque joueur, overlay qui laisse passer les clics avec opacité réglable
- Android : micro et son coupés pendant un appel téléphonique, retour sur Automatique quand le casque se déconnecte
- sortie audio à toute fréquence (44,1 kHz, Bluetooth en mode appel) sans sifflement
- voix-invite se relance avec sudo
- Windows : le son du partage d'écran compile (fermeture mutable)

## v0.6.1 · 2026-11-18

- Android : l'appli ne plante plus au lancement, clé de l'invitation masquée
- nouvelle interface (bureau, Android, overlays) : liste des joueurs avec initiales, boutons d'appel ronds, interrupteurs, listes de périphériques repliables

## v0.6.0 · 2026-11-18

- Copie du paquet précédent dans chaque paquet de voix : un paquet perdu est rejoué au lieu de rendre la voix robotique (incompatible avec les versions précédentes)
- Réduction de bruit du micro (RNNoise), micro des casques Bluetooth sur Android 12+
- Couper le micro ou le son sur toutes les plateformes, appel Android qui continue écran éteint avec une notification pour se muter ou raccrocher
- Noms des joueurs et overlay de qui parle (PC, Mac, Android), annulation d'écho et réduction de bruit au choix selon la latence, ligne d'état du terminal à 80 colonnes, service d'appel Android démarré au premier plan
- Overlay Windows : poignée système de la fenêtre obtenue par le bon trait

## v0.5.0 · 2026-11-17

- Documentation refaite (README, LATENCE.md) et outil de mesure de latence
- Bascule automatique quand un micro ou une sortie lâche, reconnexion après une coupure réseau, paquets rejoués ignorés, paquet Opus indécodable masqué au lieu de planter

## v0.4.0 · 2026-11-17

- Serveur qui survit aux paquets vides, client qui raccroche quand le serveur ne répond plus, Android qui ne raccroche plus au changement de thème
- Appli de bureau GPUI pour Windows et macOS à côté de la version terminal, erreurs audio affichées, test de la révocation

## v0.3.0 · 2026-11-17

- Exécutable macOS universel publié avec chaque release
- Appli Android, changement de micro/sortie en cours d'appel, nombre de connectés et logo
- Lanceur Mac qui retire la quarantaine de toute l'app, NDK Android trouvé par la CI

## v0.2.0 · 2026-11-17

- Commande voix-invite pour créer une nouvelle invitation
- Choix du micro et de la sortie audio, niveau du micro affiché en permanence

## v0.1.0 · 2026-11-17

- Chat vocal UDP chiffré pour le jeu en ligne : serveur relais et client
