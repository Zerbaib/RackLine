//! Mode hors ligne : cache local de la base et suivi de la liaison.
//!
//! Tant que MariaDB répond, Rackline garde une copie de ce qu'il lit
//! (catégories, hôtes, identifiants, clés SSH, empreintes, méta du coffre).
//! La copie est chiffrée avec la clé du coffre local et écrite à côté de la
//! configuration ; les secrets y restent en plus chiffrés avec la clé de la
//! base, comme dans MariaDB.
//!
//! Si la base tombe, la copie sert pendant [`CACHE_TTL`] après le dernier
//! contact réussi : liste des hôtes, connexions, SFTP et métriques marchent,
//! les modifications sont refusées. La liaison est retestée toutes les
//! [`RETRY_CACHED`], puis toutes les [`RETRY_EXPIRED`] une fois le cache
//! expiré. Chaque changement (chute, fin du cache, retour) est journalisé.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::model::{Category, Credential, Host, Id, Instance, KnownHost, Site, SshKey};
use crate::vault::{MasterKey, Sealed, VaultMeta};
use crate::{Error, Result};

/// Durée de validité du cache après le dernier contact avec la base.
pub const CACHE_TTL: i64 = 30 * 60;
/// Intervalle des essais tant que le cache est valide.
pub const RETRY_CACHED: i64 = 30;
/// Intervalle des essais une fois le cache expiré.
pub const RETRY_EXPIRED: i64 = 5 * 60;
/// Intervalle de rafraîchissement du cache quand la base répond.
pub const REFRESH_ONLINE: i64 = 60;

const AAD: &[u8] = b"rackline-cache-v1";

/// Heure actuelle en secondes Unix.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// Copie de la base.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Moment de la copie (secondes Unix).
    pub taken: i64,
    pub vault_meta: Option<VaultMeta>,
    pub categories: Vec<Category>,
    pub hosts: Vec<Host>,
    pub credentials: Vec<Credential>,
    pub ssh_keys: Vec<SshKey>,
    pub known_hosts: Vec<KnownHost>,
    #[serde(default)]
    pub sites: Vec<Site>,
    #[serde(default)]
    pub instances: Vec<Instance>,
}

impl Snapshot {
    /// Lit toute la base.
    pub async fn take(db: &Db) -> Result<Self> {
        let (vault_meta, categories, hosts, credentials, ssh_keys, known_hosts, sites, instances) =
            tokio::try_join!(
                db.vault_meta(),
                db.categories(),
                db.hosts(),
                db.credentials(),
                db.ssh_keys(),
                db.all_known_hosts(),
                db.sites(),
                db.instances(),
            )?;
        Ok(Self {
            taken: now(),
            vault_meta,
            categories,
            hosts,
            credentials,
            ssh_keys,
            known_hosts,
            sites,
            instances,
        })
    }

    /// Instances, vieillies du temps passé depuis la copie.
    pub fn instances_agees(&self) -> Vec<Instance> {
        let ecoule = (now() - self.taken).max(0);
        let mut v = self.instances.clone();
        for i in &mut v {
            i.age += ecoule;
        }
        v
    }

    /// Retient des instances lues à l'instant.
    pub fn noter_instances(&mut self, lues: &[Instance]) {
        let ecoule = (now() - self.taken).max(0);
        self.instances = lues.to_vec();
        for i in &mut self.instances {
            i.age -= ecoule;
        }
    }

    /// Fichier du cache, à côté de la configuration.
    pub fn path(config_path: &Path) -> PathBuf {
        config_path.with_file_name("cache.rlc")
    }

    /// Écrit le cache chiffré (remplacement atomique, droits 600).
    pub fn save(&self, path: &Path, key: &MasterKey) -> Result<()> {
        let json = zeroize::Zeroizing::new(
            serde_json::to_vec(self).map_err(|e| Error::Invalid(e.to_string()))?,
        );
        let sealed = key.seal(&json, AAD)?;
        let tmp = path.with_extension("rlc.tmp");
        let _ = std::fs::remove_file(&tmp);
        crate::backup::write_new(&tmp, sealed.to_hex().as_bytes())?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Relit le cache.
    pub fn load(path: &Path, key: &MasterKey) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let sealed = Sealed::from_hex(text.trim())?;
        let json = key.open(&sealed, AAD)?;
        serde_json::from_slice(&json).map_err(|e| Error::Invalid(format!("cache illisible : {e}")))
    }

    pub fn host(&self, id: Id) -> Result<Host> {
        self.hosts
            .iter()
            .find(|h| h.id == id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("hôte {id}")))
    }

    pub fn category(&self, id: Id) -> Result<Category> {
        self.categories
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("catégorie {id}")))
    }

    pub fn credential(&self, id: Id) -> Result<Credential> {
        self.credentials
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("identifiant {id}")))
    }

    pub fn ssh_key(&self, id: Id) -> Result<SshKey> {
        self.ssh_keys
            .iter()
            .find(|k| k.id == id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("clé SSH {id}")))
    }

    pub fn known_hosts(&self, host_id: Id) -> Vec<KnownHost> {
        self.known_hosts
            .iter()
            .filter(|k| k.host_id == host_id)
            .cloned()
            .collect()
    }

    /// Enregistre une empreinte apprise hors ligne (elle ne part pas en
    /// base, mais sert jusqu'au retour de celle-ci).
    pub fn trust(&mut self, host_id: Id, key_type: &str, fingerprint: &str) {
        self.known_hosts
            .retain(|k| !(k.host_id == host_id && k.key_type == key_type));
        self.known_hosts.push(KnownHost {
            host_id,
            key_type: key_type.to_owned(),
            fingerprint: fingerprint.to_owned(),
        });
    }
}

