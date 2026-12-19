//! Page de statut publique (`rl status --serve`).
//!
//! Remplace un Uptime Kuma : les hôtes rendus publics (connexion TCP sur
//! leur port SSH) et des sondes web (HTTP, HTTPS, TCP, ping) sont vérifiés
//! à intervalle régulier. Chaque vérification est comptée par jour dans la
//! base (disponibilité, latence) ; un service qui échoue deux fois de suite
//! ouvre un incident, refermé à son retour.
//!
//! Rien d'interne n'est publié : ni adresse, ni nom d'hôte, ni message
//! d'erreur brut. Seuls le nom public, le groupe public et une raison
//! générique (« délai dépassé », « HTTP 502 »…) sortent.
//!
//! - [`sonde`] : les vérifications elles-mêmes ;
//! - [`moteur`] : la boucle de relevés, les incidents ;
//! - [`rapport`] : le document JSON servi par l'API et lu par la page.

pub mod moteur;
pub mod rapport;
pub mod sonde;

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::model::Id;
use crate::{Error, Result};

/// Échecs de suite avant de déclarer un service hors ligne.
pub const FAILS_BEFORE_DOWN: u32 = 2;
/// Bornes de l'intervalle de relevé (secondes).
pub const MIN_INTERVAL: u32 = 10;
pub const MAX_INTERVAL: u32 = 3600;
/// Bornes de l'historique (jours).
pub const MAX_HISTORY: u32 = 365;
/// Durée d'une journée.
pub const DAY: i64 = 86_400;

/// Réglages de la page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub title: String,
    pub subtitle: String,
    /// Intervalle entre deux relevés, en secondes.
    pub interval_s: u32,
    /// Jours d'historique gardés et affichés.
    pub history_days: u32,
    /// Incidents affichés sur la page.
    pub incidents: u32,
    /// Latence publiée ou non.
    pub show_latency: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            title: "Statut".into(),
            subtitle: String::new(),
            interval_s: 60,
            history_days: 90,
            incidents: 10,
            show_latency: true,
        }
    }
}

impl Settings {
    /// Vérifie les bornes.
    pub fn validate(&self) -> Result<()> {
        if self.title.trim().is_empty() {
            return Err(Error::Invalid("titre de la page vide".into()));
        }
        if !(MIN_INTERVAL..=MAX_INTERVAL).contains(&self.interval_s) {
            return Err(Error::Invalid(format!(
                "intervalle entre {MIN_INTERVAL} et {MAX_INTERVAL} s"
            )));
        }
        if !(1..=MAX_HISTORY).contains(&self.history_days) {
            return Err(Error::Invalid(format!(
                "historique entre 1 et {MAX_HISTORY} jours"
            )));
        }
        if self.incidents > 100 {
            return Err(Error::Invalid("100 incidents affichés au plus".into()));
        }
        Ok(())
    }
}

/// Hôte publié sur la page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicHost {
    pub host_id: Id,
    pub public_name: String,
    pub public_group: String,
}

/// Type de sonde web.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProbeKind {
    Http,
    Https,
    Tcp,
    Ping,
}

impl ProbeKind {
    pub const ALL: [ProbeKind; 4] = [
        ProbeKind::Https,
        ProbeKind::Http,
        ProbeKind::Tcp,
        ProbeKind::Ping,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProbeKind::Http => "http",
            ProbeKind::Https => "https",
            ProbeKind::Tcp => "tcp",
            ProbeKind::Ping => "ping",
        }
    }
}

impl fmt::Display for ProbeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProbeKind {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        ProbeKind::ALL
            .into_iter()
            .find(|k| k.as_str().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| Error::Invalid(format!("type de sonde inconnu : {s}")))
    }
}

/// Sonde web enregistrée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    pub id: Id,
    pub name: String,
    pub public_group: String,
    pub kind: ProbeKind,
    /// URL (http, https), `hôte:port` (tcp) ou hôte (ping).
    pub target: String,
    /// Code HTTP attendu ; sans valeur, tout code 2xx ou 3xx convient.
    pub expect_code: Option<u16>,
    /// Texte qui doit figurer dans la réponse HTTP (vide : aucun).
    pub keyword: String,
    pub timeout_s: u32,
    pub position: i32,
}

