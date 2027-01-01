<p align="center"><img src="docs/logo/rackline.svg" alt="Logo Rackline" width="128"></p>

# Rackline

**Rackline** (commande `rackline`, alias `rl`) est un gestionnaire de connexions SSH, en interface terminal (TUI) et en interface graphique (GUI). Il liste tous les serveurs, routeurs et switchs, ouvre les sessions dans des onglets et garde toute la configuration (hôtes, catégories, identifiants, clés) dans une base MariaDB chiffrée côté client : on lance l'appli depuis n'importe quel poste et on retrouve tout, sans rien réimporter.

> Projet en cours de construction. L'état de chaque partie est suivi dans le [CHANGELOG](CHANGELOG.md).

![TUI : arbre des hôtes et fiche](docs/captures/tui-hotes.png)

## Fonctionnalités

| Fonctionnalité | État |
|---|---|
| Modèle de données et configuration locale | ✅ |
| Coffre chiffré (Argon2id + XChaCha20-Poly1305) | ✅ |
| Base MariaDB (schéma, migrations) | ✅ |
| Arborescence de catégories | ✅ |
| TUI : arbre, fiche, recherche, formulaires, coffre, réglages | ✅ |
| GUI (Tauri + xterm.js) : arbre, fiche, onglets, coffre, réglages | ✅ |
| Ce poste : métriques de la machine qui fait tourner Rackline (Linux, Windows) | ✅ |
| Client SSH intégré, onglets, vérification des empreintes | ✅ |
| Métriques sans agent (Linux, Proxmox, RouterOS) | ✅ |
| Tunnel WireGuard intégré, optionnel (sans root ni interface réseau) | ✅ |
| Transferts de fichiers SFTP (TUI et GUI) | ✅ |
| Import depuis `~/.ssh/config` et mRemoteNG | ✅ |
| Vue divisée : deux sessions côte à côte (TUI et GUI) | ✅ |
| `rl status` : état et usage de toutes les machines en direct, comme `top` | ✅ |
| Page de statut publique (`rl status --serve`) : disponibilité, historique 90 jours, incidents, API JSON | ✅ |
| Commandes groupées : une commande sur plusieurs machines en parallèle (TUI et GUI) | ✅ |
| Sauvegarde chiffrée `.rlbak` : export et restauration (fusion ou remplacement) | ✅ |
| Releases automatiques : binaires et paquets Linux et Windows à chaque tag | ✅ |
| Mode hors ligne : cache chiffré de la base pendant 30 min, alertes et nouvel essai automatique | ✅ |
| Dépôt APT signé : mise à jour par `apt update && apt upgrade` | ✅ |

Hôtes pris en charge : Linux (Debian, Ubuntu, AlmaLinux…), Proxmox, MikroTik RouterOS, Cisco IOS, SwOS.

## Architecture

Workspace Cargo en Rust :

| Crate | Rôle |
|---|---|
| `crates/core` (`rackline-core`) | Modèle, configuration, coffre, comptes et annuaire du serveur RackLine, base, cache hors ligne, arborescence, espace de travail, métriques de ce poste, client SSH, SFTP, métriques des hôtes, tunnel WireGuard, page de statut (sondes, historique, incidents) |
| `crates/tui` (`rackline-tui`) | Binaires `rackline` et `rl` : l'interface terminal, `rl status` et son serveur web (`--serve`), le serveur RackLine (`rl serveur`) |
| `crates/gui` (`rackline-gui`) | Binaire `rackline-gui` : l'interface graphique (Tauri 2, xterm.js) |

## Installation

### Dépendances de compilation

Deux scripts installent tout ce qu'il faut pour compiler la TUI et la GUI : outils de compilation C/C++, bibliothèques de la GUI (Tauri) et Rust 1.89 minimum via rustup. Ce qui est déjà présent est sauté.

Linux (Debian, Ubuntu, Fedora, AlmaLinux / Rocky / RHEL, Arch, openSUSE, Alpine), avec votre utilisateur habituel (les paquets passent par sudo) :

```sh
scripts/install-deps.sh              # --yes : sans question, --tests : sftp-server + MariaDB
                                     # --sans-rust, --dry-run : affiche sans exécuter
```

Windows 10/11, dans PowerShell (winget requis) :

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install-deps.ps1
# -Tests : MariaDB Server, -SansRust, -DryRun : affiche sans exécuter
```

Sous Windows, le script installe Visual Studio Build Tools (outils C++ et SDK Windows), le runtime WebView2 et rustup (chaîne `stable-msvc`). Ouvrez une nouvelle console ensuite pour que `cargo` soit dans le PATH.

### Paquets prêts à l'emploi

Chaque version publiée sur la page [Releases](https://github.com/Zerbaib/RackLine/releases) contient :

| Fichier | Contenu |
|---|---|
| `rackline-<version>-linux-x86_64.tar.gz` | `rackline`, `rl` et `rackline-gui`, avec le README et le CHANGELOG |
| `Rackline_<version>_amd64.deb`, `Rackline-<version>-1.x86_64.rpm`, `Rackline_<version>_amd64.AppImage` | Debian/Ubuntu et Fedora/Alma : `rackline`, `rl` et `rackline-gui` dans `/usr/bin` ; AppImage : la GUI seule, autonome |
| `rackline-<version>-windows-x86_64.zip` | `rackline.exe`, `rl.exe` et `rackline-gui.exe` |
| `Rackline_<version>_x64-setup.exe` | l'installeur Windows de la GUI |
| `SHA256SUMS` | les empreintes de tous les fichiers |

Pour publier une version (sur `main`, après fusion de `dev`) :

```sh
# 1. même numéro dans Cargo.toml ([workspace.package]) et crates/gui/tauri.conf.json
# 2. une section "## v1.2.0" (ou "## v1.2") dans le CHANGELOG : elle devient la note de version
git tag v1.2.0 && git push origin v1.2.0
```

Le workflow `Release` vérifie que le tag correspond aux numéros de version, compile sous Linux et Windows, puis crée la release avec tous les fichiers. Il tourne aussi à la main (onglet Actions) ou sur une PR `dev` → `main` qui le modifie : il produit alors les fichiers en artefacts sans rien publier.

### Dépôt APT (Debian, Ubuntu)

Chaque tag publie aussi un dépôt APT signé sur GitHub Pages : <https://zerbaib.fr/RackLine>. À ajouter une seule fois sur chaque machine :

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://zerbaib.fr/RackLine/rackline.gpg | sudo tee /etc/apt/keyrings/rackline.gpg > /dev/null
echo "deb [signed-by=/etc/apt/keyrings/rackline.gpg] https://zerbaib.fr/RackLine stable main" \
  | sudo tee /etc/apt/sources.list.d/rackline.list
sudo apt update
sudo apt install rackline        # remplace aussi un .deb installé à la main
```

