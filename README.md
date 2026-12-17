# Rackline

**Rackline** (commande `rackline`, alias `rl`) est un gestionnaire de connexions SSH, en GUI et en CLI/TUI. Il liste tous les serveurs, routeurs et switchs, ouvre les sessions dans des onglets et garde toute la configuration (hôtes, catégories, identifiants, clés) dans une base MariaDB chiffrée côté client : on lance l'appli depuis n'importe quel poste et on retrouve tout, sans rien réimporter.

> Projet en cours de construction. L'état de chaque partie est suivi dans le [CHANGELOG](CHANGELOG.md).

## Fonctionnalités

| Fonctionnalité | État |
|---|---|
| Modèle de données et configuration locale | ✅ |
| Coffre chiffré (Argon2id + XChaCha20-Poly1305) | ⏳ |
| Base MariaDB (schéma, migrations) | ⏳ |
| Arborescence de catégories | ⏳ |
| Client SSH intégré, vérification des empreintes | ⏳ |
| CLI `rackline …` | ⏳ |
| Métriques sans agent (Linux, RouterOS, IOS, Proxmox) | ⏳ |
| TUI | ⏳ |
| Tunnel WireGuard intégré (optionnel) | ⏳ |
| GUI (Tauri + xterm.js) | ⏳ |

## Architecture

Workspace Cargo en Rust :

| Crate | Rôle |
|---|---|
| `crates/core` (`rackline-core`) | Modèle, configuration, coffre, base, tunnel, SSH, métriques |

## Configuration locale

Seul un petit fichier reste sur le poste : `~/.config/rackline/config.toml` sous Linux, `%APPDATA%\rackline\config.toml` sous Windows. La variable `RACKLINE_CONFIG` permet d'en utiliser un autre.

```toml
[database]
host = "127.0.0.1"
port = 3306
user = "rackline"
name = "rackline"

[tunnel]
# WireGuard est optionnel : désactivé par défaut, quand l'appli tourne
# sur le même réseau que la base et les hôtes.
enabled = false
address = "10.66.0.2"
peer_public_key = "…"
endpoint = "vpn.example.net:51820"
allowed_ips = "10.66.0.0/24, 192.168.10.0/24"
keepalive = 25

[vault]
# Verrouillage automatique après X minutes d'inactivité (0 = jamais)
lock_after_minutes = 15
```

Le fichier est écrit avec les droits `0600`. Il ne contient aucun secret en clair.

## Compiler

```sh
cargo build --release
cargo test
```

## Sécurité

- Mot de passe maître demandé au lancement, clé dérivée avec Argon2id.
- Chaque secret (mot de passe, clé privée SSH, clé privée WireGuard) est chiffré côté client avant d'aller en base : MariaDB ne voit que du chiffré.
- Aucun secret en clair dans le code, les logs ou la base.
