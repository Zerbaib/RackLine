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

use crate::vault::{KdfParams, MasterKey, Sealed, VaultMeta};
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
    /// Mot de passe MariaDB chiffré avec la clé maître locale.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<Sealed>,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 3306,
            user: "rackline".into(),
            name: "rackline".into(),
            password: None,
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
    /// Clé privée WireGuard chiffrée avec la clé maître locale.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_key: Option<Sealed>,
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
            private_key: None,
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
    /// Sel et valeur de vérification du coffre local, qui protège le mot
    /// de passe MariaDB et la clé WireGuard avant l'accès à la base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local: Option<VaultMeta>,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            lock_after_minutes: 15,
            local: None,
        }
    }
}

/// AAD du mot de passe MariaDB dans le fichier local.
const AAD_DB_PASSWORD: &[u8] = b"config:database.password";
/// AAD de la clé privée WireGuard dans le fichier local.
const AAD_WG_KEY: &[u8] = b"config:tunnel.private_key";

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
        if path.is_dir() {
            // Windows ne signale pas toujours une erreur claire ici.
            return Err(std::io::Error::other(format!("{} est un dossier", path.display())).into());
        }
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

/// Réglages du tunnel tels que saisis (premier lancement, écran de
/// verrouillage, réglages). La clé privée vide laisse l'actuelle ;
/// `générer` en crée une nouvelle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelInput {
    pub enabled: bool,
    pub address: String,
    pub peer_public_key: String,
    pub endpoint: String,
    pub allowed_ips: String,
    pub keepalive: u16,
    #[serde(default)]
    pub private_key: String,
}

impl Config {
    /// Ouvre seulement le coffre local d'une configuration existante :
    /// de quoi régler le tunnel sans joindre la base.
    pub fn open_local(path: &Path, password: &str) -> Result<(Self, MasterKey)> {
        let config = Self::load(path)?;
        let meta = config.vault.local.as_ref().ok_or_else(|| {
            Error::Config("aucun coffre local : faites d'abord le premier lancement".into())
        })?;
        let key = meta.unlock(password.as_bytes())?;
        Ok((config, key))
    }

    /// Réglages actuels du tunnel (sans la clé privée).
    pub fn tunnel_input(&self) -> TunnelInput {
        let t = &self.tunnel;
        TunnelInput {
            enabled: t.enabled,
            address: t.address.clone(),
            peer_public_key: t.peer_public_key.clone(),
            endpoint: t.endpoint.clone(),
            allowed_ips: t.allowed_ips.clone(),
            keepalive: t.keepalive,
            private_key: String::new(),
        }
    }

    /// Applique des réglages du tunnel saisis, après vérification.
    pub fn apply_tunnel(&mut self, key: &MasterKey, input: &TunnelInput) -> Result<()> {
        if !input.private_key.trim().is_empty() {
            self.set_wg_key_input(key, &input.private_key)?;
        }
        let t = &mut self.tunnel;
        t.enabled = input.enabled;
        t.address = input.address.trim().into();
        t.peer_public_key = input.peer_public_key.trim().into();
        t.endpoint = input.endpoint.trim().into();
        t.allowed_ips = input.allowed_ips.trim().into();
        t.keepalive = input.keepalive;
        if t.enabled {
            if t.private_key.is_none() {
                return Err(Error::Invalid(
                    "tunnel activé sans clé privée WireGuard".into(),
                ));
            }
            crate::tunnel::check(t)?;
        }
        Ok(())
    }

    /// Clé privée WireGuard saisie (base64) ou `générer`.
    pub fn set_wg_key_input(&mut self, key: &MasterKey, value: &str) -> Result<()> {
        let value = value.trim();
        let private = if value == "générer" {
            crate::tunnel::generate_keypair()?.0
        } else {
            crate::tunnel::parse_key(value)?;
            zeroize::Zeroizing::new(value.to_owned())
        };
        self.set_wg_private_key(key, &private)
    }

    /// Clé publique WireGuard de ce poste, à déclarer chez le pair.
    pub fn wg_public_key(&self, key: &MasterKey) -> Option<String> {
        let private = self.wg_private_key(key).ok()?;
        crate::tunnel::public_key(&private).ok()
    }

    /// Ouvre le coffre local avec le mot de passe maître ; le crée s'il
    /// n'existe pas encore (premier lancement).
    pub fn unlock_local(&mut self, password: &[u8]) -> Result<MasterKey> {
        self.unlock_local_with(password, KdfParams::default())
    }

    /// Comme [`Config::unlock_local`], avec des paramètres Argon2 choisis.
    pub fn unlock_local_with(&mut self, password: &[u8], params: KdfParams) -> Result<MasterKey> {
        match &self.vault.local {
            Some(meta) => meta.unlock(password),
            None => {
                let (meta, key) = VaultMeta::create(password, params)?;
                self.vault.local = Some(meta);
                Ok(key)
            }
        }
    }

    /// Enregistre le mot de passe MariaDB (chiffré).
    pub fn set_db_password(&mut self, key: &MasterKey, password: &str) -> Result<()> {
        self.database.password = Some(key.seal_str(password, AAD_DB_PASSWORD)?);
        Ok(())
    }

    /// Mot de passe MariaDB en clair (vide s'il n'y en a pas).
    pub fn db_password(&self, key: &MasterKey) -> Result<zeroize::Zeroizing<String>> {
        match &self.database.password {
            Some(s) => key.open_str(s, AAD_DB_PASSWORD),
            None => Ok(zeroize::Zeroizing::new(String::new())),
        }
    }