L'adresse `zerbaib.github.io/RackLine` redirige vers `zerbaib.fr` : utiliser directement `https://zerbaib.fr/RackLine`, car apt refuse une redirection de HTTPS vers HTTP.

Ensuite, `sudo apt update && sudo apt upgrade` installe chaque nouvelle version de Rackline (`rackline`, `rl` et `rackline-gui`). Le dépôt garde les 5 dernières versions : `sudo apt install rackline=1.2.3` revient à une version précédente.

Le dépôt est construit par `scripts/depot-apt.sh` (distribution `stable`, composant `main`, fichiers `InRelease` et `Release.gpg` signés) dans le job « Dépôt APT » du workflow `Release`, qui l'installe puis le met à jour avec apt avant de le pousser sur la branche `gh-pages`. Hors tag, il est construit et testé avec une clé jetable, sans rien publier.

Mise en place, une seule fois, par le propriétaire du dépôt GitHub :

```sh
# 1. clé de signature sans phrase de passe (Linux, WSL ou Git Bash)
export GNUPGHOME=$(mktemp -d)
gpg --batch --passphrase '' --quick-gen-key "Rackline APT" rsa4096 sign never
gpg --armor --export-secret-keys "Rackline APT" > rackline-apt-privee.asc
# 2. contenu du fichier -> secret APT_GPG_PRIVATE_KEY
#    (Settings > Secrets and variables > Actions), ou : gh secret set APT_GPG_PRIVATE_KEY < rackline-apt-privee.asc
# 3. garder une copie hors ligne, puis effacer le fichier et le dossier
rm -rf rackline-apt-privee.asc "$GNUPGHOME"
```

Après le premier tag publié, activer Pages : Settings > Pages > « Deploy from a branch », branche `gh-pages`, dossier `/ (root)`. Changer de clé oblige chaque machine à retélécharger `rackline.gpg`.

### Compiler et installer

```sh
cargo install --path crates/tui      # installe rackline et rl
cargo install --path crates/gui      # installe rackline-gui
rackline                             # premier lancement : assistant de configuration
```

Au premier lancement, la TUI demande l'accès à MariaDB (hôte, port, utilisateur, base, mot de passe) et un mot de passe maître. Elle crée alors le fichier de configuration local et le coffre dans la base.

![Premier lancement](docs/captures/tui-premier-lancement.png)

Ensuite, chaque lancement commence par le mot de passe maître :

![Coffre verrouillé](docs/captures/tui-verrou.png)

## TUI

Arbre des hôtes à gauche, onglets et fiche de l'hôte à droite, barre d'état en bas.

| Touche | Action |
|---|---|
| `↑` `↓` / `j` `k` | Se déplacer |
| `h` | Aller sur « Ce poste » |
| `↵` | Connecter l'hôte (onglet SSH) / replier une catégorie |
| `t` | Nouvelle session sur l'hôte |
| `f` | Fichiers de l'hôte (SFTP) |
| `Alt+1..9` | Aller à l'onglet (`Alt+1` : retour à l'arbre) |
| `w` | Fermer l'onglet d'une session terminée |
| `Alt+X` | Fermer la session active |
| `Alt+S` | Vue divisée : deux sessions côte à côte |
| `Alt+O` | Vue divisée : passer à l'autre cadre |
| `espace` | Replier / déplier une catégorie |
| `/` | Chercher (nom, IP, type, notes) |
| `a` | Ajouter un hôte (dans la catégorie sélectionnée) |
| `c` | Créer une catégorie |
| `e` | Éditer l'hôte |
| `r` | Renommer ou déplacer la catégorie |
| `[` `]` | Monter / descendre la catégorie |
| `d` | Supprimer (avec confirmation) |
| `v` | Coffre : identifiants et clés SSH |
| `S` | Réglages : tunnel WireGuard, délai de verrouillage |
| `I` | Importer des hôtes (`~/.ssh/config`, mRemoteNG) |
| `B` | Sauvegarde chiffrée : exporter, restaurer |
| `F5` | Recharger depuis la base |
| `R` | Base hors ligne : réessayer tout de suite |
| `J` | Journal de la base (chutes, fins de cache, retours) |
| `m` | Relever les métriques de l'hôte |
| `L` | Verrouiller le coffre |
| `?` | Aide |
| `q` | Quitter |

Dans les formulaires : `Tab` / `↓` champ suivant, `←` `→` pour les listes de choix, `Ctrl+U` vide le champ, `↵` enregistre, `Échap` annule.

| Recherche | Ajout d'un hôte |
|---|---|
| ![Recherche](docs/captures/tui-recherche.png) | ![Ajout](docs/captures/tui-ajout.png) |

| Coffre | Réglages |
|---|---|
| ![Coffre](docs/captures/tui-coffre.png) | ![Réglages](docs/captures/tui-reglages.png) |

## Sessions SSH

`↵` (TUI) ou un double-clic (GUI) ouvre une session SSH dans un nouvel onglet. Le client est intégré (russh) : pas besoin d'OpenSSH sur le poste, sous Linux comme sous Windows.

