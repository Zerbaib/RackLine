//! Outils des services : mot de passe maître, journal, unité systemd.

pub mod service;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use zeroize::Zeroizing;

/// Nom de l'identifiant systemd qui porte le mot de passe maître.
pub const CREDENTIAL: &str = "rackline-maitre";

/// Lit le mot de passe maître : fichier donné, sinon identifiant systemd
/// (`$CREDENTIALS_DIRECTORY/rackline-maitre`). Rien si aucun des deux.
pub fn password_from(
    file: Option<&Path>,
    credentials_dir: Option<PathBuf>,
) -> Result<Option<Zeroizing<String>>> {
    let path = match (file, credentials_dir) {
        (Some(f), _) => f.to_owned(),
        (None, Some(dir)) if dir.join(CREDENTIAL).exists() => dir.join(CREDENTIAL),
        _ => return Ok(None),
    };
    let text = Zeroizing::new(
        std::fs::read_to_string(&path)
            .with_context(|| format!("lecture du mot de passe maître ({})", path.display()))?,
    );
    let pw = Zeroizing::new(text.trim_end_matches(['\r', '\n']).to_owned());
    anyhow::ensure!(
        !pw.is_empty(),
        "mot de passe maître vide ({})",
        path.display()
    );
    Ok(Some(pw))
}

/// Ligne de journal horodatée.
pub(crate) fn log(msg: impl std::fmt::Display) {
    let t = chrono::Local::now().format("%H:%M:%S");
    println!("{t} {msg}");
}

#[cfg(test)]
mod tests;
