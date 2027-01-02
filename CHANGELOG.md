# Changelog

Toutes les évolutions de Rackline, version par version, la plus récente en haut.

Chaque ligne suit le format `X) partie - description;` :

- `+)` ajout
- `~)` modification ou correction
- `-)` suppression

## v1.9.71 (02/01/2027)

```diff
+) relais - service rackline-relais, à installer sur le serveur de la base : il achemine les connexions entre les sites quand les postes WireGuard ne peuvent parler qu'à ce serveur;
+) relais - aucun mot de passe ni accès à la base ; seules les instances d'une même base s'y retrouvent, SSH reste chiffré de bout en bout;
+) paquets - rackline-relais et son service systemd dans le .deb, le .rpm et l'archive (livré arrêté);
~) lien - chaque instance se connecte en sortie au relais et s'y reconnecte seule ; liaison directe gardée en secours;
+) tui - N : état du service relais, et quoi installer s'il manque;
+) doc - README : installation du service relais;
~) version - 1.9.71;
```

## v1.9.68 (02/01/2027)

```diff
+) lien - lien entre sites : chaque instance relaie les autres vers les hôtes de son réseau, dans les deux sens, à travers le tunnel WireGuard qui mène à la base;
+) lien - les deux instances s'authentifient avec la clé de la base ; seuls les hôtes enregistrés peuvent être demandés, SSH reste chiffré de bout en bout;
+) lien - la passerelle continue quand le coffre est verrouillé;
+) base - tables sites et instances, site de chaque hôte (migration 0003) : tous les postes doivent être mis à jour;
+) tui - champ « Site » dans la fiche d'un hôte, site et port du lien dans les réglages (S);
+) tui - N : sites reliés, état de la passerelle, essai du lien ; rappel dans la barre du haut;
+) sauvegarde - le site de chaque hôte est exporté et restauré;
~) cœur - SSH, SFTP, métriques, commandes groupées et rl status passent par l'autre site quand l'hôte s'y trouve;
~) tunnel - repris tel quel au déverrouillage s'il sert encore : un second tunnel avec la même clé coupait les sessions ouvertes;
~) tunnel - plusieurs connexions entrantes simultanées acceptées;
+) doc - README : lien entre sites;
~) version - 1.9.68;
```

## v1.9.61 (02/01/2027)

```diff
-) serveur - serveur avec comptes (rl serveur), son API, son relais SSH et son annuaire, jamais publiés sur main;
-) cœur - mode serveur du poste (section [serveur] du fichier local) : Rackline se connecte directement à MariaDB, par le tunnel WireGuard s'il est activé;
~) cœur - dépendances HTTP et WebSocket retirées;
-) doc - README : section du serveur RackLine;
~) cœur - calcul de pourcentage simplifié (clippy 1.101);
~) version - 1.9.61;
```

## v1.9.56 (02/01/2027)

```diff
-) statut - page de statut publique : rl status --serve, son API JSON, ses sondes web et son service systemd;
-) tui - écran « Page de statut » (P), champs « Page publique » du formulaire d'un hôte, compteur dans la barre du haut;
-) doc - docs/api-statut.md et la section du README ; commandes pour retirer l'ancien service;
~) tui - rl status reste la vue en direct de toutes les machines dans le terminal;
~) base - les tables status_* et leur contenu ne sont pas effacés, ils ne servent plus;
~) version - 1.9.56;
```

## v1.9.53 (02/01/2027)

```diff
-) gui - application graphique (rackline-gui, Tauri) : Rackline redevient une application terminal seulement;
-) paquets - AppImage et installeur Windows, qui ne contenaient que l'application graphique;
~) paquets - .deb et .rpm construits avec cargo-deb et cargo-generate-rpm : rackline et rl seuls, sans WebKitGTK ni GTK ; même nom de paquet, la mise à jour par apt retire rackline-gui;
~) scripts - install-deps : plus de bibliothèques graphiques ni de WebView2 à installer;
+) tui - o oublie l'empreinte SSH d'un hôte réinstallé (c'était possible seulement dans l'application graphique);
~) ci - plus de compilation ni d'essai de l'application graphique;
~) doc - README et captures : terminal seulement;
~) version - 1.9.53;
```

