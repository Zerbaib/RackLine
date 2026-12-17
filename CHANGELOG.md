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
+) ci - fmt, clippy et tests à chaque push;
+) readme - présentation, architecture et configuration;
```
