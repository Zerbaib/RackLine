//! Boucle de relevés de la page de statut.
//!
//! À chaque tour, le moteur relit la configuration dans la base (hôtes
//! publics, sondes, réglages : modifiables depuis la TUI ou la GUI sans
//! redémarrer le service), lance toutes les vérifications en parallèle,
//! compte chaque résultat dans le bilan du jour et ouvre ou referme les
//! incidents.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::rapport::{self, Report};
use super::sonde::{self, Check, Outcome};
use super::{DAY, FAILS_BEFORE_DOWN, ProbeKind, Settings, day_of, host_service, split_host_port};
use crate::Result;
use crate::db::Db;
use crate::model::Id;
use crate::workspace::Workspace;

/// Délai d'une vérification d'hôte.
pub const HOST_TIMEOUT: Duration = Duration::from_secs(5);
/// Vérifications simultanées au plus.
const MAX_IN_FLIGHT: usize = 32;

/// Service publié.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// `h<id>` ou `s<id>`.
    pub key: String,
    pub name: String,
    pub group: String,
    /// Étiquette publique du type.
    pub label: String,
    pub check: Check,
}

/// État d'un service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    EnLigne,
    HorsLigne,
    /// Pas encore vérifié, ou un seul échec depuis le démarrage.
    #[default]
    EnAttente,
}

/// Suivi en direct d'un service.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Live {
    pub state: State,
    pub since: Option<i64>,
    pub checked_at: Option<i64>,
    pub latency_ms: Option<u32>,
    pub reason: Option<String>,
    /// Échecs de suite.
    pub fails: u32,
    /// Premier échec de la série en cours.
    pub first_fail: Option<i64>,
    /// Incident ouvert pour ce service.
    pub incident: Option<Id>,
}

/// Changement d'état à journaliser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    /// Hors ligne depuis `since`.
    Down { since: i64, reason: String },
    /// De retour.
    Up,
}