## v1.9.50 (02/01/2027)

```diff
~) ci - CI lancée uniquement sur la PR dev → main : plus rien sur les push ni sur les PR vers dev;
~) ci - une PR vers main qui ne vient pas de dev est refusée en quelques secondes, sans compiler;
~) ci - Release : essai à blanc seulement sur la PR dev → main ou à la main ; la publication sur tag ne change pas;
~) doc - README : quand la CI tourne;
~) version - 1.9.50;
```

## v1.9.49 (20/12/2026)

```diff
+) cœur - mode serveur : section [serveur] du fichier local (adresse, identifiant, appareil) ; ni base ni tunnel à régler sur le poste;
+) cœur - première connexion d'un poste à un compte : l'appareil est enregistré, son jeton gardé chiffré avec la clé de compte;
+) cœur - déverrouillage avec le seul mot de passe du compte, même sans réseau (cache chiffré, 30 min, lecture seule);
+) cœur - appareil révoqué ou expiré, mot de passe changé ailleurs : le poste se réenregistre avec le mot de passe;
+) cœur - en mode serveur, lectures depuis la base du compte, écritures une à une, secrets chiffrés sur le poste, hôtes joints par le relais;
+) cœur - jeton d'accès renouvelé tout seul ; déconnexion d'un poste (appareil révoqué, fichier local remis à zéro);
~) serveur - la reprise de session exige le jeton de l'appareil et le mot de passe : un jeton volé ne suffit pas;
~) cœur - la page de statut, les profils WireGuard par hôte et la restauration de sauvegarde restent en base directe;
~) ci - formatage du relais;
+) doc - README : mode serveur du poste;
~) version - 1.9.49;
```

## v1.9.44 (20/12/2026)

```diff
+) serveur - relais : /api/v1/relais/{id} en WebSocket ouvre la connexion TCP vers un hôte du compte, en direct ou par le tunnel du serveur;
+) serveur - relais réservé aux hôtes qui parlent SSH (bannière lue avant tout) et jamais vers le serveur lui-même;
+) serveur - chaque relais ouvert est noté au journal;
+) cœur - relais côté poste : un port local par hôte, relié au serveur ; SSH, SFTP, métriques et commandes groupées passent par lui, chiffrés de bout en bout;
+) doc - README : relais SSH;
~) version - 1.9.44;
```

## v1.9.41 (20/12/2026)

```diff
+) serveur - rl serveur : API JSON sous /api/v1, à placer derrière un reverse proxy HTTPS (127.0.0.1:8485 par défaut);
+) serveur - code d'installation affiché au premier lancement, exigé pour créer le compte administrateur;
+) serveur - connexion d'un appareil, jeton d'accès de 15 min renouvelé avec le jeton de l'appareil, déconnexion, révocation;
+) serveur - base du compte servie entière (secrets chiffrés) et écritures une à une (hôtes, catégories, identifiants, clés SSH, empreintes);
+) serveur - administration : invitations, liste et suppression des comptes, journal;
+) serveur - 20 requêtes par minute et par adresse sur les routes d'authentification (X-Forwarded-For lu derrière le proxy local);
+) serveur - rl serveur --installer-service : service systemd rackline-serveur.service, mot de passe maître en identifiant chiffré;
+) cœur - le serveur reprend la configuration locale : accès MariaDB et tunnel WireGuard du coffre local;
~) cœur - identifiants et clés SSH enregistrables déjà chiffrés (le serveur ne les déchiffre jamais);
+) doc - README : lancer le serveur, reverse proxy (Caddy, nginx), API;
~) version - 1.9.41;
```

