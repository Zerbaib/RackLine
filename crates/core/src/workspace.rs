//! Espace de travail : configuration + coffre + base, prêts à l'emploi.
//!
//! C'est le point d'entrée commun de la CLI, de la TUI et de la GUI :
//!
//! 1. le mot de passe maître ouvre le coffre local (mot de passe MariaDB,
//!    clé WireGuard) ;
//! 2. si le tunnel est activé, il est monté (sinon connexion directe) ;
//! 3. connexion à MariaDB, migrations ;
//! 4. le même mot de passe ouvre le coffre de la base (créé au premier
//!    lancement).

use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::db::Db;
use crate::tree::Tree;
use crate::vault::{KdfParams, MasterKey, VaultMeta};
use crate::{Error, Result};

/// Clés dérivées du mot de passe maître.
#[derive(Debug, Clone)]
pub struct Keys {
    /// Clé du coffre local (fichier de configuration).
    pub local: MasterKey,
    /// Clé du coffre de la base.
    pub db: MasterKey,
}

/// Espace de travail ouvert.
#[derive(Debug)]
pub struct Workspace {
    pub config: Config,
    pub config_path: PathBuf,
    pub db: Db,
    keys: Keys,
}

impl Workspace {
    /// Dérive les deux clés à partir du mot de passe maître et se connecte.
    pub async fn open(config_path: &Path, password: &str) -> Result<Self> {
        let mut config = Config::load(config_path)?;
        let had_local = config.vault.local.is_some();
        let local = config.unlock_local(password.as_bytes())?;
        if !had_local {
            config.save(config_path)?;
        }
        let db = connect(&config, &local).await?;
        let db_key = match db.vault_meta().await? {
            Some(meta) => meta.unlock(password.as_bytes())?,
            None => {
                let (meta, key) = VaultMeta::create(password.as_bytes(), KdfParams::default())?;
                db.save_vault_meta(&meta).await?;
                key
            }
        };
        Ok(Self {
            config,
            config_path: config_path.to_owned(),
            db,
            keys: Keys { local, db: db_key },
        })
    }

    /// Se connecte avec des clés déjà dérivées (agent de déverrouillage).
    pub async fn open_with_keys(config_path: &Path, keys: Keys) -> Result<Self> {
        let config = Config::load(config_path)?;
        let db = connect(&config, &keys.local).await?;
        let meta = db
            .vault_meta()
            .await?
            .ok_or_else(|| Error::Config("coffre absent de la base".into()))?;
        // Vérifie que la clé correspond bien à ce coffre.
        keys.db
            .open(&meta.check, b"vault_meta")
            .map_err(|_| Error::BadPassword)?;
        Ok(Self {
            config,
            config_path: config_path.to_owned(),
            db,
            keys,
        })
    }

    /// Clé du coffre de la base.
    pub fn key(&self) -> &MasterKey {
        &self.keys.db
    }

    /// Les deux clés (pour l'agent).
    pub fn keys(&self) -> &Keys {
        &self.keys
    }

    /// Enregistre la configuration locale.
    pub fn save_config(&self) -> Result<()> {
        self.config.save(&self.config_path)
    }

    /// Arbre des catégories et des hôtes.
    pub async fn tree(&self) -> Result<Tree> {
        let (cats, hosts) = tokio::try_join!(self.db.categories(), self.db.hosts())?;
        Ok(Tree::build(&cats, &hosts))
    }

    /// Trouve un hôte par nom exact, sinon par début de nom s'il est unique.
    pub async fn find_host(&self, name: &str) -> Result<crate::model::Host> {
        if let Ok(h) = self.db.host_by_name(name).await {
            return Ok(h);
        }
        let lower = name.to_lowercase();
        let found: Vec<_> = self
            .db
            .hosts()
            .await?
            .into_iter()
            .filter(|h| h.name.to_lowercase().starts_with(&lower))
            .collect();
        match found.len() {
            1 => Ok(found.into_iter().next().unwrap()),
            0 => Err(Error::NotFound(format!("hôte « {name} »"))),
            _ => Err(Error::Invalid(format!(
                "« {name} » est ambigu : {}",
                found
                    .iter()
                    .map(|h| h.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }
}

/// Connexion directe à MariaDB (le tunnel est géré par le module `tunnel`).
async fn connect(config: &Config, local: &MasterKey) -> Result<Db> {
    if config.tunnel.enabled {
        return Err(Error::Config(
            "le tunnel WireGuard est activé mais pas encore disponible dans cette version".into(),
        ));
    }
    let d = &config.database;
    let password = config.db_password(local)?;
    Db::connect(&d.host, d.port, &d.user, &password, &d.name).await
}
