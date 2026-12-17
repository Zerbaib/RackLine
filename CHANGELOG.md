# Changelog

Toutes les évolutions de Rackline, version par version, la plus récente en haut.

Chaque ligne suit le format `X) partie - description;` :

- `+)` ajout
- `~)` modification ou correction
- `-)` suppression

## v0.1 (en cours)

```diff
+) socle - workspace Cargo avec le crate partagé rackline-core;
+) modèle - catégories, hôtes, identifiants, clés SSH, profils WireGuard et empreintes connues;
+) modèle - types d'hôtes linux, routeros, ios, swos et proxmox;
+) config - fichier local config.toml (accès MariaDB, tunnel, verrouillage du coffre);
+) config - variable RACKLINE_CONFIG pour choisir un autre fichier;
+) config - tunnel WireGuard désactivé par défaut, activable dans la configuration;
+) config - fichier écrit en 0600 sous Unix;
+) coffre - clé maître dérivée du mot de passe avec Argon2id (64 Mio, 3 passes);
+) coffre - chaque secret chiffré avec XChaCha20-Poly1305, nonce aléatoire de 192 bits et AAD liée à son contexte;
+) coffre - vérification du mot de passe maître sans en stocker le hash;
+) coffre - verrouillage manuel et automatique après X minutes d'inactivité;
+) coffre - clés et secrets effacés de la mémoire après usage (zeroize);
+) config - mot de passe MariaDB et clé privée WireGuard chiffrés dans le fichier local;
+) base - connexion MariaDB avec sqlx, migrations embarquées appliquées au démarrage;
+) base - schéma initial : vault_meta, categories, hosts, credentials, ssh_keys, wg_profiles, known_hosts;
+) base - catégories : création, renommage, déplacement (boucles refusées), suppression en cascade;
+) base - hôtes : création, modification, déplacement, suppression, recherche par nom;
+) base - identifiants, clés SSH et profils WireGuard chiffrés avant l'écriture;
+) base - empreintes d'hôtes SSH avec détection d'un changement de clé;
+) arborescence - arbre des catégories et des hôtes, hôtes sans catégorie à part;
+) arborescence - chemins de catégories « Homelab/Réseau », insensibles à la casse;
+) arborescence - filtre de recherche sur le nom, l'adresse, le type et les notes, en gardant les catégories parentes;
+) arborescence - réordonner une catégorie parmi ses sœurs;
+) workspace - ouverture commune : coffre local, connexion MariaDB, coffre de la base créé au premier lancement;
+) agent - garde les clés en mémoire entre deux commandes, comme ssh-agent (socket Unix 0600);
+) agent - oubli des clés après le délai d'inactivité ou sur `rackline lock`;
+) cli - binaires `rackline` et `rl`;
+) cli - `init` : accès MariaDB et mot de passe maître, en interactif ou par options;
+) cli - `unlock`, `lock` et `status`;
+) cli - `ls` en arbre, filtré par catégorie ou par recherche (`-s`);
+) cli - `add`, `edit`, `show`, `rm` et `mv` pour les hôtes, recherche par début de nom;
+) cli - `cat add|rename|mv|up|down|rm`, parents créés automatiquement;
+) cli - `cred add|ls|passwd|rm` et `key add|ls|rm`, secrets demandés sans écho;
+) cli - `tunnel on|off|set` pour activer ou régler WireGuard;
+) ci - fmt, clippy et tests à chaque push;
+) ci - job « Build et tests » avec une MariaDB de test, requis pour merger vers main;
+) readme - présentation, architecture et configuration;
```