## v1.9.36 (20/12/2026)

```diff
+) comptes - dérivation sur le poste : Argon2id puis HKDF-SHA256 en une clé de connexion (envoyée au serveur) et une clé de chiffrement (gardée sur le poste);
+) comptes - clé de compte aléatoire chiffrée par la clé du poste : le serveur ne lit aucun secret, changer de mot de passe ne change que l'enveloppe;
+) serveur - annuaire des comptes (base rackline_serveur) : une base MariaDB par compte, au schéma Rackline habituel;
+) serveur - inscription fermée : premier compte administrateur, invitations à usage unique;
+) serveur - appareils : jeton de 30 jours prolongé à chaque usage, révocable, seule son empreinte est gardée;
+) serveur - 5 échecs de connexion bloquent le compte 1 min, puis 2, 4… jusqu'à 24 h ; sel factice pour un identifiant inconnu;
+) serveur - journal des créations de comptes, connexions et révocations;
+) doc - README : serveur RackLine (en préparation), comptes, tables de l'annuaire;
~) version - 1.9.36;
```

## v1.9.33 (20/12/2026)

```diff
+) docs - documentation complète de l'API JSON de la page de statut (docs/api-statut.md) : routes, codes de réponse, chaque champ, calcul des états et des incidents, raisons d'échec, exemples de bot en Python et JavaScript;
~) readme - lien vers la documentation de l'API de statut;
~) version - 1.9.33;
```

## v1.9.31 (19/12/2026)

```diff
~) tunnel - MTU de 1280 par défaut au lieu de 1420 : sur un lien à MTU réduite, les gros paquets (TLS de MariaDB) se perdaient et la base ne répondait pas (« pool timed out »);
+) tunnel - MTU réglable par « mtu » dans [tunnel] du fichier local (576 à 1420);
~) version - 1.9.31;
```

## v1.8.29 (19/12/2026)

```diff
~) tunnel - poignée de main dès le montage, sans attendre une première connexion;
~) tunnel - le poste lui-même (127.0.0.0/8) reste toujours en direct, même avec AllowedIPs = 0.0.0.0/0;
~) cœur - « Tester la connexion » dit pourquoi : pair muet (endpoint, clés publiques), pair qui répond sans poignée de main (clé pré-partagée), base hors AllowedIPs, base injoignable à travers le tunnel;
~) version - 1.8.29;
```

## v1.8.27 (19/12/2026)

```diff
+) cœur - tunnel WireGuard : clé pré-partagée (PresharedKey) optionnelle, chiffrée dans le fichier local et transmise au pair ; vide = gardée, « aucune » = retirée;
+) cœur - lecture d'un fichier WireGuard standard (.conf, [Interface]/[Peer]) pour remplir les réglages du tunnel;
+) tui - champ « Clé pré-part. » au premier lancement, à l'écran de verrouillage (F2) et dans les réglages (S) ; F3 importe le fichier .conf indiqué;
+) gui - champ « Clé pré-partagée » et bouton « Importer un fichier .conf » au premier lancement, dans les réglages du tunnel de l'écran de verrouillage et dans les réglages;
~) tui - les réglages (S) reprennent les champs du tunnel du premier lancement, dans le même ordre;
~) tunnel - sans la clé pré-partagée exigée par le pair, aucune poignée de main n'aboutissait (« pool timed out »);
+) doc - README : clé pré-partagée et import d'un .conf;
~) version - 1.8.27;
```

## v1.7.23 (19/12/2026)

