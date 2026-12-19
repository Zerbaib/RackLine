//! Le rapport publié : servi tel quel par `/api/statut.json` et lu par la
//! page. Les clés sont en français et stables : un bot (Discord…) peut
//! s'en servir pour ses alertes.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::moteur::{Live, Service, State};
use super::{DayStat, Incident, Settings, day_date, day_of};

/// Rapport complet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// Version de RackLine qui sert la page.
    pub version: String,
    pub titre: String,
    pub sous_titre: String,
    /// Instant du rapport (secondes Unix).
    pub genere_a: i64,
    pub intervalle_s: u32,
    pub historique_jours: u32,
    pub latence_publiee: bool,
    /// Incidents montrés par la page (la liste `incidents` en a plus).
    pub incidents_affiches: u32,
    pub global: Global,
    pub groupes: Vec<Group>,
    /// Incidents de la période, du plus récent au plus ancien (100 au plus).
    pub incidents: Vec<IncidentOut>,
}

/// État d'ensemble.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Global {
    /// `operationnel`, `degrade`, `panne` ou `inconnu`.
    pub etat: String,
    pub en_ligne: usize,
    pub hors_ligne: usize,
    pub en_attente: usize,
    pub total: usize,
}

/// Groupe public de services.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub nom: String,
    pub services: Vec<ServiceOut>,
}

/// Un service et son historique.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceOut {
    /// `h<n>` pour un hôte, `s<n>` pour une sonde web.
    pub id: String,
    pub nom: String,
    pub groupe: String,
    /// `proxmox`, `linux`, `https`, `tcp 587`, `ping`…
    #[serde(rename = "type")]
    pub kind: String,
    pub etat: State,
    /// Début de l'état courant (secondes Unix).
    pub depuis: Option<i64>,
    /// Dernière vérification (secondes Unix).
    pub verifie_a: Option<i64>,
    pub latence_ms: Option<u32>,
    /// Raison de l'échec quand le service est hors ligne.
    pub raison: Option<String>,
    pub disponibilite: Uptime,
    /// Un élément par jour de la période, du plus ancien à aujourd'hui.
    pub jours: Vec<DayOut>,
}

/// Disponibilité en pourcentage (sans valeur : aucune vérification).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Uptime {
    pub jour: Option<f64>,
    #[serde(rename = "7j")]
    pub sept_jours: Option<f64>,
    #[serde(rename = "30j")]
    pub trente_jours: Option<f64>,
    pub periode: Option<f64>,
}

/// Bilan d'une journée (UTC).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayOut {
    pub date: String,
    pub verifications: u32,
    pub reussies: u32,
    pub disponibilite: Option<f64>,
    pub latence_moy_ms: Option<u32>,
    /// Incidents commencés ce jour-là.
    pub incidents: u32,
}

/// Incident publié.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentOut {
    pub id: i64,
    pub service: String,
    pub nom: String,
    pub debut: i64,
    pub fin: Option<i64>,
    pub duree_s: i64,
    pub en_cours: bool,
    pub raison: String,
}

impl Report {
    /// Un service par identifiant.
    pub fn service(&self, id: &str) -> Option<&ServiceOut> {
        self.groupes
            .iter()
            .flat_map(|g| &g.services)
            .find(|s| s.id == id)
    }
}

/// Pourcentage arrondi au centième.
pub fn percent(ok: u64, checks: u64) -> Option<f64> {
    (checks > 0).then(|| (ok as f64 * 10_000.0 / checks as f64).round() / 100.0)
}

/// Groupe affiché quand le groupe public est vide.
pub const DEFAULT_GROUP: &str = "Services";

