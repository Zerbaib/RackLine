# Rackline

**Rackline** (commande `rackline`, alias `rl`) est un gestionnaire de connexions SSH, en GUI et en CLI/TUI. Il liste tous les serveurs, routeurs et switchs, ouvre les sessions dans des onglets et garde toute la configuration (hôtes, catégories, identifiants, clés) dans une base MariaDB chiffrée côté client : on lance l'appli depuis n'importe quel poste et on retrouve tout, sans rien réimporter.

> Projet en cours de construction. L'état de chaque partie est suivi dans le [CHANGELOG](CHANGELOG.md).

## Fonctionnalités

| Fonctionnalité | État |
|---|---|
| Modèle de données et configuration locale | ✅ |
| Coffre chiffré (Argon2id + XChaCha20-Poly1305) | ✅ |
| Base MariaDB (schéma, migrations) | ✅ |
| Arborescence de catégories | ✅ |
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

La CI (job **Build et tests**) compile tout le workspace, vérifie le formatage et clippy, et lance les tests avec une MariaDB de test. Une PR vers `main` ne peut être mergée que si ce job est vert.

## Sécurité

- Mot de passe maître demandé au lancement, clé dérivée avec Argon2id (64 Mio, 3 passes, sel aléatoire).
- Chaque secret (mot de passe, clé privée SSH, clé privée WireGuard) est chiffré côté client avec XChaCha20-Poly1305 avant d'aller en base : MariaDB ne voit que du chiffré. Chaque chiffré est lié à son contexte (table, identifiant) : on ne peut pas le recopier sur une autre ligne.
- Le mot de passe maître n'est jamais stocké, même haché : une valeur connue chiffrée sert à le vérifier.
- Le coffre se verrouille après X minutes d'inactivité (`[vault] lock_after_minutes`) ou à la demande ; la clé est alors effacée de la mémoire.
- Le fichier local ne garde le mot de passe MariaDB et la clé WireGuard que chiffrés, avec son propre sel.
- Aucun secret en clair dans le code, les logs ou la base.