```diff
+) cœur - page de statut : hôtes publiés (bannière SSH, à travers le tunnel s'il est activé) et sondes web https, http, tcp et ping, vérifiés en parallèle;
+) cœur - page de statut : disponibilité comptée par jour dans la base (90 jours par défaut), incident ouvert après deux échecs de suite et refermé au retour;
+) cœur - page de statut : rien d'interne publié (nom et groupe publics, raisons d'échec génériques);
+) base - tables status_settings, status_hosts, status_probes, status_days et status_incidents;
+) serveur - rl status --serve : page de statut publique à placer derrière un reverse proxy (127.0.0.1:8484 par défaut);
+) serveur - API JSON pour un bot d'alertes : /api/statut.json, /api/services/{id}, /api/incidents.json, /sante;
+) serveur - rl status --installer-service : service systemd, mot de passe maître confié à systemd en identifiant chiffré;
+) tui - écran « Page de statut » (P) : réglages, hôtes publiés (p), sondes web (a, ↵, d) ; champs publics dans le formulaire d'hôte;
+) gui - Réglages › Page de statut : réglages, hôtes publiés, sondes web ; champs publics dans le formulaire d'hôte ; pastille « statut » dans la barre du haut;
+) doc - README : page de statut, service systemd, reverse proxy (Caddy, nginx), API JSON;
~) version - 1.7.23;
```

## v1.6.14 (18/12/2026)

```diff
+) cœur - réglages du tunnel avec le seul coffre local (sans joindre la base) et essai d'une configuration (tunnel puis base);
+) tui - premier lancement : tunnel WireGuard optionnel (clé générée ou collée) et essai de la connexion (F2) ; écran de verrouillage : F2 règle le tunnel sans la base;
+) gui - premier lancement : section tunnel WireGuard (Générer, Tester la connexion) ; écran de verrouillage : bouton « Réglages du tunnel » sans la base;
+) doc - README : régler le tunnel sans joindre la base;
```

## v1.5.11 (18/12/2026)

```diff
~) paquets - dépôt APT à l'adresse https://zerbaib.fr/RackLine : apt refusait la redirection de zerbaib.github.io vers http://zerbaib.fr;
~) version - 1.5.11;
```

## v1.4.9 (18/12/2026)

```diff
+) cœur - mode hors ligne : cache local chiffré de la base, utilisable 30 min après le dernier contact (lecture seule), lancement possible hors ligne;
+) cœur - liaison avec la base retestée toutes les 30 s puis toutes les 5 min une fois le cache expiré ; journal des chutes, fins de cache et retours;
+) tui - mode hors ligne : bandeau et pastille de la base, alertes (chute, fin du cache, retour), journal (J), nouvel essai (R), modifications bloquées;
+) gui - mode hors ligne : pastille et bandeau de la base, alertes, journal, bouton Réessayer, boutons de modification désactivés;
+) doc - README : section « Mode hors ligne »;
```

## v1.3.6 (18/12/2026)

```diff
+) paquets - dépôt APT signé sur GitHub Pages : « apt update && apt upgrade » met Rackline à jour;
+) scripts - depot-apt.sh construit le dépôt (InRelease, Release.gpg, clé publique, page d'accueil) à partir des .deb;
+) ci - Release : job « Dépôt APT » après la release, garde les 5 dernières versions et pousse la branche gh-pages;
+) ci - le dépôt APT est testé à chaque essai du workflow : installation de la version précédente puis mise à jour avec apt;
~) docs - README : ajout du dépôt APT sur une machine et mise en place de la clé de signature;
~) version - 1.3.6;
```

## v1.2.3 (18/12/2026)

```diff
~) tui - le terminal SSH répond aux requêtes de l'hôte (position du curseur, état, attributs) : RouterOS active ses couleurs;
~) ssh - la méthode d'authentification qui a marché est essayée d'abord : moins d'échecs journalisés sur l'hôte, plus de blocage anti-bruteforce (Connection refused);
~) gui - Windows : l'application ne se ferme plus au démarrage (conflit COM/OLE entre sysinfo et la fenêtre) ; vérifié par la CI Windows;
```

## v1.1.0 (18/12/2026)