/// Construit le rapport.
pub fn build(
    settings: &Settings,
    services: &[Service],
    live: &HashMap<String, Live>,
    days: &[DayStat],
    incidents: &[Incident],
    now: i64,
) -> Report {
    let today = day_of(now);
    let period = settings.history_days.max(1) as i64;
    let first = today - period + 1;
    let mut by_service: HashMap<&str, HashMap<i64, &DayStat>> = HashMap::new();
    for d in days {
        by_service
            .entry(d.service.as_str())
            .or_default()
            .insert(d.day, d);
    }
    let mut incident_days: HashMap<(&str, i64), u32> = HashMap::new();
    for i in incidents {
        *incident_days
            .entry((i.service.as_str(), day_of(i.started_at)))
            .or_default() += 1;
    }

    let mut groupes: Vec<Group> = Vec::new();
    let mut global = Global {
        etat: String::new(),
        en_ligne: 0,
        hors_ligne: 0,
        en_attente: 0,
        total: services.len(),
    };
    for s in services {
        let l = live.get(&s.key).cloned().unwrap_or_default();
        match l.state {
            State::EnLigne => global.en_ligne += 1,
            State::HorsLigne => global.hors_ligne += 1,
            State::EnAttente => global.en_attente += 1,
        }
        let stats = by_service.get(s.key.as_str());
        let window = |from: i64| {
            let (mut ok, mut n) = (0u64, 0u64);
            if let Some(m) = stats {
                for (d, st) in m {
                    if *d >= from && *d <= today {
                        ok += st.ok as u64;
                        n += st.checks as u64;
                    }
                }
            }
            percent(ok, n)
        };
        let jours = (first..=today)
            .map(|d| {
                let st = stats.and_then(|m| m.get(&d));
                let (checks, ok, lat) = st.map_or((0, 0, 0), |s| (s.checks, s.ok, s.latency_ms));
                DayOut {
                    date: day_date(d),
                    verifications: checks,
                    reussies: ok,
                    disponibilite: percent(ok as u64, checks as u64),
                    latence_moy_ms: (settings.show_latency && ok > 0)
                        .then(|| (lat / ok as u64) as u32),
                    incidents: incident_days
                        .get(&(s.key.as_str(), d))
                        .copied()
                        .unwrap_or(0),
                }
            })
            .collect();
        let out = ServiceOut {
            id: s.key.clone(),
            nom: s.name.clone(),
            groupe: group_name(&s.group),
            kind: s.label.clone(),
            etat: l.state,
            depuis: l.since,
            verifie_a: l.checked_at,
            latence_ms: if settings.show_latency && l.state == State::EnLigne {
                l.latency_ms
            } else {
                None
            },
            raison: (l.state == State::HorsLigne).then_some(l.reason).flatten(),
            disponibilite: Uptime {
                jour: window(today),
                sept_jours: window(today - 6),
                trente_jours: window(today - 29),
                periode: window(first),
            },
            jours,
        };
        match groupes.iter_mut().find(|g| g.nom == out.groupe) {
            Some(g) => g.services.push(out),
            None => groupes.push(Group {
                nom: out.groupe.clone(),
                services: vec![out],
            }),
        }
    }
    global.etat = if global.total == 0 || global.en_attente == global.total {
        "inconnu"
    } else if global.hors_ligne == 0 {
        "operationnel"
    } else if global.en_ligne == 0 {
        "panne"
    } else {
        "degrade"
    }
    .into();

    let incidents = incidents
        .iter()
        .take(100)
        .map(|i| IncidentOut {
            id: i.id,
            service: i.service.clone(),
            nom: i.name.clone(),
            debut: i.started_at,
            fin: i.ended_at,
            duree_s: i.ended_at.unwrap_or(now) - i.started_at,
            en_cours: i.ended_at.is_none(),
            raison: i.reason.clone(),
        })
        .collect();

    Report {
        version: crate::VERSION.into(),
        titre: settings.title.clone(),
        sous_titre: settings.subtitle.clone(),
        genere_a: now,
        intervalle_s: settings.interval_s,
        historique_jours: settings.history_days,
        latence_publiee: settings.show_latency,
        incidents_affiches: settings.incidents,
        global,
        groupes,
        incidents,
    }
}

fn group_name(g: &str) -> String {
    if g.trim().is_empty() {
        DEFAULT_GROUP.into()
    } else {
        g.trim().into()
    }
}
