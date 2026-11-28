# Latence de la voix

**En bref : à travers Internet, sight met 92 ms de la bouche à l'oreille, Discord 225 ms.**
Même machine, même méthode, mesuré le 17 novembre 2026 avec sight v0.4.0 (alors appelé voix).

> Depuis la v0.6, deux traitements du micro, au choix : la réduction de bruit (+10 ms, activée par
> défaut) et l'annulation d'écho (+8 ms, désactivée). Retards mesurés sur le signal, pas de bout en
> bout : environ **102 ms** par défaut, 92 ms les deux désactivés.

## Résultats

### Ce que vous entendez en jouant

La situation réelle : vous parlez à quelqu'un d'autre, à travers Internet.

| Appli | Trajet de la voix | Bouche → oreille |
|---|---|---|
| **sight** | via le serveur du projet (ping 23 ms) | **92 ms** |
| Discord | via les serveurs de Discord | 225 ms |
| TeamSpeak 3 | — | non mesuré via Internet (environ 170 ms estimés) |

> [!NOTE]
> Les deux clients étaient sur le même Mac : la voix a fait Mac → serveur → Mac. C'est le même trajet
> qu'entre deux joueurs qui ont chacun ce ping vers le serveur. Entre deux maisons, sight peut même
> passer en direct, sans détour par le serveur. Un test sur une seule machine ne peut pas le montrer.

### Ce que chaque appli ajoute

Sans Internet, sur la même machine, pour isoler le coût de l'appli elle-même :

| Mesure | Bouche → oreille | Ajouté par l'appli |
|---|---|---|
| Micro renvoyé directement vers les haut-parleurs (aucune appli) | 63 à 68 ms | — |
| sight, serveur local | 70 ms | **≈ 7 ms** |
| TeamSpeak 3, serveur local | 150 ms | ≈ 87 ms |

**À retenir : le matériel compte beaucoup.** Le micro et les haut-parleurs intégrés du MacBook coûtent
à eux seuls environ 45 ms, pour toutes les applis. Avec un casque filaire ou USB, tous les chiffres
baissent. Un casque Bluetooth, au contraire, ajoute souvent 100 à 200 ms (ordre de grandeur courant,
non mesuré ici).

---

## Pourquoi sight est plus rapide

| | sight | Les autres |
|---|---|---|
| Taille des paquets | **10 ms** | souvent 20 ms : 10 ms d'attente en plus à l'envoi, et autant en réserve à la réception |
| Trajet | **direct entre joueurs**, serveur en secours | toujours via un serveur |
| Traitements (écho, bruit) | **au choix** : aucun (0 ms), bruit (+10 ms), écho (+8 ms) | annulation d'écho, suppression de bruit, toujours actives |
| File d'attente à la réception | **10 ms** au départ, grossit seulement si besoin | en général plus grande (non mesuré) |

### Où passent les ~35 ms de sight

Chronométré à l'intérieur de sight :

| Étape | Durée |
|---|---|
| Remplir une trame de son | 10 ms |
| Du micro au programme | 6,5 ms |
| Codec Opus | ~2,5 ms |
| Réduction de bruit (v0.6, désactivable) | 10 ms |
| Annulation d'écho (v0.6, si cochée) | 8 ms |
| Attendre le prochain tour de lecture | ~3,5 ms |
| Du programme au haut-parleur | 7,25 ms |
| **+ le réseau** | 0,3 ms en local, 21 ms via le serveur |

Via Internet, un paquet arrivé en retard a fait passer une fois la file d'attente de 10 à 20 ms,
pendant quelques secondes : d'où quelques mesures à 97–102 ms au lieu de 92.

---

## Comment c'est mesuré

```
haut-parleurs ──bip──▶ micro ──▶ client A (parle) ──réseau──▶ client B (écoute) ──▶ haut-parleurs
       │                                                                                │
       └─────────────── le micro entend le bip deux fois : en direct, puis l'écho ◀─────┘
```

1. Un outil joue 10 bips brefs (20 ms, de 500 Hz à 3 kHz) sur les haut-parleurs et enregistre le micro.
2. Sur la même machine, le client A capte le micro et envoie la voix. Le client B, micro coupé, la
   reçoit et la joue sur les haut-parleurs.
3. Le micro entend chaque bip deux fois : en direct, puis revenu par l'appli. **L'écart entre les deux
   est la latence complète** : capture, traitement, réseau, file d'attente, lecture et matériel.

La méthode est précise : décaler la référence de 5 ms déplace la mesure d'environ autant, et les 10 bips d'une
même série tombent à moins de 1 ms les uns des autres.

### Refaire la mesure

```sh
# 1. Son activé (~50 %), les deux clients connectés au même appel
sight-terminal                       # client A : parle (colle l'invitation)
sight-terminal 1.0                   # client B : écoute (un seuil de 1.0 n'envoie jamais rien)

# 2. Mesure
cargo run --release --example latence

# Référence sans appli : renvoie le micro vers les haut-parleurs pendant 25 s
cargo run --release --example latence -- renvoi    # puis la mesure dans un autre terminal
```

Le même montage marche sous Windows.

<details>
<summary><b>Conditions exactes de chaque test</b></summary>

- **sight** : réglages par défaut (seuil -40 dB). L'appli de bureau et la version terminal donnent les
  mêmes chiffres (66,7 à 70 ms en local) : l'interface n'est pas sur le chemin de la voix.
- **Discord** : l'appli de bureau parle, le navigateur écoute (micro coupé). Suppression de bruit
  désactivée et seuil manuel au minimum, sinon les bips sont effacés ou ignorés. Le reste par défaut :
  annulation d'écho, gain automatique, chiffrement de bout en bout (DAVE). Le ping vers le serveur
  vocal de Discord n'est pas connu, et l'écoute dans le navigateur peut ajouter un peu de latence.
- **TeamSpeak 3** (client 3.6.2, serveur officiel dans Docker en émulation x86) : deux onglets connectés
  au même serveur, seul l'onglet actif capte le micro. Avec les réglages par défaut (détection de voix,
  anti-bruit, gain automatique), seul le premier bip passait, en 149 à 163 ms. Mesuré ensuite en
  transmission continue sans anti-bruit : même trajet, seul ce qui est envoyé change. Pour le mesurer
  via Internet, il faudrait héberger le serveur TeamSpeak sur le même VPS que sight.

</details>

**Pas encore mesuré** : Windows, Android, avec un casque, un vrai appel entre deux maisons.
