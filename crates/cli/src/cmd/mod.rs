//! Sous-commandes.

pub mod categories;
pub mod hosts;
pub mod init;
pub mod secrets;
pub mod tunnel;

use std::io::Write;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rackline_core::agent;
use rackline_core::config::Config;
use rackline_core::model::Id;
use rackline_core::tree::Tree;
use rackline_core::workspace::Workspace;

use crate::session::{self, config_path};
use crate::{Cli, Command, output};

pub async fn run(cli: Cli) -> Result<()> {
    let path = config_path(&cli.config);
    match cli.command {
        Command::Init(args) => init::run(&path, args).await,
        Command::Unlock { minutes } => unlock(&path, minutes).await,
        Command::Lock => {
            if agent::lock().await? {
                println!("Coffre verrouillé.");
            } else {
                println!("Le coffre était déjà verrouillé.");
            }
            Ok(())
        }
        Command::Status => status(&path).await,
        Command::Agent { minutes } => run_agent(minutes).await,
        Command::Ls { category, search } => {
            let ws = session::open(&path).await?;
            let mut tree = ws.tree().await?;
            if let Some(q) = search {
                tree = tree.filter(&q);
            }
            match category {
                Some(c) => {
                    let node = tree
                        .find_path(&c)
                        .with_context(|| format!("catégorie « {c} » introuvable"))?;
                    output::print_node(node, "", true);
                }
                None => output::print_tree(&tree),
            }
            Ok(())
        }
        Command::Show { host } => hosts::show(&session::open(&path).await?, &host).await,
        Command::Add(a) => hosts::add(&session::open(&path).await?, a).await,
        Command::Edit(a) => hosts::edit(&session::open(&path).await?, a).await,
        Command::Rm { host, yes } => hosts::rm(&session::open(&path).await?, &host, yes).await,
        Command::Mv { host, category } => {
            let ws = session::open(&path).await?;
            let h = ws.find_host(&host).await?;
            let cat = resolve_category(&ws.tree().await?, &category)?;
            ws.db.move_host(h.id, cat).await?;
            println!(
                "{} déplacé dans {}.",
                h.name,
                if category == "/" {
                    "la racine"
                } else {
                    &category
                }
            );
            Ok(())
        }
        Command::Cat(c) => categories::run(&session::open(&path).await?, c).await,
        Command::Cred(c) => secrets::run_cred(&session::open(&path).await?, c).await,
        Command::Key(c) => secrets::run_key(&session::open(&path).await?, c).await,
        Command::Tunnel(c) => tunnel::run(&path, c).await,
        Command::Tui => crate::tui::run(&path).await,
    }
}

/// `/` ou vide = racine, sinon chemin de catégorie existant.
pub fn resolve_category(tree: &Tree, path: &str) -> Result<Option<Id>> {
    let p = path.trim().trim_matches('/');
    if p.is_empty() {
        return Ok(None);
    }
    tree.find_path(p)
        .map(|n| Some(n.category.id))
        .with_context(|| {
            format!("catégorie « {path} » introuvable (créez-la avec `rackline cat add`)")
        })
}

/// Demande une confirmation o/N.
pub fn confirm(question: &str) -> Result<bool> {
    print!("{question} [o/N] ");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(matches!(
        s.trim().to_lowercase().as_str(),
        "o" | "oui" | "y" | "yes"
    ))
}

async fn unlock(path: &std::path::Path, minutes: Option<u32>) -> Result<()> {
    if agent::get_keys().await?.is_some() {
        println!("Le coffre est déjà déverrouillé.");
        return Ok(());
    }
    let pw = session::ask_master_password("Mot de passe maître : ")?;
    let ws = Workspace::open(path, &pw).await?;
    let minutes = minutes.unwrap_or(ws.config.vault.lock_after_minutes);
    spawn_agent(&ws, minutes)?;
    for _ in 0..50 {
        if agent::get_keys().await?.is_some() {
            if minutes == 0 {
                println!("Coffre déverrouillé jusqu'à `rackline lock`.");
            } else {
                println!("Coffre déverrouillé ({minutes} min d'inactivité avant verrouillage).");
            }
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    bail!("l'agent n'a pas démarré")
}

/// Lance l'agent en arrière-plan et lui passe les clés par son entrée
/// standard (jamais en argument ni en variable d'environnement).
fn spawn_agent(ws: &Workspace, minutes: u32) -> Result<()> {
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("agent")
        .arg("--minutes")
        .arg(minutes.to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().context("lancement de l'agent")?;
    let keys = ws.keys();
    let line = zeroize::Zeroizing::new(format!(
        "{} {}\n",
        hex::encode(keys.local.expose_bytes()),
        hex::encode(keys.db.expose_bytes())
    ));
    child
        .stdin
        .take()
        .context("stdin de l'agent")?
        .write_all(line.as_bytes())?;
    Ok(())
}

async fn run_agent(minutes: u32) -> Result<()> {
    use rackline_core::vault::MasterKey;
    let mut line = zeroize::Zeroizing::new(String::new());
    std::io::stdin().read_line(&mut line)?;
    let parse = |s: &str| -> Result<MasterKey> {
        let v = zeroize::Zeroizing::new(hex::decode(s)?);
        Ok(MasterKey::from_bytes(v.as_slice().try_into()?))
    };
    let mut it = line.split_whitespace();
    let keys = rackline_core::workspace::Keys {
        local: parse(it.next().context("clé locale")?)?,
        db: parse(it.next().context("clé base")?)?,
    };
    let lock_after = if minutes == 0 {
        Duration::from_secs(u64::MAX / 4)
    } else {
        Duration::from_secs(u64::from(minutes) * 60)
    };
    agent::serve(keys, lock_after).await?;
    Ok(())
}

async fn status(path: &std::path::Path) -> Result<()> {
    let config = Config::load(path)?;
    println!("Configuration : {}", path.display());
    println!(
        "Base          : {}@{}:{}/{}",
        config.database.user, config.database.host, config.database.port, config.database.name
    );
    println!(
        "Tunnel        : {}",
        if config.tunnel.enabled {
            format!(
                "activé ({} via {})",
                config.tunnel.address, config.tunnel.endpoint
            )
        } else {
            "désactivé (connexion directe)".into()
        }
    );
    match agent::status().await? {
        Some(s) if s > 1_000_000 => println!("Coffre        : déverrouillé (sans limite)"),
        Some(s) => println!(
            "Coffre        : déverrouillé (verrouillage dans {} min {} s)",
            s / 60,
            s % 60
        ),
        None => println!("Coffre        : verrouillé"),
    }
    Ok(())
}
