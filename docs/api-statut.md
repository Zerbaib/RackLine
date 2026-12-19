# API JSON de la page de statut

`rl status --serve` sert, à côté de la page web, une petite API JSON en lecture seule. Elle est faite pour être interrogée par un programme (un bot Discord, un script de supervision…) qui gère lui-même les alertes : RackLine n'en envoie aucune.

Cette page décrit les routes, chaque champ des réponses, la façon dont les états et les incidents sont calculés, et comment s'en servir pour des alertes. Pour installer le service et le reverse proxy, voir la section « Page de statut publique » du [README](../README.md#page-de-statut-publique--rl-status---serve).

## Sommaire

- [En bref](#en-bref)
- [Routes](#routes)
- [En-têtes et codes de réponse](#en-têtes-et-codes-de-réponse)
- [`GET /api/statut.json`](#get-apistatutjson)
- [`GET /api/services/{id}`](#get-apiservicesid)
- [`GET /api/incidents.json`](#get-apiincidentsjson)
- [`GET /sante`](#get-sante)
- [Comment les états sont calculés](#comment-les-états-sont-calculés)
- [Écrire un bot d'alertes](#écrire-un-bot-dalertes)
- [Stabilité](#stabilité)

## En bref

- Adresse : celle de la page, par exemple `https://status.zerbaib.fr` derrière le proxy, ou `http://127.0.0.1:8484` sur le serveur lui-même.
- Lecture seule, sans compte ni clé : seules les requêtes `GET` (et `HEAD`) existent.
- Tout est en JSON UTF-8, avec des clés en français et en `snake_case`.
- Les instants sont des **secondes Unix** (UTC), les durées des secondes, les latences des millisecondes, les disponibilités des **pourcentages** de 0 à 100 arrondis au centième.
- Les jours (`jours[].date`) sont des journées **UTC** au format `AAAA-MM-JJ`.
- Un champ sans valeur vaut `null` ; aucun champ n'est jamais omis.
- Les données changent une fois par tour de relevé (`intervalle_s`, 60 s par défaut) : interroger l'API plus souvent ne rend rien de plus frais.

Rien d'interne n'est publié : ni adresse IP, ni nom d'hôte, ni nom interne, ni message d'erreur brut, ni CPU ou mémoire. Un hôte n'apparaît que s'il a été publié, sous son **nom public** et dans son **groupe public**.

## Routes

| Méthode et route | Réponse | Contenu |
|---|---|---|
| `GET /api/statut.json` | JSON | le rapport complet : réglages publics, état d'ensemble, tous les services et leur historique, incidents |
| `GET /api/services/{id}` | JSON | un seul service (même objet qu'un élément de `groupes[].services`) |
| `GET /api/incidents.json` | JSON | la liste des incidents de la période (même liste que `incidents` du rapport) |
| `GET /sante` | texte | `ok` tant que le service tourne |
| `GET /` | HTML | la page de statut |
| `GET /statut.js`, `GET /logo.svg` | JS, SVG | ressources de la page |

`{id}` vaut `h<n>` pour un hôte (n = numéro de la fiche dans la base) ou `s<n>` pour une sonde web. Le suffixe `.json` est accepté : `/api/services/h12` et `/api/services/h12.json` répondent la même chose.

Toute autre route répond `404` avec le texte `introuvable`.

## En-têtes et codes de réponse

Réponses de l'API (`/api/…`) :

| En-tête | Valeur | Pourquoi |
|---|---|---|
| `Content-Type` | `application/json; charset=utf-8` | |
| `Cache-Control` | `no-store` | jamais de réponse périmée servie par un cache |
| `Access-Control-Allow-Origin` | `*` | lisible depuis une page d'un autre site (widget, tableau de bord) |

Toutes les réponses portent aussi `Content-Security-Policy`, `X-Content-Type-Options: nosniff` et `Referrer-Policy: no-referrer`.

| Code | Quand | Corps |
|---|---|---|
| `200` | cas normal | le document demandé |
| `404` | `/api/services/{id}` avec un identifiant inconnu | `{"erreur": "service inconnu"}` |
| `503` | le service vient de démarrer et le premier tour de relevé n'est pas fini (quelques secondes) | `{"erreur": "premier relevé en cours"}` |

Un `503` est donc normal juste après un redémarrage du service : il suffit de réessayer au tour suivant. Une erreur réseau ou un `502` venant du reverse proxy veut dire que le service lui-même est arrêté.

## `GET /api/statut.json`

Le rapport complet, celui que la page web lit elle-même.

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
  "global": {
    "etat": "degrade",
    "en_ligne": 7,
    "hors_ligne": 1,
    "en_attente": 0,
    "total": 8
  },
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
            {
              "date": "2026-12-18",
              "verifications": 1440,
              "reussies": 1410,
              "disponibilite": 97.92,
              "latence_moy_ms": 1,
              "incidents": 1
            }
          ]
        }
      ]
    },
    {
      "nom": "Services web",
      "services": [
        {
          "id": "s3",
          "nom": "Site principal",
          "groupe": "Services web",
          "type": "https",
          "etat": "en_ligne",
          "depuis": 1797200000,
          "verifie_a": 1797634800,
          "latence_ms": 84,
          "raison": null,
          "disponibilite": { "jour": 100.0, "7j": 100.0, "30j": 99.98, "periode": 99.99 },
          "jours": []
        }
      ]
    }
  ],
  "incidents": [
    {
      "id": 4,
      "service": "h12",
      "nom": "Proxmox 2",
      "debut": 1797633660,
      "fin": null,
      "duree_s": 1140,
      "en_cours": true,
      "raison": "délai dépassé"
    }
  ]
}
```

(`jours` est raccourci ici : il compte en réalité un élément par jour de la période.)

### Racine

| Champ | Type | Description |
|---|---|---|
| `version` | texte | version de RackLine qui sert la page (`1.9.33`) |
| `titre` | texte | titre de la page (réglage) |
| `sous_titre` | texte | sous-titre (réglage), `""` s'il n'y en a pas |
| `genere_a` | entier | instant où ce rapport a été calculé |
| `intervalle_s` | entier | secondes entre deux tours de relevé (10 à 3600) |
| `historique_jours` | entier | longueur de la période, en jours (1 à 365, 90 par défaut) |
| `latence_publiee` | booléen | `false` si la latence est masquée : tous les champs de latence valent alors `null` |
| `incidents_affiches` | entier | nombre d'incidents que la page montre (0 à 100) ; la liste `incidents` de l'API en contient davantage |
| `global` | objet | état d'ensemble, voir ci-dessous |
| `groupes` | liste | les groupes publics et leurs services, dans l'ordre de la page |
| `incidents` | liste | les incidents de la période, du plus récent au plus ancien, 100 au plus |

### `global`

| Champ | Type | Description |
|---|---|---|
| `etat` | texte | `operationnel`, `degrade`, `panne` ou `inconnu` |
| `en_ligne` | entier | services `en_ligne` |
| `hors_ligne` | entier | services `hors_ligne` |
| `en_attente` | entier | services `en_attente` |
| `total` | entier | tous les services publiés |

`etat` se déduit des compteurs :

| `etat` | Condition |
|---|---|
| `inconnu` | aucun service publié, ou tous `en_attente` |
| `operationnel` | aucun service `hors_ligne` |
| `panne` | au moins un `hors_ligne` et aucun `en_ligne` |
| `degrade` | au moins un `hors_ligne` et au moins un `en_ligne` |

### `groupes[]`

| Champ | Type | Description |
|---|---|---|
| `nom` | texte | nom du groupe public ; `Services` pour les services sans groupe |
| `services` | liste | les services du groupe (hôtes d'abord, puis sondes web) |

### Service (`groupes[].services[]`)

| Champ | Type | Description |
|---|---|---|
| `id` | texte | identifiant stable : `h<n>` (hôte) ou `s<n>` (sonde web) |
| `nom` | texte | nom public |
| `groupe` | texte | groupe public (le même que `groupes[].nom`) |
| `type` | texte | pour un hôte, son type de fiche : `linux`, `proxmox`, `routeros`, `ios`, `swos` ; pour une sonde : `https`, `http`, `tcp <port>` (par exemple `tcp 587`) ou `ping` |
| `etat` | texte | `en_ligne`, `hors_ligne` ou `en_attente` (voir [Comment les états sont calculés](#comment-les-états-sont-calculés)) |
| `depuis` | entier ou `null` | début de l'état courant ; pour `hors_ligne`, l'instant du **premier** échec de la série. `null` tant que le service est `en_attente` |
| `verifie_a` | entier ou `null` | dernière vérification, réussie ou non ; `null` avant la première |
| `latence_ms` | entier ou `null` | latence de la dernière vérification ; `null` si le service n'est pas `en_ligne`, si la dernière vérification a échoué ou si la latence n'est pas publiée |
| `raison` | texte ou `null` | raison de la panne, seulement quand `etat` vaut `hors_ligne` (liste ci-dessous) |
| `disponibilite` | objet | disponibilité en %, voir ci-dessous |
| `jours` | liste | un bilan par jour de la période, du plus ancien à aujourd'hui (toujours `historique_jours` éléments) |

### `disponibilite`

Part des vérifications réussies sur la fenêtre, en %, arrondie au centième. `null` si aucune vérification n'a eu lieu sur la fenêtre.

| Champ | Fenêtre |
|---|---|
| `jour` | aujourd'hui (journée UTC en cours) |
| `7j` | les 7 derniers jours, aujourd'hui compris |
| `30j` | les 30 derniers jours, aujourd'hui compris |
| `periode` | toute la période (`historique_jours`) |

`7j` et `30j` commencent par un chiffre : en JavaScript, lisez-les avec `disponibilite["7j"]`.

### Jour (`jours[]`)

| Champ | Type | Description |
|---|---|---|
| `date` | texte | `AAAA-MM-JJ`, journée UTC |
| `verifications` | entier | vérifications faites ce jour-là (0 si le service n'était pas suivi) |
| `reussies` | entier | dont réussies |
| `disponibilite` | nombre ou `null` | `reussies / verifications` en % ; `null` sans vérification |
| `latence_moy_ms` | entier ou `null` | latence moyenne des vérifications réussies ; `null` sans réussite ou si la latence n'est pas publiée |
| `incidents` | entier | incidents **commencés** ce jour-là |

### Incident (`incidents[]`)

| Champ | Type | Description |
|---|---|---|
| `id` | entier | identifiant unique et croissant de l'incident |
| `service` | texte | `id` du service concerné (`h12`, `s3`…) |
| `nom` | texte | nom public du service au moment de l'incident |
| `debut` | entier | premier échec de la série |
| `fin` | entier ou `null` | retour du service ; `null` tant qu'il est en cours |
| `duree_s` | entier | `fin - debut`, ou `genere_a - debut` s'il est en cours |
| `en_cours` | booléen | `true` tant que le service n'est pas revenu |
| `raison` | texte | raison du deuxième échec, celui qui a ouvert l'incident |

La liste contient les incidents commencés pendant la période et **tous** les incidents encore en cours, même plus anciens ; triés du plus récent au plus ancien, 100 au plus. Les incidents terminés depuis plus de `historique_jours` jours sont effacés de la base.

### Raisons d'échec

Les raisons sont des textes fixes, jamais un message d'erreur brut :

| Raison | Vérifications | Sens |
|---|---|---|
| `délai dépassé` | toutes | pas de réponse dans le délai (5 s pour un hôte, délai de la sonde sinon) |
| `connexion refusée` | hôte, tcp | le port est fermé |
| `connexion coupée` | hôte, tcp | la connexion a été interrompue |
| `injoignable` | hôte, tcp | autre erreur réseau (pas de route, nom introuvable…) |
| `SSH ne répond pas` | hôte | le port répond, mais sans bannière `SSH-…` |
| `connexion impossible` | http, https | connexion ou TLS impossible |
| `HTTP <code>` | http, https | code inattendu, par exemple `HTTP 502` (sans code attendu, tout 2xx ou 3xx convient) |
| `mot-clé absent` | http, https | le mot-clé demandé n'est pas dans la réponse |
| `trop de redirections` | http, https | boucle de redirections |
| `réponse invalide` | http, https | autre erreur HTTP |
| `pas de réponse au ping` | ping | aucune réponse ICMP |
| `ping indisponible sur ce poste` | ping | la commande `ping` manque sur le serveur RackLine |

Comparez-les telles quelles pour les afficher, mais ne fondez pas de logique d'alerte sur leur texte exact : de nouvelles raisons peuvent s'ajouter.

## `GET /api/services/{id}`

Un seul service, sous la même forme qu'un élément de `groupes[].services` (historique `jours` compris). Pratique pour un bot qui ne suit qu'un service, ou pour une commande `/statut nom`.

```bash
curl -s https://status.zerbaib.fr/api/services/s3
```

```json
{
  "id": "s3",
  "nom": "Site principal",
  "groupe": "Services web",
  "type": "https",
  "etat": "en_ligne",
  "depuis": 1797200000,
  "verifie_a": 1797634800,
  "latence_ms": 84,
  "raison": null,
  "disponibilite": { "jour": 100.0, "7j": 100.0, "30j": 99.98, "periode": 99.99 },
  "jours": [ … ]
}
```

Un identifiant inconnu (service jamais publié, retiré de la page ou supprimé) répond `404` avec `{"erreur": "service inconnu"}`.

## `GET /api/incidents.json`

Seulement la liste `incidents` du rapport, sans le reste : la réponse la plus légère pour suivre les pannes.

```bash
curl -s https://status.zerbaib.fr/api/incidents.json
```

```json
[
  { "id": 5, "service": "s3", "nom": "Site principal", "debut": 1797640000, "fin": null, "duree_s": 120, "en_cours": true, "raison": "HTTP 502" },
  { "id": 4, "service": "h12", "nom": "Proxmox 2", "debut": 1797633660, "fin": 1797635100, "duree_s": 1440, "en_cours": false, "raison": "délai dépassé" }
]
```

## `GET /sante`

Répond `200` avec le texte `ok` tant que le processus tourne, même avant le premier relevé et même si la base est injoignable. À utiliser pour vérifier que le service est vivant (par exemple depuis le bot ou une sonde externe), pas l'état des machines.

## Comment les états sont calculés

À chaque tour (toutes les `intervalle_s` secondes), le service relit sa configuration dans la base, lance toutes les vérifications en parallèle, les compte dans l'historique du jour puis recalcule le rapport. L'API sert toujours le dernier rapport calculé.

**Ce qui est vérifié**

- Hôte publié : connexion TCP au port SSH de la fiche et lecture de la bannière `SSH-…`, délai de 5 s (à travers le tunnel WireGuard s'il est activé). La latence est le temps jusqu'à la bannière.
- Sonde `https` / `http` : requête `GET`, code attendu (sinon tout 2xx ou 3xx) et mot-clé facultatif. La latence est le temps jusqu'aux en-têtes de la réponse.
- Sonde `tcp` : connexion à `hôte:port`. La latence est le temps de connexion.
- Sonde `ping` : un ping par la commande système. La latence est celle annoncée par `ping`.

**Passage d'un état à l'autre**

| Situation | État |
|---|---|
| service jamais vérifié (démarrage, nouveau service) | `en_attente` |
| premier échec juste après le démarrage | reste `en_attente` |
| un seul échec alors qu'il était `en_ligne` | reste `en_ligne` (sa `latence_ms` passe à `null`) |
| **deux échecs de suite** | `hors_ligne` ; un incident s'ouvre, daté du premier échec |
| une réussite, quel que soit l'état | `en_ligne` ; l'incident ouvert se ferme |

Une panne est donc signalée au bout de deux tours au plus (environ deux minutes avec l'intervalle par défaut), et un échec isolé ne crée ni changement d'état ni incident (il compte quand même dans la disponibilité).

**Redémarrage du service** : les incidents restés ouverts sont repris. Le service concerné repart `hors_ligne` avec son incident d'origine, jusqu'à sa première vérification réussie. Les incidents des services qui ne sont plus publiés sont refermés. Attention : un service retiré de la page *pendant* une panne garde son incident `en_cours` dans la liste jusqu'au prochain redémarrage du service.

**Base injoignable** : le service continue et l'API sert le dernier rapport réussi. `genere_a` cesse alors d'avancer : un rapport plus vieux que deux ou trois `intervalle_s` veut dire que les données ne sont plus à jour.

**Configuration** : relue à chaque tour. Un service publié, retiré ou renommé apparaît, disparaît ou change de nom au tour suivant, sans redémarrage. Son `id` ne change jamais.

## Écrire un bot d'alertes

Deux façons de détecter les pannes, au choix :

1. **Par les états** : garder le dernier `etat` de chaque service (clé `id`) et prévenir quand il passe à `hors_ligne` (panne) ou revient de `hors_ligne` à `en_ligne` (retour). Ignorez `en_attente`, qui ne veut dire ni l'un ni l'autre.
2. **Par les incidents** : garder les `id` des incidents déjà annoncés. Un nouvel incident `en_cours` est une panne ; un incident connu qui passe à `en_cours: false` est un retour, avec sa `duree_s`.

La seconde méthode survit mieux aux redémarrages du bot : les incidents ont un identifiant stable et portent la date exacte de la panne.

Conseils :

- Interrogez au rythme de `intervalle_s` (60 s par défaut), pas plus vite.
- Au tout premier appel, enregistrez l'état sans alerter, sinon toutes les pannes en cours seraient annoncées à chaque démarrage du bot.
- Traitez `503` (premier relevé) comme « rien de nouveau » ; une erreur réseau répétée, ou un `genere_a` trop ancien, comme une panne de la page de statut elle-même.
- Utilisez `nom` et `raison` pour le message, `debut` pour l'heure (convertie dans votre fuseau : l'API est en UTC).

Exemple en Python (avec `requests`), sur le principe des incidents :

```python
import time
import requests

URL = "https://status.zerbaib.fr/api/incidents.json"

def alerter(message: str) -> None:
    print(message)  # à remplacer par l'envoi sur Discord

connus: dict[int, bool] = {}  # id de l'incident -> en_cours
premier = True

while True:
    try:
        r = requests.get(URL, timeout=10)
        if r.status_code == 200:
            for inc in r.json():
                avant = connus.get(inc["id"])
                if not premier:
                    if avant is None and inc["en_cours"]:
                        alerter(f"🔴 {inc['nom']} hors ligne : {inc['raison']}")
                    elif avant and not inc["en_cours"]:
                        minutes = inc["duree_s"] // 60
                        alerter(f"🟢 {inc['nom']} de retour après {minutes} min")
                connus[inc["id"]] = inc["en_cours"]
            premier = False
    except requests.RequestException as e:
        print(f"page de statut injoignable : {e}")
    time.sleep(60)
```

Exemple en JavaScript (Node 18+, `fetch` intégré), sur le principe des états :

```js
const URL = "https://status.zerbaib.fr/api/statut.json";
const etats = new Map(); // id -> etat

async function tour() {
  const r = await fetch(URL);
  if (r.status !== 200) return; // 503 : premier relevé en cours
  const rapport = await r.json();
  for (const groupe of rapport.groupes) {
    for (const s of groupe.services) {
      const avant = etats.get(s.id);
      if (avant === "en_ligne" && s.etat === "hors_ligne") {
        console.log(`🔴 ${s.nom} hors ligne : ${s.raison}`);
      } else if (avant === "hors_ligne" && s.etat === "en_ligne") {
        console.log(`🟢 ${s.nom} de retour`);
      }
      if (s.etat !== "en_attente") etats.set(s.id, s.etat);
    }
  }
}

setInterval(() => tour().catch(console.error), 60_000);
tour().catch(console.error);
```

## Stabilité

Les routes et les clés décrites ici sont stables : une version future peut **ajouter** des champs ou de nouvelles valeurs (un nouveau `type`, une nouvelle `raison`), mais ne renomme ni ne retire les existants sans que le [CHANGELOG](../CHANGELOG.md) le signale. Un client doit donc ignorer les champs qu'il ne connaît pas.
