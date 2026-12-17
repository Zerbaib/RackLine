//! `rackline init` : premier lancement.

use std::io::Write;
use std::path::Path;

use anyhow::Result;
use clap::Args;
use rackline_core::config::Config;
use rackline_core::workspace::Workspace;

use crate::session;

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Hôte MariaDB.
    #[arg(long)]
    pub db_host: Option<String>,
    /// Port MariaDB.
    #[arg(long)]
    pub db_port: Option<u16>,
    /// Utilisateur MariaDB.
    #[arg(long)]
    pub db_user: Option<String>,
    /// Nom de la base.
    #[arg(long)]
    pub db_name: Option<String>,
    /// Mot de passe MariaDB (sinon demandé ; variable RACKLINE_DB_PASSWORD).
    #[arg(long, env = "RACKLINE_DB_PASSWORD", hide_env_values = true)]
    pub db_password: Option<String>,
}

fn ask(label: &str, default: &str) -> Result<String> {
    print!("{label} [{default}] : ");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    let s = s.trim();
    Ok(if s.is_empty() {
        default.to_owned()
    } else {
        s.to_owned()
    })
}

pub async fn run(path: &Path, a: InitArgs) -> Result<()> {
    let mut config = Config::load(path)?;
    let interactive = a.db_host.is_none();
    let d = &mut config.database;
    d.host = match a.db_host {
        Some(h) => h,
        None => ask("Hôte MariaDB", &d.host)?,
    };
    d.port = match a.db_port {
        Some(p) => p,
        None if interactive => ask("Port", &d.port.to_string())?.parse()?,
        None => d.port,
    };
    d.user = match a.db_user {
        Some(u) => u,
        None if interactive => ask("Utilisateur", &d.user)?,
        None => d.user.clone(),
    };
    d.name = match a.db_name {
        Some(n) => n,
        None if interactive => ask("Base", &d.name)?,
        None => d.name.clone(),
    };
    let db_password = match a.db_password {
        Some(p) => zeroize::Zeroizing::new(p),
        None => zeroize::Zeroizing::new(rpassword::prompt_password("Mot de passe MariaDB : ")?),
    };

    let first = config.vault.local.is_none();
    let master = session::ask_master_password(if first {
        "Nouveau mot de passe maître : "
    } else {
        "Mot de passe maître : "
    })?;
    if first && std::env::var("RACKLINE_MASTER_PASSWORD").is_err() {
        let again = rpassword::prompt_password("Confirmez : ")?;
        anyhow::ensure!(again == *master, "les deux mots de passe diffèrent");
    }
    let key = config.unlock_local(master.as_bytes())?;
    config.set_db_password(&key, &db_password)?;
    config.save(path)?;

    let ws = Workspace::open(path, &master).await?;
    let n = ws.db.hosts().await?.len();
    println!("Configuration enregistrée dans {}.", path.display());
    println!("Connexion à MariaDB réussie, coffre prêt ({n} hôte(s)).");
    Ok(())
}
