//! `rackline cred …` et `rackline key …`.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use rackline_core::workspace::Workspace;

use super::confirm;

#[derive(Debug, Subcommand)]
pub enum CredCommand {
    /// Enregistre un identifiant ; le mot de passe est demandé.
    Add { name: String, username: String },
    /// Liste les identifiants (sans les mots de passe).
    Ls,
    /// Change le mot de passe d'un identifiant.
    Passwd { name: String },
    /// Supprime un identifiant.
    Rm {
        name: String,
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum KeyCommand {
    /// Importe une clé privée OpenSSH (la clé publique est lue dans
    /// `<fichier>.pub`).
    Add {
        name: String,
        file: PathBuf,
        /// Fichier de clé publique, si ce n'est pas `<fichier>.pub`.
        #[arg(long)]
        public: Option<PathBuf>,
    },
    /// Liste les clés (type et clé publique).
    Ls,
    /// Supprime une clé.
    Rm {
        name: String,
        #[arg(short, long)]
        yes: bool,
    },
}

fn read_secret(prompt: &str) -> Result<zeroize::Zeroizing<String>> {
    if let Ok(p) = std::env::var("RACKLINE_SECRET") {
        return Ok(zeroize::Zeroizing::new(p));
    }
    Ok(zeroize::Zeroizing::new(rpassword::prompt_password(prompt)?))
}

pub async fn run_cred(ws: &Workspace, c: CredCommand) -> Result<()> {
    let find = |name: &str, all: &[rackline_core::model::Credential]| {
        all.iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
            .map(|c| c.id)
            .with_context(|| format!("identifiant « {name} » introuvable"))
    };
    match c {
        CredCommand::Add { name, username } => {
            let pw = read_secret(&format!("Mot de passe de {username} : "))?;
            ws.db
                .create_credential(ws.key(), &name, &username, &pw)
                .await?;
            println!("Identifiant {name} enregistré (mot de passe chiffré).");
        }
        CredCommand::Ls => {
            for c in ws.db.credentials().await? {
                println!("{:<20} {}", c.name, c.username);
            }
        }
        CredCommand::Passwd { name } => {
            let id = find(&name, &ws.db.credentials().await?)?;
            let pw = read_secret("Nouveau mot de passe : ")?;
            ws.db.update_credential_secret(ws.key(), id, &pw).await?;
            println!("Mot de passe de {name} changé.");
        }
        CredCommand::Rm { name, yes } => {
            let id = find(&name, &ws.db.credentials().await?)?;
            if yes || confirm(&format!("Supprimer l'identifiant {name} ?"))? {
                ws.db.delete_credential(id).await?;
                println!("Identifiant {name} supprimé.");
            }
        }
    }
    Ok(())
}

pub async fn run_key(ws: &Workspace, c: KeyCommand) -> Result<()> {
    match c {
        KeyCommand::Add { name, file, public } => {
            let private = zeroize::Zeroizing::new(
                std::fs::read_to_string(&file)
                    .with_context(|| format!("lecture de {}", file.display()))?,
            );
            anyhow::ensure!(
                private.contains("PRIVATE KEY"),
                "{} ne ressemble pas à une clé privée",
                file.display()
            );
            let pub_path = public.unwrap_or_else(|| {
                let mut p = file.clone().into_os_string();
                p.push(".pub");
                p.into()
            });
            let public = std::fs::read_to_string(&pub_path)
                .with_context(|| format!("lecture de {} (option --public)", pub_path.display()))?;
            let public = public.trim();
            let key_type = public.split_whitespace().next().unwrap_or("inconnu");
            ws.db
                .create_ssh_key(ws.key(), &name, key_type, public, &private)
                .await?;
            println!("Clé {name} ({key_type}) importée, partie privée chiffrée.");
        }
        KeyCommand::Ls => {
            for k in ws.db.ssh_keys().await? {
                let short: String = k.public_key.chars().take(60).collect();
                println!("{:<20} {:<12} {short}…", k.name, k.key_type);
            }
        }
        KeyCommand::Rm { name, yes } => {
            let k = ws.db.ssh_key_by_name(&name).await?;
            if yes || confirm(&format!("Supprimer la clé {name} ?"))? {
                ws.db.delete_ssh_key(k.id).await?;
                println!("Clé {name} supprimée.");
            }
        }
    }
    Ok(())
}
