//! Modèle de données de Rackline.
//!
//! Ces structures reflètent les tables MariaDB. Les champs `*_enc` et
//! `nonce` contiennent uniquement du chiffré : le clair n'existe qu'en
//! mémoire, le temps d'une connexion.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::Error;

/// Identifiant d'une ligne en base.
pub type Id = i64;

/// Catégorie de l'arborescence (peut contenir des sous-catégories).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: Id,
    pub parent_id: Option<Id>,
    pub name: String,
    pub position: i32,
}

/// Type d'hôte : il décide des commandes utilisées pour les métriques.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HostKind {
    #[default]
    Linux,
    RouterOs,
    Ios,
    SwOs,
    Proxmox,
}

impl HostKind {
    /// Tous les types, dans l'ordre d'affichage.
    pub const ALL: [HostKind; 5] = [
        HostKind::Linux,
        HostKind::RouterOs,
        HostKind::Ios,
        HostKind::SwOs,
        HostKind::Proxmox,
    ];

    /// Nom stocké en base.
    pub fn as_str(self) -> &'static str {
        match self {
            HostKind::Linux => "linux",
            HostKind::RouterOs => "routeros",
            HostKind::Ios => "ios",
            HostKind::SwOs => "swos",
            HostKind::Proxmox => "proxmox",
        }
    }
}

impl fmt::Display for HostKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HostKind {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        HostKind::ALL
            .into_iter()
            .find(|k| k.as_str().eq_ignore_ascii_case(s))
            .ok_or_else(|| Error::Invalid(format!("type d'hôte inconnu : {s}")))
    }
}

/// Hôte joignable en SSH.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: Id,
    pub category_id: Option<Id>,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub kind: HostKind,
    pub credential_id: Option<Id>,
    pub ssh_key_id: Option<Id>,
    pub wg_profile_id: Option<Id>,
    pub notes: String,
    /// Site où se trouve l'hôte (`None` : pas précisé).
    #[serde(default)]
    pub site_id: Option<Id>,
}

/// Hôte à créer (sans identifiant).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NewHost {
    pub category_id: Option<Id>,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub kind: HostKind,
    pub credential_id: Option<Id>,
    pub ssh_key_id: Option<Id>,
    pub wg_profile_id: Option<Id>,
    pub notes: String,
    /// Site où se trouve l'hôte (`None` : pas précisé).
    #[serde(default)]
    pub site_id: Option<Id>,
}

/// Site (maison, bureau…) relié par une ou plusieurs instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub id: Id,
    pub name: String,
}

/// Instance de Rackline qui relaie vers les hôtes de son site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    pub uid: String,
    pub site_id: Id,
    /// Nom de la machine.
    pub name: String,
    /// Où la joindre (`wg:` devant une adresse du tunnel WireGuard).
    pub addresses: Vec<String>,
    /// Secondes depuis son dernier signe de vie.
    pub age: i64,
}

impl Instance {
    /// Vrai si elle a donné signe de vie récemment.
    pub fn online(&self) -> bool {
        self.age <= crate::lien::EXPIRATION
    }
}

/// Identifiant réutilisable (utilisateur + mot de passe chiffré).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    pub id: Id,
    pub name: String,
    pub username: String,
    pub secret_enc: Vec<u8>,
    pub nonce: Vec<u8>,
}

/// Clé SSH dont la partie privée est chiffrée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshKey {
    pub id: Id,
    pub name: String,
    pub key_type: String,
    pub public_key: String,
    pub private_key_enc: Vec<u8>,
    pub nonce: Vec<u8>,
}

/// Profil WireGuard dont la clé privée est chiffrée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgProfile {
    pub id: Id,
    pub name: String,
    /// Adresse locale dans le tunnel, par exemple `10.0.0.2/32`.
    pub address: String,
    pub private_key_enc: Vec<u8>,
    pub nonce: Vec<u8>,
    pub peer_public_key: String,
    /// `hôte:port` du pair.
    pub endpoint: String,
    pub allowed_ips: String,
}

/// Empreinte connue d'un hôte SSH.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownHost {
    pub host_id: Id,
    pub key_type: String,
    pub fingerprint: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_kind_roundtrip() {
        for k in HostKind::ALL {
            assert_eq!(k.as_str().parse::<HostKind>().unwrap(), k);
        }
        assert_eq!("RouterOS".parse::<HostKind>().unwrap(), HostKind::RouterOs);
        assert!("windows".parse::<HostKind>().is_err());
    }
}
