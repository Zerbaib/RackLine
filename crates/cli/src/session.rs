//! Ouverture de l'espace de travail : agent d'abord, sinon mot de passe.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rackline_core::config::Config;
use rackline_core::workspace::Workspace;
use rackline_core::{Error, agent};
use zeroize::Zeroizing;

/// Chemin de configuration effectif.
pub fn config_path(arg: &Option<PathBuf>) -> PathBuf {
    arg.clone().unwrap_or_else(Config::default_path)
}

/// Demande le mot de passe maître (ou le lit dans
/// `RACKLINE_MASTER_PASSWORD`, pour l'automatisation).
pub fn ask_master_password(prompt: &str) -> Result<Zeroizing<String>> {
    if let Ok(p) = std::env::var("RACKLINE_MASTER_PASSWORD") {
        return Ok(Zeroizing::new(p));
    }
    Ok(Zeroizing::new(
        rpassword::prompt_password(prompt).context("lecture du mot de passe")?,
    ))
}

/// Ouvre l'espace de travail : avec l'agent s'il est déverrouillé, sinon
/// en demandant le mot de passe maître.
pub async fn open(path: &Path) -> Result<Workspace> {
    if !path.exists() {
        anyhow::bail!(
            "aucune configuration dans {} : lancez d'abord `rackline init`",
            path.display()
        );
    }
    if let Some(keys) = agent::get_keys().await? {
        match Workspace::open_with_keys(path, keys).await {
            Ok(ws) => return Ok(ws),
            Err(Error::BadPassword) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let pw = ask_master_password("Mot de passe maître : ")?;
    Ok(Workspace::open(path, &pw).await?)
}