- **Authentification :** la clé SSH de la fiche d'abord, puis le mot de passe de l'identifiant. L'utilisateur est celui de l'identifiant (`root` sans identifiant).
- **Empreintes :** à la première connexion, l'empreinte de l'hôte (`SHA256:…`) est enregistrée en base et affichée. Ensuite, une empreinte différente bloque la connexion. Si l'hôte a été réinstallé, on oublie l'ancienne empreinte (bouton « Oublier l'empreinte » dans la fiche GUI) puis on se reconnecte.
- **Terminal :** pseudo-terminal `xterm-256color`, couleurs, taille suivie quand la fenêtre change. Dans la TUI, toutes les touches vont au shell sauf `Alt+1..9` (onglets), `Alt+X` (fermer), `Alt+S` (vue divisée) et `Alt+O` (autre cadre).
- **Verrouillage :** les sessions déjà ouvertes restent actives ; on ne peut plus en ouvrir sans déverrouiller.
- **Algorithmes :** les plus sûrs sont proposés en premier (curve25519, chacha20-poly1305, AES-GCM, AES-CTR, HMAC-SHA2). Pour les équipements anciens (RouterOS, Cisco IOS, SwOS…), AES-CBC, HMAC-SHA1, Diffie-Hellman et ECDH restent acceptés en dernier recours.

| TUI | GUI |
|---|---|
| ![Session SSH dans la TUI](docs/captures/tui-ssh.png) | ![Session SSH dans la GUI](docs/captures/gui-ssh.png) |

## Import d'hôtes

Les hôtes existants se reprennent depuis `~/.ssh/config` ou depuis un export mRemoteNG (`confCons.xml`).

- **TUI :** touche `I`. **GUI :** bouton « ⇩ » à côté de « + Catégorie ».
- On choisit la source, le fichier et la catégorie cible (la racine par défaut).
- **`~/.ssh/config` :** un hôte par bloc `Host`. Les jokers (`Host *`), `Match` et `Include` sont ignorés. `HostName`, `Port`, `User` et le premier `IdentityFile` sont repris. Un `ProxyJump` est signalé dans les notes, sans être repris.
- **mRemoteNG :** les connexions SSH1/SSH2 sont reprises, les autres protocoles (RDP, VNC…) sont ignorés. Les dossiers deviennent des sous-catégories, et la description va dans les notes. Un fichier entièrement chiffré est refusé : il faut l'exporter sans chiffrement complet.
- **Clés :** une clé `IdentityFile` lisible (format OpenSSH, avec son `.pub`) est importée dans le coffre, une seule fois, puis associée aux hôtes qui l'utilisent.
- **Utilisateurs :** l'utilisateur est relié à l'identifiant du coffre qui a le même nom d'utilisateur. S'il n'y en a pas, il est noté dans la fiche et le bilan liste les hôtes concernés.
- **Ce qui n'est jamais importé :** les mots de passe. Un hôte dont le nom existe déjà est ignoré, donc on peut relancer l'import sans créer de doublons.

![TUI : import mRemoteNG](docs/captures/tui-import.png)

![GUI : après import](docs/captures/gui-import.png)
## Vue divisée

Deux onglets s'affichent côte à côte : par exemple un shell et le SFTP du même hôte, ou deux routeurs à comparer.

- **TUI :** `Alt+S` active ou coupe la vue divisée, même depuis un shell. L'onglet actif s'affiche avec l'onglet de session suivant. `Alt+O` passe d'un cadre à l'autre, et le cadre actif est marqué ● avec une bordure colorée. Les terminaux sont redimensionnés à la demi-largeur.
- **GUI :** bouton « ◫ Diviser ». Un clic dans un cadre lui donne le focus, souligné en couleur.

![TUI : vue divisée](docs/captures/tui-vue-divisee.png)

![GUI : shell et SFTP côte à côte](docs/captures/gui-vue-divisee.png)

## Transferts de fichiers (SFTP)

Chaque hôte peut s'ouvrir en SFTP dans un onglet, sur la même connexion vérifiée qu'un shell (même empreinte, mêmes identifiants, même tunnel le cas échéant).

- **TUI :** touche `f` sur un hôte. `↵` ouvre un dossier ou récupère un fichier, `⌫` remonte, `u` envoie un fichier local, `m` crée un dossier, `r` renomme, `x` supprime (avec confirmation), `F5` actualise. Les fichiers récupérés vont dans le dossier Téléchargements (sinon le dossier personnel).
- **GUI :** bouton « ⇅ SFTP » de la barre des onglets. Double-clic pour ouvrir un dossier ou récupérer un fichier, boutons « + Dossier » et « Envoyer », actions ⤓ ✎ ✕ au survol d'une ligne, et glisser-déposer de fichiers pour les envoyer.
- Les transferts se font par blocs, sans charger le fichier en mémoire (TUI).
- Coffre verrouillé : la connexion SFTP reste ouverte, mais aucune opération n'est possible avant le déverrouillage.

![TUI : onglet SFTP](docs/captures/tui-sftp.png)

![GUI : onglet SFTP](docs/captures/gui-sftp.png)

## Métriques des hôtes

Quand on sélectionne un hôte, Rackline relève ses métriques **sans agent**, par SSH, avec l'identifiant ou la clé de sa fiche. Le relevé se fait en fond et se renouvelle après une minute (`m` dans la TUI, « ↻ rafraîchir » dans la GUI pour forcer). La pastille de l'hôte dans l'arbre passe au vert quand il répond, au rouge s'il échoue.

| Type | Comment | Ce qui remonte |
|---|---|---|
| Linux (Debian, Ubuntu, AlmaLinux, Rocky…) | un script POSIX : `/etc/os-release`, `/proc`, `df`, `/sys` | système et noyau, modèle (DMI), uptime, CPU et nombre de cœurs, charge, RAM, swap, disque `/`, température, interfaces, débits réseau |
| Proxmox | le même script, plus `pveversion` | idem, modèle « Proxmox VE x.y » |
| MikroTik RouterOS | `/system resource print`, `/system health print` | carte, version, uptime, CPU et nombre de cœurs, RAM, stockage, température |
| Cisco IOS, SwOS | pas encore pris en charge | — |

Rien n'est installé sur les hôtes et la même commande sert pour toutes les distributions. La première connexion enregistre l'empreinte SSH, comme une session.

| TUI | GUI |
|---|---|
| ![Métriques dans la TUI](docs/captures/tui-metriques.png) | ![Métriques dans la GUI](docs/captures/gui-metriques.png) |

## Vue d'ensemble : `rl status`

`rl status` (ou `rackline status`) affiche en direct toutes les machines enregistrées, à la manière de `top`. Après le mot de passe maître, chaque hôte est relevé par SSH, sans agent, en parallèle (16 à la fois au plus), toutes les 5 secondes.

![rl status](docs/captures/rl-status.png)

- **État** : ● en ligne, ● injoignable (avec l'erreur dans le détail), ○ sans identifiant ou type pas encore pris en charge (IOS, SwOS).
- **Colonnes** : système, CPU, RAM, disque `/`, charge sur 1 minute, uptime et débits réseau des interfaces physiques (les ponts, VM et conteneurs ne sont pas comptés deux fois). RouterOS ne donne ni charge ni débits.
- **En haut** : le résumé du parc, les métriques de ce poste et l'état du tunnel WireGuard.
- **En bas** : le détail de la machine choisie (modèle, cœurs, RAM, swap, disque, température, âge du relevé).

| Touche | Action |
|---|---|
| `↑` `↓` | choisir une machine |
| `c` `m` `d` `n` | trier par CPU, RAM, disque ou nom |
| `g` | revenir au regroupement par catégorie |
| `/` | filtrer par nom, adresse ou catégorie (Échap efface) |
| `+` `-` | intervalle de relevé, de 2 à 60 s |
| `r` | relever tout de suite |
| `↵` | ouvrir la machine dans la TUI complète |
| `q` | quitter |

C'est la seule sous-commande : `rackline` seul lance toujours la TUI. Avec `--serve`, elle sert la page de statut publique (ci-dessous).

## Page de statut publique : `rl status --serve`

`rl status --serve` sert une page de statut web, à la manière d'Uptime Kuma, à placer derrière un reverse proxy (par exemple `status.zerbaib.fr`). Elle montre les hôtes et services que vous choisissez de publier : un bandeau d'état, une pastille, la disponibilité sur la période, la latence, une barre par jour (détail au survol) et les derniers incidents.

![Page de statut](docs/captures/statut-web.png)

### Ce qui est vérifié

- **Hôtes publiés** : connexion au port SSH de la fiche et lecture de la bannière `SSH-…` (pas d'identifiant nécessaire, les switchs sans identifiant sont donc couverts ; passe par le tunnel WireGuard s'il est activé).
- **Sondes web** : `https` / `http` (code attendu, sinon tout 2xx ou 3xx, et mot-clé facultatif dans la réponse), `tcp` (`hôte:port`) et `ping`.
- Toutes les vérifications tournent en parallèle à chaque tour (60 s par défaut). Un service qui échoue **deux fois de suite** passe hors ligne et ouvre un incident, refermé à son retour.
- Chaque vérification est comptée par jour (UTC) dans la base, gardée 90 jours par défaut.

Rien d'interne n'est publié : ni adresse, ni nom d'hôte, ni message d'erreur brut. Chaque hôte est privé tant qu'il n'est pas publié, sous un **nom public** et dans un **groupe public**. Les raisons d'échec sont génériques (« délai dépassé », « connexion refusée », « HTTP 502 », « mot-clé absent »…).

### Réglages (TUI et GUI)

Tout vit dans la base : le service relit les réglages à chaque tour, sans redémarrer.

| TUI : touche `P` | GUI : ⚙ Réglages › Page de statut |
|---|---|
| ![Page de statut dans la TUI](docs/captures/tui-statut.png) | ![Page de statut dans la GUI](docs/captures/gui-statut.png) |

- **Réglages de la page** : titre, sous-titre, intervalle (10 s à 1 h), historique (1 à 365 jours), nombre d'incidents affichés, latence affichée ou masquée.
- **Hôtes** : `p` (ou Espace) publie ou retire un hôte, `↵` choisit son nom et son groupe publics. Le formulaire d'un hôte (`a`, `e`, ou la GUI) a aussi les champs « Page publique », « Nom public » et « Groupe public ».
- **Sondes web** : `a` ajoute, `↵` modifie, `d` supprime (avec son historique).

### Lancer le service

Au premier plan (le mot de passe maître est demandé) :

```bash
rl status --serve --ecoute 127.0.0.1:8484
```

Comme service systemd, sous votre compte :

```bash
sudo rl status --installer-service
```

La commande vérifie le mot de passe maître avec le coffre local, le confie à systemd sous forme d'identifiant chiffré (`/etc/credstore.encrypted/rackline-maitre`, lu par `LoadCredentialEncrypted=`, jamais écrit en clair), crée `/etc/systemd/system/rackline-status.service` puis le démarre. Sans `systemd-creds` (systemd < 250), l'identifiant va dans `/etc/credstore/rackline-maitre`, lisible par root seul. Journal : `journalctl -u rackline-status`.

Le mot de passe peut aussi venir d'un fichier : `--mot-de-passe-fichier /chemin` ou la variable `RACKLINE_PASSWORD_FILE`.

### Reverse proxy

Le service n'écoute que sur l'adresse donnée (`127.0.0.1:8484` par défaut). La page est en lecture seule et sans compte : aucun en-tête du proxy n'est nécessaire.

Caddy :

```
status.zerbaib.fr {
    reverse_proxy 127.0.0.1:8484
}
```

nginx :

```nginx
server {
    listen 443 ssl;
    server_name status.zerbaib.fr;
    # ssl_certificate … ;
    location / {
        proxy_pass http://127.0.0.1:8484;
    }
}
```

### API JSON

La documentation complète (chaque champ, le calcul des états et des incidents, les raisons d'échec, des exemples de bot en Python et JavaScript) est dans [docs/api-statut.md](docs/api-statut.md).

Pour un bot (Discord…) qui gère les alertes : toutes les réponses sont en JSON, sans cache, avec `Access-Control-Allow-Origin: *`. Avant le premier relevé, l'API répond `503` avec `{"erreur": "premier relevé en cours"}`.

| Route | Contenu |
|---|---|
| `GET /api/statut.json` | le rapport complet (ci-dessous) |
| `GET /api/services/{id}` | un service (`h12` pour un hôte, `s3` pour une sonde), `404` s'il est inconnu |
| `GET /api/incidents.json` | les incidents de la période, du plus récent au plus ancien (100 au plus) |
| `GET /sante` | `ok` tant que le service tourne |

```json
{
  "version": "1.9.33",
  "titre": "Statut zerbaib.fr",
  "sous_titre": "Infrastructure et services",
  "genere_a": 1797634800,
  "intervalle_s": 60,
  "historique_jours": 90,
  "latence_publiee": true,
  "incidents_affiches": 10,
  "global": { "etat": "degrade", "en_ligne": 7, "hors_ligne": 1, "en_attente": 0, "total": 8 },
  "groupes": [
    {
      "nom": "Infrastructure",
      "services": [
        {
          "id": "h12",
          "nom": "Proxmox 2",
          "groupe": "Infrastructure",
          "type": "proxmox",
          "etat": "hors_ligne",
          "depuis": 1797633660,
          "verifie_a": 1797634800,
          "latence_ms": null,
          "raison": "délai dépassé",
          "disponibilite": { "jour": 97.9, "7j": 99.7, "30j": 99.92, "periode": 99.71 },
          "jours": [
            { "date": "2026-12-18", "verifications": 1440, "reussies": 1410, "disponibilite": 97.92, "latence_moy_ms": 1, "incidents": 1 }
          ]
        }
      ]
    }
  ],
  "incidents": [
    { "id": 4, "service": "h12", "nom": "Proxmox 2", "debut": 1797633660, "fin": null, "duree_s": 1140, "en_cours": true, "raison": "délai dépassé" }
  ]
}
```

- `global.etat` : `operationnel` (rien hors ligne), `degrade` (une partie hors ligne), `panne` (tout hors ligne) ou `inconnu` (aucun service, ou premier relevé).
- `etat` d'un service : `en_ligne`, `hors_ligne` ou `en_attente` (pas encore vérifié, ou un seul échec).
- Les instants sont en secondes Unix ; `jours` a un élément par jour de la période, du plus ancien à aujourd'hui (`disponibilite` vaut `null` sans vérification ce jour-là).
- Pour des alertes, il suffit de suivre `etat` de chaque service ou les incidents `en_cours`.

## Commandes groupées

Une même commande lancée sur plusieurs machines à la fois, par SSH, avec l'utilisateur et l'identifiant de chaque fiche. Les sorties arrivent en direct dans un onglet de résultats.

| TUI | GUI |
|---|---|
| ![Commande groupée, TUI](docs/captures/commandes-tui-resultats.png) | ![Commande groupée, GUI](docs/captures/commandes-gui-resultats.png) |

- **Cibles** : les hôtes cochés ; sinon l'hôte choisi ; sinon tous les hôtes de la catégorie choisie (sous-catégories comprises).
- **Réglages** : nombre d'exécutions en parallèle (1, 2, 4, 8 ou 16, 4 par défaut) et délai maximal par machine (30 s à 30 min, 10 min par défaut).
- **Confirmation** : demandée pour toute commande qui n'est pas une simple lecture (`uptime`, `df`, `free`, `systemctl status`… passent directement ; `sudo`, une redirection `>` ou `apt upgrade` demandent confirmation).
- **Résultats** : état (en attente, en cours, terminé, échec avec son code, injoignable), durée et dernière ligne par machine, sortie complète de la machine choisie (512 Kio gardés au plus par machine).
- **Ensuite** : relancer seulement les échecs, ou enregistrer toutes les sorties dans un fichier `rackline-commande-<date>.log`.
- Fermer l'onglet arrête les exécutions en cours. Une empreinte encore inconnue est enregistrée à la première connexion, comme pour une session ; une empreinte qui a changé fait échouer la machine.

| Touche (TUI) | Action |
|---|---|
| `Espace` | cocher ou décocher l'hôte |
| `*` | cocher ou décocher toute la catégorie |
| `x` | lancer une commande sur les cibles |
| `↑` `↓` | choisir une machine dans les résultats |
| `↵` | sortie complète en plein onglet |
| `r` | relancer les échecs dans un nouvel onglet |
| `s` | enregistrer les sorties dans le dossier local |
| `Échap` / `w` | fermer l'onglet de résultats |

Dans la GUI, chaque hôte et chaque catégorie a une case à cocher ; le cadre « N machines cochées » propose « ⚡ Lancer une commande… » et « Tout décocher ».

## Sauvegarde chiffrée

Toute la configuration du parc tient dans un fichier `.rlbak`, chiffré avec un mot de passe propre à la sauvegarde. Il ne dépend ni de la base ni du mot de passe maître : il se restaure sur une autre installation, avec une autre base. Touche `B` dans la TUI, bouton « ⇪ Sauvegarde » dans la GUI.

| TUI | GUI |
|---|---|
| ![Export, TUI](docs/captures/sauvegarde-tui-export.png) | ![Sauvegarde, GUI](docs/captures/sauvegarde-gui.png) |

**Exporter**

- Contenu au choix : hôtes et catégories, identifiants, clés SSH, empreintes connues, profils WireGuard.
- Mot de passe de 8 caractères au moins, saisi deux fois. Clé dérivée avec Argon2id (64 Mio, 3 passes), contenu chiffré avec XChaCha20-Poly1305 ; l'en-tête (sel, paramètres) est authentifié avec le reste.
- Fichier proposé : `rackline-sauvegarde-AAAA-MM-JJ.rlbak` dans le dossier de téléchargement. Un fichier existant n'est jamais écrasé ; sous Linux, le fichier n'est lisible que par son propriétaire.

**Restaurer**

![Restauration, TUI](docs/captures/sauvegarde-tui-restauration.png)

- Le fichier et son mot de passe affichent d'abord la date, la machine d'origine, le contenu et un aperçu de ce qui va changer. Rien n'est écrit avant la confirmation (second `↵` dans la TUI, bouton « Restaurer » dans la GUI).
- **Fusionner** : ajoute ce qui manque et garde l'existant tel quel. Un hôte, un identifiant, une clé ou un profil déjà présent sous le même nom est laissé de côté ; une catégorie de même nom sous le même parent est réutilisée.
- **Remplacer tout** : pour chaque sorte d'éléments présente dans la sauvegarde, l'existant est d'abord effacé, puis la sauvegarde est restaurée.
- Les secrets sont rechiffrés avec la clé du coffre de la base de destination. Les liens d'un hôte (identifiant, clé SSH, profil WireGuard) passent par les noms : un hôte restauré se rattache aussi à un identifiant déjà présent.

## Ce poste

« Ce poste » est la machine qui fait tourner Rackline. Il est toujours en tête de l'arbre, son résumé (CPU, RAM, température) reste dans la barre du haut, et son panneau détaille :

- système (distribution lue dans `/etc/os-release`, ou version de Windows), noyau, modèle de CPU, uptime, charge moyenne ;
- CPU global et par thread, RAM, swap, occupation de chaque disque ;
- débit de chaque interface réseau (historique de 60 s dans la TUI) ;
- capteurs : température CPU, NVMe et GPU, ventilateurs, consommation du processeur (RAPL).

La collecte passe par `sysinfo` et marche sous Linux (Debian, Ubuntu, AlmaLinux, Proxmox…) comme sous Windows. Les ventilateurs et la consommation RAPL ne sont lus que sous Linux ; sous Windows, la charge moyenne n'existe pas. Un capteur absent (machine virtuelle par exemple) n'est simplement pas affiché. Les métriques se rafraîchissent toutes les 2 s et sont masquées quand le coffre est verrouillé.

| TUI | GUI |
|---|---|
| ![Ce poste dans la TUI](docs/captures/tui-ce-poste.png) | ![Ce poste dans la GUI](docs/captures/gui-ce-poste.png) |

## GUI

La GUI (`rackline-gui`) reprend les mêmes données que la TUI, dans une fenêtre : arbre des hôtes à gauche (glisser-déposer pour déplacer un hôte), terminaux xterm.js en onglets au centre, fiche de l'hôte à droite. Elle se verrouille comme la TUI, après le même délai d'inactivité.

| Raccourci | Action |
|---|---|
| `Ctrl+K` | Rechercher un hôte (`Ctrl+Maj+K` depuis un terminal) |
| `Ctrl+L` | Verrouiller (`Ctrl+Maj+L` depuis un terminal) |
| `Alt+N` | Nouvel hôte |
| Double-clic | Ouvrir une session SSH sur l'hôte |
| `Entrée` | Se reconnecter dans un onglet fermé |

![GUI](docs/captures/gui-principal.png)

| Verrouillage | Ajout d'un hôte |
|---|---|
| ![Verrouillage](docs/captures/gui-verrou.png) | ![Ajout](docs/captures/gui-hote.png) |

| Coffre | Réglages |
|---|---|
| ![Coffre](docs/captures/gui-coffre.png) | ![Réglages](docs/captures/gui-reglages.png) |

Sous Linux, la compilation demande WebKitGTK :

```sh
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev libsoup-3.0-dev
```

## Tunnel WireGuard

Le tunnel est **optionnel et désactivé par défaut** : quand Rackline tourne sur le même réseau que MariaDB et les hôtes, tout se fait en direct. On l'active quand Rackline tourne ailleurs (portable en déplacement, autre site).

Il est monté entièrement en espace utilisateur, **sans droits root ni interface réseau** : boringtun chiffre les paquets WireGuard (UDP vers le pair), une pile TCP/IP virtuelle (smoltcp) tourne à l'intérieur du tunnel, et chaque destination est exposée sur un port local `127.0.0.1` que sqlx et le client SSH utilisent comme un serveur ordinaire.

- **Ce qui passe par le tunnel :** MariaDB, les sessions SSH et les métriques des hôtes, dès que leur adresse IPv4 est dans `AllowedIPs`. Les autres adresses restent en direct.
- **Réglages :** touche `S` dans la TUI, ⚙ dans la GUI. Adresse dans le tunnel, clé publique et endpoint du pair, AllowedIPs, keepalive.
- **Clé privée :** collez-la en base64, ou tapez `générer` pour créer une nouvelle paire. Elle est chiffrée dans le fichier local, et la clé publique à déclarer chez le pair s'affiche dans les réglages.
- **Clé pré-partagée (`PresharedKey`) :** optionnelle, à remplir seulement si le pair en donne une ; sans elle, ou avec une autre, aucune poignée de main n'aboutit. Elle est chiffrée dans le fichier local comme la clé privée. Champ vide : la clé enregistrée est gardée ; `aucune` : elle est retirée.
- **Import d'un fichier `.conf` :** si l'administrateur du pair vous donne un fichier WireGuard standard (`[Interface]` / `[Peer]`), « ⇩ Importer un fichier .conf » dans la GUI, ou le chemin dans le champ « Fichier .conf » puis `F3` dans la TUI, remplit tous les champs (clé privée et clé pré-partagée comprises). Seul le premier `[Peer]` est lu, et les adresses IPv6 sont ignorées. Vérifiez puis enregistrez.
- **Sans joindre la base :** quand la base n'est joignable qu'à travers le tunnel, on le règle avant d'y accéder.
  - **Au premier lancement :** cochez « Passer par un tunnel WireGuard » dans la GUI, ou passez le tunnel à « activé » dans la TUI. Collez la clé privée ou générez-la ; la clé publique à déclarer chez le pair s'affiche. « Tester la connexion » (`F2` dans la TUI) vérifie la poignée de main puis la base avant de créer le coffre.
  - **Sur l'écran de verrouillage :** tapez le mot de passe maître puis « ⚙ Réglages du tunnel » (`F2` dans la TUI). Seul le coffre local est ouvert ; « Enregistrer et déverrouiller » monte ensuite le tunnel et joint la base.
- **Quand il s'applique :** au prochain déverrouillage. Le verrouillage libère le tunnel, mais les sessions SSH ouvertes à travers lui continuent.
- **État :** la barre du haut affiche `● wg 10.66.0.2 · poignée il y a 12 s` quand le tunnel est actif, `◌ … sans poignée de main` si le pair ne répond pas, et `○ direct` quand il est désactivé.

![TUI : session SSH à travers le tunnel](docs/captures/tui-tunnel.png)

![GUI : session et métriques à travers le tunnel](docs/captures/gui-tunnel.png)

Côté pair (serveur WireGuard du site), il suffit de déclarer Rackline comme un client ordinaire :

```ini
[Peer]
PublicKey = <clé publique affichée dans les réglages>
# PresharedKey = <clé pré-partagée>   (optionnelle, la même des deux côtés)
AllowedIPs = 10.66.0.2/32
```

## Mode hors ligne

Si MariaDB ne répond plus, Rackline continue avec son cache au lieu de s'arrêter.

- **Le cache :** une copie de la base (catégories, hôtes, identifiants, clés SSH, empreintes), rafraîchie chaque minute tant que la base répond. Elle est écrite à côté de la configuration (`cache.rlc`, droits `0600`), chiffrée avec la clé du coffre local ; les secrets y restent en plus chiffrés avec la clé de la base, comme dans MariaDB.
- **Pendant 30 minutes** après le dernier contact avec la base : la liste des hôtes, les connexions SSH, le SFTP, les métriques et les commandes groupées marchent depuis le cache. Les modifications (ajout, édition, suppression, import, restauration) sont refusées. Une empreinte apprise pendant ce temps est gardée dans le cache.
- **Nouvel essai :** toutes les 30 s tant que le cache est valide, puis toutes les 5 min une fois expiré. On peut réessayer tout de suite (`R` dans la TUI, « ↻ Réessayer » dans la GUI).
- **Cache expiré :** la liste des hôtes disparaît et plus aucune connexion ne s'ouvre. Les sessions déjà ouvertes restent actives.
- **Alertes :** une alerte s'affiche quand la base tombe, quand le cache expire et quand la base revient (le cache est alors resynchronisé). Un bandeau sous la barre du haut donne l'état et l'heure du prochain essai, et le journal (`J` dans la TUI, bouton « Journal » dans la GUI) garde l'historique.
- **Au lancement :** si la base est déjà injoignable, le déverrouillage marche avec le cache s'il a moins de 30 minutes.

## Configuration locale

Seul un petit fichier reste sur le poste : `~/.config/rackline/config.toml` sous Linux, `%APPDATA%\rackline\config.toml` sous Windows. L'option `--config` ou la variable `RACKLINE_CONFIG` permettent d'en utiliser un autre.

```toml
[database]
host = "127.0.0.1"
port = 3306
user = "rackline"
name = "rackline"
password = "…:…"            # chiffré (nonce:chiffré)

[tunnel]
# WireGuard est optionnel : désactivé par défaut, quand l'appli tourne
# sur le même réseau que la base et les hôtes.
enabled = false
address = "10.66.0.2"
peer_public_key = "…"
endpoint = "vpn.example.net:51820"
allowed_ips = "10.66.0.0/24, 192.168.10.0/24"
keepalive = 25
mtu = 1280                  # 576 à 1420 ; 1280 passe sur presque tous les liens
private_key = "…:…"         # chiffrée
preshared_key = "…:…"       # chiffrée, seulement si le pair en utilise une

[vault]
# Verrouillage automatique après X minutes d'inactivité (0 = jamais)
lock_after_minutes = 15
```

Le fichier est écrit avec les droits `0600`. Il ne contient aucun secret en clair. Tout se règle aussi depuis la TUI (touche `S`).

## Serveur RackLine : `rl serveur`

Un `rl serveur` posé sur le LAN, à côté de MariaDB, exposé en HTTPS derrière un reverse proxy. Chaque PC ne connaît que l'adresse du serveur, un identifiant et un mot de passe ; la base, le tunnel WireGuard et les hôtes restent côté serveur. Le mode « base directe » reste disponible pour une installation sur un seul poste.

> En cours : le serveur, son API, le relais SSH et le mode serveur du cœur sont prêts ; les écrans de connexion de la TUI et de la GUI arrivent dans la prochaine version.

### Lancer le serveur

Le serveur reprend la configuration locale habituelle (`config.toml`, créée au premier lancement de `rl`) : accès MariaDB et, s'il est activé, tunnel WireGuard. La base nommée dans `[database]` n'est pas utilisée : l'annuaire vit dans `rackline_serveur` et chaque compte dans sa base `rackline_c_<n>`.

```sh
rl serveur                          # écoute sur 127.0.0.1:8485, mot de passe maître demandé
rl serveur --ecoute 127.0.0.1:9000
sudo rl serveur --installer-service # service systemd rackline-serveur.service
```

Le service systemd est installé comme celui de la page de statut : mot de passe maître du coffre local confié à systemd en identifiant chiffré, service lancé sous le compte qui a appelé `sudo`.

Au premier lancement, sans aucun compte, le serveur affiche dans son journal un **code d'installation** (`journalctl -u rackline-serveur`). Il est demandé pour créer le compte administrateur : quelqu'un qui tomberait sur le serveur avant vous ne peut pas le prendre.

### Reverse proxy

Caddy (certificat Let's Encrypt automatique) :

```
rackline.zerbaib.fr {
    reverse_proxy 127.0.0.1:8485
}
```

nginx :

```nginx
server {
    listen 443 ssl;
    server_name rackline.zerbaib.fr;
    # ssl_certificate … ;
    location / {
        proxy_pass http://127.0.0.1:8485;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
    }
}
```

L'adresse du client est lue dans `X-Forwarded-For` seulement quand la requête vient du poste lui-même (le reverse proxy) ; Caddy l'ajoute de lui-même.

### API

Tout est sous `/api/v1/`, en JSON. Les routes d'un compte demandent `Authorization: Bearer <jeton d'accès>`.

| Route | Accès | Rôle |
|---|---|---|
| `GET sante` | libre | `ok` tant que le service tourne |
| `GET etat` | libre | `{ version, pret }` : `pret` est faux tant qu'aucun compte n'existe |
| `POST kdf` `{ login }` | limité | sel et paramètres Argon2id du compte |
| `POST premier-compte` `{ code, inscription }` | limité | compte administrateur, avec le code d'installation |
| `POST inscription` `{ code, inscription }` | limité | compte avec une invitation |
| `POST connexion` `{ login, connexion, appareil }` | limité | jeton de l'appareil, enveloppe de la clé de compte, jeton d'accès (15 min) |
| `POST session` `{ jeton, connexion }` | limité | nouveau jeton d'accès : jeton de l'appareil **et** clé de connexion (un jeton volé ne suffit pas) |
| `GET moi` | compte | le compte et l'appareil courant |
| `GET donnees` | compte | toute la base du compte (secrets chiffrés) |
| `POST operations` `{ op, … }` | compte | une écriture : `creer_hote`, `modifier_hote`, `supprimer_hote`, `creer_categorie`, `creer_identifiant`, `creer_cle_ssh`, `faire_confiance`… |
| `GET appareils`, `DELETE appareils/{id}` | compte | appareils connectés, révocation |
| `POST deconnexion` | compte | révoque l'appareil courant |
| `POST mot-de-passe` `{ ancienne, inscription }` | compte | nouveau mot de passe ; les autres appareils sont déconnectés |
| `GET relais/{id}` (WebSocket) | compte | connexion TCP vers un hôte du compte (voir ci-dessous) |
| `POST invitations` `{ heures }` | administrateur | code d'invitation à usage unique |
| `GET comptes`, `DELETE comptes/{id}` | administrateur | liste, suppression (avec la base du compte) |
| `GET journal` | administrateur | 200 derniers événements |

« limité » : 20 requêtes par minute et par adresse IP. Les erreurs sont rendues en `{ "erreur": "…" }` avec le code HTTP qui va bien (400, 401, 403, 404, 429) ; une erreur interne ne dit rien de plus que « erreur interne du serveur », le détail va au journal du service.

### Sur le poste

En mode serveur, le fichier local ne garde qu'une section `[serveur]` : adresse, identifiant, nom de l'appareil, sel et enveloppe de la clé de compte, jeton de l'appareil chiffré avec la clé de compte. Rien qui permette d'ouvrir le compte sans le mot de passe.

- **Premier lancement** : adresse du serveur, identifiant, mot de passe. L'appareil est enregistré, tout le reste vient du serveur.
- **Déverrouillage** : le mot de passe ouvre l'enveloppe gardée sur le poste, puis la session est rouverte avec le jeton de l'appareil et la clé de connexion.
- **Hors ligne** : serveur injoignable, le poste part sur son cache chiffré (30 min, lecture seule), comme en base directe.
- **Appareil révoqué ou expiré, mot de passe changé ailleurs** : le poste se réenregistre tout seul avec le mot de passe.
- **HTTPS obligatoire**, sauf vers le poste lui-même ou une adresse privée du LAN (`192.168.x.x`, `10.x.x.x`…).
- La page de statut, les profils WireGuard par hôte et la restauration d'une sauvegarde restent en base directe ; l'export de sauvegarde marche dans les deux modes.

### Relais SSH

Le poste ne joint pas les hôtes lui-même. Pour chaque hôte, il ouvre un port local (127.0.0.1) ; chaque connexion à ce port part en WebSocket vers `relais/{id}`, et le serveur ouvre la connexion vers l'hôte, en direct ou par son tunnel WireGuard. SSH, SFTP, métriques et commandes groupées s'y connectent comme à l'hôte : le chiffrement SSH reste de bout en bout et la vérification d'empreinte se fait sur le poste, le serveur ne recopie que des octets.

Le relais n'est pas un proxy ouvert :

- seuls les hôtes du compte sont joignables, par leur identifiant, jamais une adresse choisie par le poste ;
- l'hôte doit parler SSH : le serveur lit sa bannière (`SSH-2.0-…`) avant de relayer quoi que ce soit, ce qui ferme la porte à MariaDB, à un site web ou à tout autre service du réseau ;
- le serveur refuse de relayer vers lui-même (`127.0.0.0/8`, `::1`) ;
- chaque relais ouvert est noté au journal.

### Comptes et chiffrement

- **Comptes** : le mot de passe ne quitte jamais le poste. Le poste dérive une clé maître (Argon2id, 64 Mio, 3 passes), puis deux clés avec HKDF-SHA256 : une clé de connexion, seule envoyée au serveur, qui la hache encore avec Argon2id avant de la comparer en temps constant, et une clé de chiffrement qui reste sur le poste.
- **Clé de compte** : les secrets d'un compte sont chiffrés par une clé aléatoire de 256 bits, elle-même chiffrée par la clé de chiffrement du poste. Le serveur ne garde que cette enveloppe ; changer de mot de passe ne change qu'elle.
- **Une base par compte** : chaque compte a sa base MariaDB (`rackline_c_<n>`) au schéma Rackline habituel. L'annuaire (`rackline_serveur`) ne garde que de quoi authentifier : comptes, appareils, invitations, journal.
- **Inscription fermée** : le premier compte est administrateur ; les suivants s'inscrivent avec une invitation à usage unique (1 heure à 30 jours).
- **Appareils** : chaque connexion enregistre l'appareil et lui remet un jeton, valable 30 jours et prolongé à chaque usage, révocable. L'annuaire n'en garde que l'empreinte SHA-256.
- **Essais limités** : 5 échecs de suite bloquent le compte 1 minute, puis 2, 4… jusqu'à 24 heures. Un identifiant inconnu reçoit un sel factice mais stable : on ne peut pas deviner quels comptes existent.

L'utilisateur MariaDB du serveur doit pouvoir créer des bases :

```sql
CREATE USER 'rackline'@'localhost' IDENTIFIED BY 'un-mot-de-passe-solide';
GRANT ALL PRIVILEGES ON `rackline\_%`.* TO 'rackline'@'localhost';
```

| Table de l'annuaire | Contenu |
|---|---|
| `serveur_reglages` | Secret du serveur (sels factices) |
| `comptes` | Identifiant, sel et paramètres Argon2id du poste, hachage de la clé de connexion, clé de compte **chiffrée**, administrateur, base, essais |
| `appareils` | Nom, empreinte du jeton, première et dernière connexion, expiration |
| `invitations` | Empreinte du code, auteur, expiration |
| `journal` | Créations de comptes, connexions réussies et refusées, révocations |

## Base MariaDB

Rackline crée lui-même ses tables au premier lancement (migrations embarquées dans `crates/core/migrations`). Il suffit d'une base vide et d'un utilisateur :

```sql
CREATE DATABASE rackline CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE USER 'rackline'@'%' IDENTIFIED BY 'un-mot-de-passe-solide';
GRANT ALL PRIVILEGES ON rackline.* TO 'rackline'@'%';
```

| Table | Contenu |
|---|---|
| `vault_meta` | Sel Argon2, paramètres, valeur de vérification du mot de passe maître |
| `categories` | Arborescence (id, parent, nom, ordre) |
| `hosts` | Hôtes : adresse, port, type, identifiant, clé, profil WireGuard, notes |
| `credentials` | Utilisateur + mot de passe **chiffré** |
| `ssh_keys` | Clé publique + clé privée **chiffrée** |
| `wg_profiles` | Profils WireGuard, clé privée **chiffrée** |
| `known_hosts` | Empreintes des clés d'hôtes SSH |
| `status_settings` | Page de statut : titre, intervalle, historique, incidents affichés, latence |
| `status_hosts` | Hôtes publiés : nom et groupe publics |
| `status_probes` | Sondes web (https, http, tcp, ping) |
| `status_days` | Vérifications et réussites par service et par jour |
| `status_incidents` | Incidents : service, début, fin, raison |

## Compiler et tester

```sh
cargo build --release
cargo test
```

Les tests MariaDB ne tournent que si `RACKLINE_TEST_DB_URL` est défini. Chaque test crée sa propre base `rackline_t_*` :

```sh
export RACKLINE_TEST_DB_URL=mysql://rackline:motdepasse@127.0.0.1:3306
cargo test
```

Couverture (95 % des lignes minimum, vérifiée par la CI) :

```sh
cargo install cargo-llvm-cov
cargo llvm-cov --workspace --summary-only --ignore-filename-regex '(main\.rs|testing\.rs)$'
```

La TUI est testée sur un terminal virtuel (`ratatui::backend::TestBackend`) avec des scénarios clavier complets. La logique de la GUI est dans `crates/gui/src/api.rs`, testée sans fenêtre ; `main.rs` ne fait que relier les commandes Tauri. La CI (job **Build et tests**) compile tout le workspace, vérifie le formatage et clippy, lance les tests avec une MariaDB de test et échoue sous 95 % de couverture. Une PR vers `main` ne peut être mergée que si ce job est vert. Un second job compile tout sous Windows et y lance les tests du core et de la TUI.

La CI ne tourne que sur la PR `dev` → `main`, jamais sur un push ni sur une PR vers `dev` : lancer les tests en local avant de merger dans `dev`.

## Sécurité

- Mot de passe maître demandé au lancement, clé dérivée avec Argon2id (64 Mio, 3 passes, sel aléatoire).
- Chaque secret (mot de passe, clé privée SSH, clé privée WireGuard) est chiffré côté client avec XChaCha20-Poly1305 avant d'aller en base : MariaDB ne voit que du chiffré. Chaque chiffré est lié à sa table : on ne peut pas le recopier ailleurs.
- Le mot de passe maître n'est jamais stocké, même haché : une valeur connue chiffrée sert à le vérifier.
- Le coffre se verrouille après X minutes d'inactivité ou avec `L` ; la clé est alors effacée de la mémoire. Il faut le déverrouiller pour tout : liste des hôtes comme nouvelles connexions. Les sessions SSH déjà ouvertes restent actives.
- Le fichier local ne garde le mot de passe MariaDB et les clés WireGuard (privée et pré-partagée) que chiffrés, avec son propre sel.
- Empreintes SSH vérifiées à chaque connexion (premier contact enregistré, changement de clé bloqué).
- Sauvegardes `.rlbak` entièrement chiffrées avec leur propre mot de passe (Argon2id + XChaCha20-Poly1305) : les secrets n'y sont jamais en clair.
- Le cache hors ligne (`cache.rlc`) est chiffré avec la clé du coffre local, et les secrets qu'il contient restent chiffrés avec la clé de la base.
- Aucun secret en clair dans le code, les logs ou la base.
