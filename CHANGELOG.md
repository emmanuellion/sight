# Nouveautés

Chaque version de sight, de la plus récente à la plus ancienne. Ce fichier se met à jour
tout seul à chaque nouvelle version (`release/changelog.sh`, lancé par la CI).

## v0.14.2 · 2026-11-30

- CI : paquets EGL, GL et X11 pour construire l'appli Linux
- Lecteur vidéo du chat repensé, avec Agrandir en plein fenêtre (PC et Mac)
- @, accents et touches mortes tapés comme il faut au clavier AZERTY, Ctrl+Retour arrière efface un mot
- Volume d'un joueur au clic droit sur sa ligne (PC et Mac)
- Android : changer de thème pendant un appel sans raccrocher
- Partage d'écran Windows : plus d'erreur « Paramètre incorrect » au deuxième partage, écran fixe et verrouillage gérés
- Le message de version dit qui doit se mettre à jour
- Les boutons d'un message ne débordent plus du chat
- Réactions, listes, panneau de partage et menus se ferment en cliquant ailleurs
- Rejoindre l'appel réessaie quand le réseau coupe un instant
- Corrections : plantage de l'aperçu d'un lien, messages renumérotés après un redémarrage du serveur, double téléchargement d'un fichier

## v0.14.1 · 2026-11-29

- PC et Mac : le bouton Installer d'une nouvelle version ne sort plus de son cadre quand la barre latérale est étroite

## v0.14.0 · 2026-11-29

- Écran de quelqu'un en version légère (Économe) ou plus reçu du tout, pour soi seul, et proposition d'alléger les vidéos quand la connexion ne suit plus
- Couper le son d'un joueur pour soi
- Partager une seule fenêtre (PC et Mac)
- Modifier, supprimer et épingler des messages
- Aperçu des liens (titre, description, image)
- « Léa écrit… » dans le chat
- Vidéos lues dans le chat, GIF animés sur Android
- Détail de la connexion de chacun (gigue, débit) et son historique sur 5 minutes
- Barre de contrôle compacte quand la fenêtre est étroite
- Appli Linux
- Android : thème clair
- Serveur : n'envoie plus les vidéos qu'un joueur ne reçoit pas (mettre le serveur à jour)
- Notes de version sans mention de comptes GitHub

## v0.13.0 · 2026-11-29

- Fichiers, images et vidéos dans le chat (jusqu'à 1 Go, gardés le temps de l'appel, chiffrés) : trombone, glisser-déposer ou coller
- Réponses, réactions avec n'importe quel émoji (les derniers utilisés en premier, + pour tous avec recherche) et mentions `@nom` ou `@tous` avec un son
- Qualité de connexion de chacun en barres de couleur
- À deux, la vidéo passe en direct quand c'est plus rapide, par le serveur sinon
- PC et Mac : mise à jour intégrée, bulles de chat repensées
- Android : panneaux qui se ferment en glissant vers le bas, chat plus fluide avec un long historique, plus de notifications pour les anciens messages
- Serveur : stockage des fichiers partagés et fin d'historique signalée (mettre le serveur à jour)
- Changelog et notes de version écrits automatiquement à chaque version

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