    /// Enregistre la clé privée WireGuard (base64, chiffrée).
    pub fn set_wg_private_key(&mut self, key: &MasterKey, private_key: &str) -> Result<()> {
        self.tunnel.private_key = Some(key.seal_str(private_key, AAD_WG_KEY)?);
        Ok(())
    }

    /// Clé privée WireGuard en clair (base64).
    pub fn wg_private_key(&self, key: &MasterKey) -> Result<zeroize::Zeroizing<String>> {
        let sealed = self
            .tunnel
            .private_key
            .as_ref()
            .ok_or_else(|| Error::Config("tunnel activé sans clé privée".into()))?;
        key.open_str(sealed, AAD_WG_KEY)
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

    /// Réglages du tunnel avec le seul coffre local (sans la base).
    #[test]
    fn tunnel_sans_la_base() {
        let dir = std::env::temp_dir().join(format!("rackline-tun-{}", std::process::id()));
        let path = dir.join("config.toml");
        // Pas encore de configuration : rien à ouvrir.
        assert!(matches!(
            Config::open_local(&dir.join("absent.toml"), "x"),
            Err(Error::Config(_))
        ));
        let mut c = Config::default();
        let key = c
            .unlock_local_with(b"maitre", KdfParams::insecure_for_tests())
            .unwrap();
        c.save(&path).unwrap();
        assert!(matches!(
            Config::open_local(&path, "faux"),
            Err(Error::BadPassword)
        ));
        let (mut c, key2) = Config::open_local(&path, "maitre").unwrap();
        assert_eq!(key2.expose_for_tests(), key.expose_for_tests());
        assert!(c.wg_public_key(&key).is_none());
        let (_, peer) = crate::tunnel::generate_keypair().unwrap();
        let mut input = TunnelInput {
            enabled: true,
            address: " 10.66.0.3 ".into(),
            peer_public_key: peer.clone(),
            endpoint: "vpn.exemple.fr:51820".into(),
            allowed_ips: "10.66.0.1/32".into(),
            keepalive: 25,
            private_key: String::new(),
        };
        // Activé sans clé privée : refusé.
        assert!(matches!(
            c.apply_tunnel(&key, &input),
            Err(Error::Invalid(_))
        ));
        input.private_key = "pas-une-cle".into();
        assert!(c.apply_tunnel(&key, &input).is_err());
        input.private_key = "générer".into();
        c.apply_tunnel(&key, &input).unwrap();
        let pk = c.wg_public_key(&key).unwrap();
        assert_eq!(c.tunnel.address, "10.66.0.3");
        // Clé vide : l'actuelle est gardée.
        input.private_key.clear();
        c.apply_tunnel(&key, &input).unwrap();
        assert_eq!(c.wg_public_key(&key).unwrap(), pk);
        let back = c.tunnel_input();
        assert!(back.enabled && back.private_key.is_empty());
        assert_eq!(back.peer_public_key, peer);
        // Clé collée.
        let (private, public) = crate::tunnel::generate_keypair().unwrap();
        c.set_wg_key_input(&key, &private).unwrap();
        assert_eq!(c.wg_public_key(&key).unwrap(), public);
        // Mauvaise clé du pair.
        input.peer_public_key = "x".into();
        assert!(c.apply_tunnel(&key, &input).is_err());
        // Désactivé : pas de vérification.
        input.enabled = false;
        c.apply_tunnel(&key, &input).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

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

    #[test]
    fn local_secrets_are_sealed() {
        let mut c = Config::default();
        let key = c
            .unlock_local_with(b"maitre", KdfParams::insecure_for_tests())
            .unwrap();
        c.set_db_password(&key, "db-secret").unwrap();
        c.set_wg_private_key(&key, "wg-secret").unwrap();
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(!text.contains("db-secret") && !text.contains("wg-secret"));

        let mut back = Config::from_toml(&text).unwrap();
        let key = back.unlock_local(b"maitre").unwrap();
        assert_eq!(back.db_password(&key).unwrap().as_str(), "db-secret");
        assert_eq!(back.wg_private_key(&key).unwrap().as_str(), "wg-secret");
        assert!(matches!(
            back.unlock_local(b"faux"),
            Err(Error::BadPassword)
        ));
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    #[test]
    fn default_path_and_errors() {
        // Sans variable, chemin standard ; la variable n'est pas modifiée ici
        // pour ne pas gêner les autres tests.
        if std::env::var_os("RACKLINE_CONFIG").is_none() {
            assert!(Config::default_path().ends_with("rackline/config.toml"));
        }
        assert!(matches!(
            Config::from_toml("[database]\nport = \"x\""),
            Err(Error::Config(_))
        ));
        // Un dossier à la place du fichier : erreur d'entrée/sortie.
        let dir = std::env::temp_dir();
        assert!(matches!(Config::load(&dir), Err(Error::Io(_))));
        let missing = dir.join("rackline-absent-xyz").join("config.toml");
        assert_eq!(Config::load(&missing).unwrap(), Config::default());

        let mut c = Config::default();
        let key = c
            .unlock_local_with(b"pw", KdfParams::insecure_for_tests())
            .unwrap();
        assert_eq!(c.db_password(&key).unwrap().as_str(), "");
        assert!(matches!(c.wg_private_key(&key), Err(Error::Config(_))));
    }
}