```diff
~) ci - Release : une release déjà créée à la main pour le tag est complétée au lieu de faire échouer la publication;
~) paquets - le .deb et le .rpm installent aussi rackline et rl dans /usr/bin (seule la GUI était installée);
+) ci - Release vérifie que le .deb et le .rpm contiennent rackline, rl et rackline-gui;
~) ci - note de version : section « ## vX.Y.Z » du CHANGELOG si elle existe, sinon « ## vX.Y »;
~) ssh - chiffrements AES (CTR, GCM, CBC), HMAC-SHA1, échanges Diffie-Hellman et ECDH acceptés : plus d'erreur « No common Cipher » avec les équipements sans chacha20-poly1305;
~) batch - sortie nettoyée : barres de progression (\r), couleurs et séquences de terminal ne débordent plus sur l'écran de la TUI;
~) tui - icônes larges (cadenas, clé, éclair) remplacées par des symboles simples, affichés pareil dans tous les terminaux;
~) version - 1.1.0;
```

## v1.0 (18/12/2026)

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
+) tui - binaires `rackline` et `rl` qui lancent directement l'interface terminal;
+) tui - assistant du premier lancement : accès MariaDB et mot de passe maître;
+) tui - écran de verrouillage, verrouillage manuel (L) et après X minutes d'inactivité;
+) tui - arbre des hôtes repliable avec compteurs, fiche de l'hôte, onglets (Alt+1..9);
+) tui - recherche instantanée sur le nom, l'adresse, le type et les notes;
+) tui - formulaires hôte et catégorie : ajout, édition, déplacement, réordonnancement, suppression;
+) tui - coffre : identifiants (mot de passe chiffré) et import de clés SSH;
+) tui - réglages : tunnel WireGuard activable, profil, délai de verrouillage;
+) tui - aide des raccourcis (?);
+) gui - application Tauri 2 `rackline-gui`, mêmes données que la TUI;
+) gui - premier lancement et écran de verrouillage, verrouillage manuel (Ctrl+L) et après inactivité;
+) gui - arbre des hôtes avec glisser-déposer, fiche de l'hôte, recherche (Ctrl+K);
+) gui - onglets de terminal xterm.js et vue divisée;
+) gui - fenêtres hôte, catégorie, coffre (identifiants, import de clé par fichier ou contenu) et réglages;
~) core - message « coffre verrouillé » sans référence à l'ancienne CLI;
+) tests - logique de la GUI testée sans fenêtre;
+) ci - installation de WebKitGTK pour compiler la GUI;
+) readme - section GUI et captures;
+) poste - métriques de la machine qui fait tourner Rackline, sous Linux et Windows (sysinfo);
+) poste - système via /etc/os-release, noyau, CPU, uptime, charge moyenne;
+) poste - CPU global et par thread, RAM, swap, disques (pseudo-systèmes de fichiers ignorés);
+) poste - débits réseau par interface, températures CPU/NVMe/GPU, ventilateurs et conso RAPL (Linux);
+) tui - « Ce poste » en tête de l'arbre (touche h), résumé dans les barres du haut et du bas;
+) gui - carte « Ce poste », résumé dans la barre du haut et panneau détaillé, rafraîchis toutes les 2 s;
+) ci - job Windows : build complet, tests du core et de la TUI;
+) ssh - client SSH intégré (russh) : mot de passe ou clé privée, pseudo-terminal xterm-256color;
+) ssh - empreinte enregistrée à la première connexion, connexion bloquée si elle change;
+) ssh - sessions indépendantes du coffre : elles restent ouvertes quand il se verrouille;
+) tui - sessions SSH dans les onglets avec émulateur vt100 (couleurs, curseur, taille);
+) tui - Alt+X ferme la session, w ferme l'onglet d'une session terminée;
+) gui - sessions SSH dans les terminaux xterm.js, reconnexion avec Entrée;
+) gui - bouton « Oublier l'empreinte » dans la fiche de l'hôte;
+) gui - Ctrl+K et Ctrl+L laissés au shell dans un terminal (Ctrl+Maj+K / Ctrl+Maj+L);
+) tests - serveur SSH de test en mémoire (mot de passe, clé, écho, taille);
~) socle - Rust 1.89 minimum (russh);
+) metriques - relevé sans agent par SSH, en fond, renouvelé après une minute;
+) metriques - Linux générique (os-release, /proc, df, /sys) pour Debian, Ubuntu, AlmaLinux…;
+) metriques - Proxmox (pveversion) et MikroTik RouterOS (resource, health);
+) ssh - exécution de commande (exec) à côté des shells interactifs;
+) tui - fiche : modèle, système, uptime, CPU, RAM, disque, température ; touche m;
+) gui - fiche remplie par le relevé, bouton « ↻ rafraîchir », interfaces;
+) tui - gui - pastille de l'hôte verte ou rouge selon le dernier relevé;
-) cli - sous-commandes retirées : seules la TUI et la GUI sont gardées;
-) agent - agent de déverrouillage retiré avec la CLI;
~) base - délai de connexion à MariaDB limité à 10 s;
+) tests - TUI testée sur terminal virtuel avec des scénarios clavier;
+) tests - outils de test partagés (bases jetables, configuration de test);
+) ci - fmt, clippy et tests à chaque push;
+) ci - job « Build et tests » avec une MariaDB de test, requis pour merger vers main;
+) ci - couverture mesurée avec cargo-llvm-cov, échec sous 95 % des lignes;
+) readme - captures de la TUI;
+) readme - présentation, architecture et configuration;
+) tunnel - WireGuard en espace utilisateur (boringtun + pile TCP smoltcp), sans root ni interface réseau;
+) tunnel - MariaDB, sessions SSH et métriques relayées par un port local quand l'adresse est dans AllowedIPs;
+) tunnel - adresses hors AllowedIPs toujours en connexion directe;
+) tunnel - endpoint du pair mis à jour à chaque paquet authentifié (itinérance);
+) tunnel - sessions SSH ouvertes conservées au verrouillage;
+) tunnel - ports et numéros de séquence TCP aléatoires, keepalive TCP pour fermer les connexions mortes;
+) tunnel - clé privée importée ou générée (« générer »), clé publique affichée dans les réglages;
+) tunnel - configuration vérifiée à l'enregistrement (clés, adresses, AllowedIPs, endpoint);
+) tui - état du tunnel dans la barre du haut (poignée de main, en attente, direct);
+) gui - pastille du tunnel avec l'âge de la dernière poignée de main;
~) espace de travail - le tunnel activé est monté au déverrouillage au lieu d'être refusé;
+) sftp - client SFTP sur la connexion SSH vérifiée (lister, envoyer, récupérer, créer, renommer, supprimer);
+) sftp - transferts par blocs, sans charger le fichier en mémoire;
+) tui - onglet SFTP (touche f) avec navigation, envoi, récupération et confirmation des suppressions;
+) gui - onglet SFTP (bouton ⇅ SFTP) avec double-clic, actions par ligne et glisser-déposer;
+) sftp - connexion gardée au verrouillage, opérations refusées tant que le coffre est fermé;
+) tests - serveur SSH de test relayant le sous-système sftp vers le sftp-server d'OpenSSH;
+) import - hôtes depuis ~/.ssh/config (Host, HostName, Port, User, IdentityFile), jokers et Match ignorés;
+) import - hôtes SSH depuis un export mRemoteNG, dossiers repris en sous-catégories, autres protocoles ignorés;
+) import - clés IdentityFile importées au coffre une seule fois, utilisateurs reliés aux identifiants existants;
+) import - hôtes déjà présents ignorés, mots de passe jamais importés, fichier mRemoteNG chiffré refusé;
+) tui - import d'hôtes (touche I) avec choix de la source, du fichier et de la catégorie;
+) gui - import d'hôtes (bouton ⇩) avec bilan;
+) tui - vue divisée (Alt+S) : deux onglets de session côte à côte, terminaux à mi-largeur;
+) tui - Alt+O pour passer d'un cadre à l'autre, cadre actif marqué;
~) gui - vue divisée : cadre actif souligné, clic pour lui donner le focus, onglets SFTP pris en compte;
~) ci - place disque libérée sur le runner et infos de débogage réduites (la couverture saturait le disque);
+) scripts - install-deps.sh : dépendances de compilation sous Linux (Debian/Ubuntu, Fedora/Alma/RHEL, Arch, openSUSE, Alpine) et Rust via rustup;
+) scripts - install-deps.ps1 : dépendances de compilation sous Windows (Build Tools C++, WebView2, rustup) via winget;
+) scripts - options --yes, --tests, --sans-rust, --dry-run (Linux) et -Tests, -SansRust, -DryRun (Windows);
~) ci - le job Linux installe ses dépendances avec install-deps.sh et le vérifie avec shellcheck;
~) ci - le job Windows exécute install-deps.ps1 à blanc sous PowerShell 5.1 et 7;
+) logo - logo Rackline : une ligne qui relie deux serveurs et un terminal, version complète et version petites tailles (docs/logo);
+) gui - logo dans la barre du haut, l'écran de verrouillage, le premier lancement et le favicon;
~) gui - icônes de l'application (png, ico) redessinées depuis le logo;
+) docs - logo en tête du README;
+) status - commande rl status (ou rackline status) : toutes les machines en direct, comme top;
+) status - relevés SSH en parallèle (16 au plus), toutes les 5 s, intervalle réglable de 2 à 60 s (+ et -);
+) status - colonnes état, système, CPU, RAM, disque, charge, uptime et débits réseau, détail de la machine choisie;
+) status - tri par CPU, RAM, disque ou nom, regroupement par catégorie, filtre, ouverture dans la TUI (Entrée);
+) metriques - charge, swap, nombre de cœurs et débits réseau des interfaces physiques (Linux), nombre de cœurs (RouterOS);
+) batch - commandes groupées : une commande sur plusieurs machines par SSH, en parallèle (1 à 16), délai maximal par machine;
+) batch - confirmation pour toute commande qui n'est pas une simple lecture (sudo, redirection, apt…);
+) batch - bilan réussies / échecs / injoignables, durée, code de sortie et sortie de chaque machine;
+) batch - relance des seuls échecs, enregistrement des sorties dans un fichier .log;
+) tui - cases à cocher dans l'arbre (Espace, * pour une catégorie), touche x, onglet de résultats;
+) gui - cases à cocher dans l'arbre, cadre « machines cochées », formulaire et onglet de résultats;
+) ci - workflow Release : à chaque tag vX.Y.Z, binaires Linux et Windows publiés avec leurs empreintes SHA256;
+) ci - vérification que le tag correspond aux versions de Cargo.toml et tauri.conf.json, note de version tirée du CHANGELOG;
~) gui - paquets activés : deb, rpm, AppImage et installeur Windows (NSIS);
+) sauvegarde - fichier .rlbak chiffré avec son propre mot de passe (Argon2id + XChaCha20-Poly1305), indépendant de la base;
+) sauvegarde - contenu au choix : hôtes et catégories, identifiants, clés SSH, empreintes, profils WireGuard;
+) sauvegarde - aperçu avant restauration (date, origine, contenu, changements), mode fusionner ou remplacer tout;
+) sauvegarde - secrets rechiffrés avec la clé du coffre de destination, liens rattachés par nom;
+) tui - touche B : export et restauration de sauvegarde;
+) gui - bouton « ⇪ Sauvegarde » : export et restauration côte à côte;
~) tui - les formulaires s'élargissent selon leur contenu;
~) version - première version publiée : 1.0.0 (Cargo.toml, tauri.conf.json);
```
