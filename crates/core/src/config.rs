//! Configuration locale du poste.
//!
//! Seul ce fichier reste sur le poste : il dit comment joindre MariaDB et,
//! si le tunnel est activé, comment monter WireGuard. Tout le reste (hôtes,
//! catégories, identifiants, clés) vit dans la base.
//!
//! Emplacement par défaut : `~/.config/rackline/config.toml` (Linux),
//! `%APPDATA%\rackline\config.toml` (Windows). La variable d'environnement
//! `RACKLINE_CONFIG` permet d'en choisir un autre.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Configuration locale complète.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub database: DatabaseConfig,
    pub tunnel: TunnelConfig,
    pub vault: VaultConfig,
}

/// Accès à MariaDB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub name: String,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 3306,
            user: "rackline".into(),
            name: "rackline".into(),
        }
    }
}

/// Tunnel WireGuard intégré, optionnel.
///
/// Désactivé par défaut : l'application tourne en général sur le LAN, à
/// côté de MariaDB et des hôtes. Quand il est activé, la base et les
/// sessions SSH passent par le tunnel en espace utilisateur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelConfig {
    pub enabled: bool,
    /// Adresse locale dans le tunnel, par exemple `10.66.0.2`.
    pub address: String,
    /// Clé publique du pair (base64).
    pub peer_public_key: String,
    /// `hôte:port` du pair.
    pub endpoint: String,
    /// Réseaux joints par le tunnel, séparés par des virgules.
    pub allowed_ips: String,
    /// Keepalive en secondes (0 = désactivé).
    pub keepalive: u16,
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            address: String::new(),
            peer_public_key: String::new(),
            endpoint: String::new(),
            allowed_ips: "0.0.0.0/0".into(),
            keepalive: 25,
        }
    }
}

/// Réglages du coffre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultConfig {
    /// Verrouillage automatique après ce nombre de minutes d'inactivité
    /// (0 = jamais).
    pub lock_after_minutes: u32,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            lock_after_minutes: 15,
        }
    }
}

impl Config {
    /// Chemin du fichier de configuration.
    pub fn default_path() -> PathBuf {
        if let Some(p) = std::env::var_os("RACKLINE_CONFIG") {
            return PathBuf::from(p);
        }
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("rackline")
            .join("config.toml")
    }

    /// Charge la configuration ; un fichier absent donne la configuration
    /// par défaut.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Lit la configuration depuis du TOML.
    pub fn from_toml(text: &str) -> Result<Self> {
        toml::from_str(text).map_err(|e| Error::Config(e.to_string()))
    }

    /// Écrit la configuration (crée le dossier si besoin).
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| Error::Config(e.to_string()))?;
        write_private(path, text.as_bytes())
    }
}

/// Écrit un fichier lisible seulement par son propriétaire (Unix).
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_disabled_by_default() {
        let c = Config::from_toml("").unwrap();
        assert!(!c.tunnel.enabled);
        assert_eq!(c.database.port, 3306);
    }

    #[test]
    fn roundtrip_file() {
        let dir = std::env::temp_dir().join(format!("rackline-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut c = Config::default();
        c.tunnel.enabled = true;
        c.tunnel.endpoint = "vpn.example.net:51820".into();
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