/// Nature d'un événement de la liaison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EventKind {
    /// La base ne répond plus : passage sur le cache.
    Down,
    /// Le cache a expiré.
    Expired,
    /// La base répond de nouveau.
    Back,
}

/// Événement de la liaison, pour les alertes et le journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkEvent {
    /// Secondes Unix.
    pub at: i64,
    pub kind: EventKind,
    pub message: String,
}

/// État de la liaison avec la base.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum LinkState {
    Online,
    /// Hors ligne, cache valide jusqu'à `until`.
    Cached {
        since: i64,
        until: i64,
    },
    /// Hors ligne, cache expiré.
    Expired {
        since: i64,
    },
}

impl LinkState {
    pub fn is_online(self) -> bool {
        self == Self::Online
    }
}

/// Heure locale « HH:MM » d'un instant Unix.
pub fn clock(ts: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|d| d.format("%H:%M").to_string())
        .unwrap_or_else(|| "--:--".into())
}

/// Durée lisible : « 45 s », « 4 min », « 1 h 05 ».
pub fn duration(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else {
        format!("{} h {:02}", s / 3600, (s % 3600) / 60)
    }
}

/// Suivi de la liaison : machine à états pure (le temps est passé en
/// paramètre), testable sans base.
#[derive(Debug, Clone)]
pub struct Link {
    /// Dernier contact réussi avec la base.
    last_ok: i64,
    /// Début de la panne en cours.
    down_since: Option<i64>,
    last_probe: i64,
    expired_told: bool,
    journal: Vec<LinkEvent>,
    /// Alertes pas encore montrées.
    alerts: Vec<LinkEvent>,
}

/// Événements gardés dans le journal.
const JOURNAL_MAX: usize = 100;

impl Link {
    /// Liaison ouverte avec la base.
    pub fn online(now: i64) -> Self {
        Self {
            last_ok: now,
            down_since: None,
            last_probe: now,
            expired_told: false,
            journal: Vec::new(),
            alerts: Vec::new(),
        }
    }

    /// Lancement hors ligne avec un cache relevé à `taken`.
    pub fn offline(now: i64, taken: i64, reason: &str) -> Self {
        let mut l = Self::online(taken);
        l.last_probe = now;
        l.down(now, reason);
        l
    }

    pub fn state(&self, now: i64) -> LinkState {
        match self.down_since {
            None => LinkState::Online,
            Some(since) => {
                let until = self.last_ok + CACHE_TTL;
                if now < until {
                    LinkState::Cached { since, until }
                } else {
                    LinkState::Expired { since }
                }
            }
        }
    }

    pub fn journal(&self) -> &[LinkEvent] {
        &self.journal
    }

    fn push(&mut self, at: i64, kind: EventKind, message: String) -> LinkEvent {
        let e = LinkEvent { at, kind, message };
        self.journal.push(e.clone());
        self.alerts.push(e.clone());
        self.alerts.truncate(JOURNAL_MAX);
        if self.journal.len() > JOURNAL_MAX {
            self.journal.remove(0);
        }
        e
    }

    /// Alertes pas encore montrées (vidées à la lecture).
    pub fn take_alerts(&mut self) -> Vec<LinkEvent> {
        std::mem::take(&mut self.alerts)
    }

    /// Un essai est-il dû ?
    pub fn probe_due(&self, now: i64) -> bool {
        let every = match self.state(now) {
            LinkState::Online => REFRESH_ONLINE,
            LinkState::Cached { .. } => RETRY_CACHED,
            LinkState::Expired { .. } => RETRY_EXPIRED,
        };
        now - self.last_probe >= every
    }

    /// Prochain essai (secondes Unix), hors ligne seulement.
    pub fn next_probe(&self, now: i64) -> Option<i64> {
        match self.state(now) {
            LinkState::Online => None,
            LinkState::Cached { .. } => Some(self.last_probe + RETRY_CACHED),
            LinkState::Expired { .. } => Some(self.last_probe + RETRY_EXPIRED),
        }
    }

    /// Un essai vient d'être fait.
    pub fn probed(&mut self, now: i64) {
        self.last_probe = now;
    }

    /// La base a répondu.
    pub fn up(&mut self, now: i64) -> Option<LinkEvent> {
        self.last_ok = now;
        self.expired_told = false;
        let since = self.down_since.take()?;
        Some(self.push(
            now,
            EventKind::Back,
            format!(
                "Base de retour après {} hors ligne. Cache resynchronisé.",
                duration(now - since)
            ),
        ))
    }

    /// La base ne répond pas.
    pub fn down(&mut self, now: i64, reason: &str) -> Option<LinkEvent> {
        if self.down_since.is_some() {
            return None;
        }
        self.down_since = Some(now);
        let until = self.last_ok + CACHE_TTL;
        let message = if now < until {
            format!(
                "Base injoignable ({reason}) : passage sur le cache pour {}.",
                duration(until - now)
            )
        } else {
            format!("Base injoignable ({reason}) et cache expiré.")
        };
        if now >= until {
            self.expired_told = true;
        }
        Some(self.push(now, EventKind::Down, message))
    }

    /// Annonce la fin du cache, une seule fois par panne.
    pub fn check_expiry(&mut self, now: i64) -> Option<LinkEvent> {
        if self.expired_told || !matches!(self.state(now), LinkState::Expired { .. }) {
            return None;
        }
        self.expired_told = true;
        Some(self.push(
            now,
            EventKind::Expired,
            "Cache expiré : nouvelles connexions impossibles. Essai toutes les 5 min.".into(),
        ))
    }
}

#[cfg(test)]
mod tests;