/// Le moteur.
pub struct Engine {
    pub settings: Settings,
    pub services: Vec<Service>,
    pub live: HashMap<String, Live>,
    client: reqwest::Client,
    last_purge: i64,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self {
            settings: Settings::default(),
            services: Vec::new(),
            live: HashMap::new(),
            client: sonde::client(),
            last_purge: 0,
        }
    }

    /// Relit réglages, hôtes publics et sondes.
    pub async fn load(&mut self, ws: &Workspace) -> Result<()> {
        let settings = ws.db.status_settings().await?;
        let public = ws.db.public_hosts().await?;
        let probes = ws.db.probes().await?;
        let hosts = ws.hosts().await?;
        let mut services = Vec::new();
        for p in &public {
            let Some(h) = hosts.iter().find(|h| h.id == p.host_id) else {
                continue;
            };
            let (host, port) = ws.reach(h).await?;
            services.push(Service {
                key: host_service(h.id),
                name: p.public_name.clone(),
                group: p.public_group.clone(),
                label: h.kind.as_str().into(),
                check: Check::Ssh {
                    host,
                    port,
                    timeout: HOST_TIMEOUT,
                },
            });
        }
        for p in &probes {
            let timeout = Duration::from_secs(p.timeout_s.max(1) as u64);
            let check = match p.kind {
                ProbeKind::Http | ProbeKind::Https => Check::Http {
                    url: p.target.clone(),
                    expect: p.expect_code,
                    keyword: p.keyword.clone(),
                    timeout,
                },
                ProbeKind::Tcp => {
                    let Ok((host, port)) = split_host_port(&p.target) else {
                        continue;
                    };
                    Check::Tcp {
                        host,
                        port,
                        timeout,
                    }
                }
                ProbeKind::Ping => Check::Ping {
                    host: p.target.clone(),
                    timeout,
                },
            };
            services.push(Service {
                key: p.service(),
                name: p.name.clone(),
                group: p.public_group.clone(),
                label: p.label(),
                check,
            });
        }
        self.set_services(settings, services);
        Ok(())
    }

    /// Remplace la configuration ; garde le suivi des services restants.
    pub fn set_services(&mut self, settings: Settings, services: Vec<Service>) {
        self.live
            .retain(|k, _| services.iter().any(|s| &s.key == k));
        for s in &services {
            self.live.entry(s.key.clone()).or_default();
        }
        self.settings = settings;
        self.services = services;
    }

    /// Reprend les incidents restés ouverts (service arrêté en panne) :
    /// ceux d'un service toujours publié restent ouverts jusqu'à son
    /// retour, les autres sont refermés.
    pub async fn resume(&mut self, db: &Db, now: i64) -> Result<()> {
        for inc in db.open_incidents().await? {
            match self.live.get_mut(&inc.service) {
                Some(l) if l.incident.is_none() => {
                    l.state = State::HorsLigne;
                    l.since = Some(inc.started_at);
                    l.fails = FAILS_BEFORE_DOWN;
                    l.first_fail = Some(inc.started_at);
                    l.reason = Some(inc.reason.clone());
                    l.incident = Some(inc.id);
                }
                _ => db.close_incident(inc.id, now).await?,
            }
        }
        Ok(())
    }

    /// Lance toutes les vérifications en parallèle.
    pub async fn check_all(&self) -> Vec<(String, Outcome)> {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT));
        let mut set = tokio::task::JoinSet::new();
        for s in &self.services {
            let (key, check, client, sem) = (
                s.key.clone(),
                s.check.clone(),
                self.client.clone(),
                sem.clone(),
            );
            set.spawn(async move {
                let _permit = sem.acquire_owned().await;
                (key, sonde::run(&check, &client).await)
            });
        }
        let mut out = Vec::new();
        while let Some(r) = set.join_next().await {
            if let Ok(r) = r {
                out.push(r);
            }
        }
        out
    }

    /// Range un résultat ; rend le changement d'état éventuel.
    pub fn apply(&mut self, key: &str, o: &Outcome, now: i64) -> Option<Transition> {
        let l = self.live.get_mut(key)?;
        l.checked_at = Some(now);
        if o.ok {
            l.latency_ms = o.latency_ms;
            l.fails = 0;
            l.first_fail = None;
            l.reason = None;
            let was = l.state;
            if was != State::EnLigne {
                l.state = State::EnLigne;
                l.since = Some(now);
            }
            return (was == State::HorsLigne).then_some(Transition::Up);
        }
        l.latency_ms = None;
        l.fails += 1;
        let first = *l.first_fail.get_or_insert(now);
        l.reason = o.reason.clone();
        if l.fails >= FAILS_BEFORE_DOWN && l.state != State::HorsLigne {
            l.state = State::HorsLigne;
            l.since = Some(first);
            return Some(Transition::Down {
                since: first,
                reason: o.reason.clone().unwrap_or_else(|| "injoignable".into()),
            });
        }
        None
    }

    /// Range les résultats d'un tour : bilans du jour, incidents, purge
    /// de l'historique (une fois par heure). Rend les changements d'état,
    /// avec le nom public du service.
    pub async fn record(
        &mut self,
        db: &Db,
        results: &[(String, Outcome)],
        now: i64,
    ) -> Result<Vec<(String, Transition)>> {
        let mut changes = Vec::new();
        for (key, o) in results {
            db.record_check(key, day_of(now), o.ok, o.latency_ms)
                .await?;
            let name = self
                .services
                .iter()
                .find(|s| &s.key == key)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            let change = self.apply(key, o, now);
            match &change {
                Some(Transition::Down { since, reason }) => {
                    let id = db.open_incident(key, &name, *since, reason).await?;
                    if let Some(l) = self.live.get_mut(key) {
                        l.incident = Some(id);
                    }
                }
                Some(Transition::Up) => {
                    if let Some(id) = self.live.get_mut(key).and_then(|l| l.incident.take()) {
                        db.close_incident(id, now).await?;
                    }
                }
                None => {}
            }
            if let Some(c) = change {
                changes.push((name, c));
            }
        }
        if now - self.last_purge >= 3600 {
            let days = self.settings.history_days.max(1) as i64;
            db.purge_status(day_of(now) - days + 1, now - days * DAY)
                .await?;
            self.last_purge = now;
        }
        Ok(changes)
    }

    /// Un tour complet : vérifications puis enregistrement.
    pub async fn round(&mut self, db: &Db, now: i64) -> Result<Vec<(String, Transition)>> {
        let results = self.check_all().await;
        self.record(db, &results, now).await
    }

    /// Rapport à publier.
    pub async fn report(&self, db: &Db, now: i64) -> Result<Report> {
        let days = self.settings.history_days.max(1) as i64;
        let stats = db.status_days(day_of(now) - days + 1).await?;
        let incidents = db.incidents(now - days * DAY, 100).await?;
        Ok(rapport::build(
            &self.settings,
            &self.services,
            &self.live,
            &stats,
            &incidents,
            now,
        ))
    }
}