/// Sonde à créer ou à modifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewProbe {
    pub name: String,
    pub public_group: String,
    pub kind: ProbeKind,
    pub target: String,
    pub expect_code: Option<u16>,
    pub keyword: String,
    pub timeout_s: u32,
}

impl Default for NewProbe {
    fn default() -> Self {
        Self {
            name: String::new(),
            public_group: String::new(),
            kind: ProbeKind::Https,
            target: String::new(),
            expect_code: None,
            keyword: String::new(),
            timeout_s: 10,
        }
    }
}

impl NewProbe {
    /// Vérifie la sonde : nom, cible cohérente avec le type, délai.
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::Invalid("nom public vide".into()));
        }
        if !(1..=60).contains(&self.timeout_s) {
            return Err(Error::Invalid("délai entre 1 et 60 s".into()));
        }
        let t = self.target.trim();
        match self.kind {
            ProbeKind::Http | ProbeKind::Https => {
                let scheme = format!("{}://", self.kind);
                let rest = t.strip_prefix(&scheme).ok_or_else(|| {
                    Error::Invalid(format!("la cible doit commencer par {scheme}"))
                })?;
                if rest.is_empty() || rest.starts_with('/') {
                    return Err(Error::Invalid("URL sans hôte".into()));
                }
            }
            ProbeKind::Tcp => {
                split_host_port(t)?;
            }
            ProbeKind::Ping => {
                if t.is_empty() || t.contains(char::is_whitespace) || t.starts_with('-') {
                    return Err(Error::Invalid("hôte à pinger invalide".into()));
                }
            }
        }
        if let Some(c) = self.expect_code
            && !(100..=599).contains(&c)
        {
            return Err(Error::Invalid(format!("code HTTP invalide : {c}")));
        }
        Ok(())
    }

    /// Étiquette publique du type (`https`, `tcp 587`, `ping`).
    pub fn label(&self) -> String {
        kind_label(self.kind, &self.target)
    }
}

impl Probe {
    pub fn label(&self) -> String {
        kind_label(self.kind, &self.target)
    }

    /// Clé de service (`s<id>`).
    pub fn service(&self) -> String {
        format!("s{}", self.id)
    }
}

fn kind_label(kind: ProbeKind, target: &str) -> String {
    match kind {
        ProbeKind::Tcp => match split_host_port(target) {
            Ok((_, p)) => format!("tcp {p}"),
            Err(_) => "tcp".into(),
        },
        k => k.as_str().into(),
    }
}

/// Découpe `hôte:port` (IPv6 entre crochets : `[::1]:22`).
pub fn split_host_port(s: &str) -> Result<(String, u16)> {
    let err = || Error::Invalid(format!("cible TCP attendue sous la forme hôte:port : {s}"));
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (h, p) = rest.split_once("]:").ok_or_else(err)?;
        (h, p)
    } else {
        s.rsplit_once(':').ok_or_else(err)?
    };
    let port: u16 = port.parse().map_err(|_| err())?;
    if host.is_empty() || port == 0 || host.contains(char::is_whitespace) {
        return Err(err());
    }
    Ok((host.to_owned(), port))
}

/// Clé de service d'un hôte (`h<id>`).
pub fn host_service(id: Id) -> String {
    format!("h{id}")
}

/// Bilan d'un service sur une journée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayStat {
    pub service: String,
    /// Jours depuis le 1er janvier 1970 (UTC).
    pub day: i64,
    pub checks: u32,
    pub ok: u32,
    /// Somme des latences des vérifications réussies (ms).
    pub latency_ms: u64,
}

/// Incident : un service hors ligne.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incident {
    pub id: Id,
    pub service: String,
    /// Nom public au moment de l'incident.
    pub name: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    /// Raison générique, publiable.
    pub reason: String,
}

/// Jour (depuis l'époque Unix) d'un instant.
pub fn day_of(ts: i64) -> i64 {
    ts.div_euclid(DAY)
}

/// Date `AAAA-MM-JJ` d'un jour.
pub fn day_date(day: i64) -> String {
    chrono::DateTime::from_timestamp(day * DAY, 0)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
