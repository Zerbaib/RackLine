//! `rackline` (alias `rl`) : gestionnaire de connexions SSH en interface
//! terminal.

mod serve;
mod serveur;
mod tui;

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use rackline_core::config::Config;
use zeroize::Zeroizing;

/// Gestionnaire de connexions SSH : hôtes, catégories, coffre chiffré.
#[derive(Debug, Parser)]
#[command(name = "rackline", version, about)]
struct Args {
    /// Fichier de configuration (défaut : ~/.config/rackline/config.toml).
    #[arg(long, env = "RACKLINE_CONFIG", global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Vue en direct de toutes les machines (comme top) : état, CPU, RAM,
    /// disque, charge et réseau. Avec --serve : page de statut web.
    Status(StatusArgs),
    /// Serveur RackLine avec comptes (à placer derrière un reverse proxy
    /// HTTPS) : les postes s'y connectent sans base ni tunnel à régler.
    Serveur(ServeurArgs),
}

#[derive(Debug, clap::Args)]
struct ServeurArgs {
    /// Installe le serveur comme service systemd (avec sudo).
    #[arg(long)]
    installer_service: bool,

    /// Adresse d'écoute.
    #[arg(long, default_value = serveur::DEFAULT_LISTEN)]
    ecoute: SocketAddr,

    /// Fichier contenant le mot de passe maître du coffre local (sinon :
    /// identifiant systemd, sinon demandé).
    #[arg(long, env = "RACKLINE_PASSWORD_FILE")]
    mot_de_passe_fichier: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
struct StatusArgs {
    /// Sert la page de statut publique (à placer derrière un reverse proxy).
    #[arg(long, conflicts_with = "installer_service")]
    serve: bool,

    /// Installe la page de statut comme service systemd (avec sudo).
    #[arg(long)]
    installer_service: bool,

    /// Adresse d'écoute de la page de statut.
    #[arg(long, default_value = serve::DEFAULT_LISTEN)]
    ecoute: SocketAddr,

    /// Fichier contenant le mot de passe maître (sinon : identifiant
    /// systemd, sinon demandé).
    #[arg(long, env = "RACKLINE_PASSWORD_FILE")]
    mot_de_passe_fichier: Option<PathBuf>,
}

/// Demande le mot de passe maître sans l'afficher.
fn prompt_password() -> anyhow::Result<Zeroizing<String>> {
    use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, read};
    use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    use std::io::Write;
    eprint!("Mot de passe maître : ");
    std::io::stderr().flush()?;
    enable_raw_mode()?;
    let mut pw = Zeroizing::new(String::new());
    let res = loop {
        match read() {
            Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => match k.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    break Err(anyhow::anyhow!("annulé"));
                }
                KeyCode::Backspace => {
                    pw.pop();
                }
                KeyCode::Char(c) => pw.push(c),
                _ => {}
            },
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
    };
    disable_raw_mode()?;
    eprintln!();
    res.map(|()| pw)
}

/// Mot de passe maître : fichier, identifiant systemd, sinon demandé.
fn service_password(file: Option<&std::path::Path>) -> anyhow::Result<Zeroizing<String>> {
    let creds = std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
    match serve::password_from(file, creds)? {
        Some(pw) => Ok(pw),
        None => prompt_password(),
    }
}

/// Se termine sur Ctrl+C ou SIGTERM (arrêt du service).
async fn stop_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    {
        let mut term =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = ctrl_c => {}
            _ = async { if let Some(t) = term.as_mut() { t.recv().await; } else { std::future::pending::<()>().await } } => {}
        }
    }
    #[cfg(not(unix))]
    ctrl_c.await;
}

async fn serveur_run(path: PathBuf, a: ServeurArgs) -> anyhow::Result<()> {
    let pw = service_password(a.mot_de_passe_fichier.as_deref())?;
    let socle = rackline_core::serveur::Socle::ouvrir(&path, &pw)
        .await
        .context("ouverture du serveur")?;
    drop(pw);
    let etat =
        serveur::Etat::nouveau(socle, std::sync::Arc::new(rackline_core::cache::now)).await?;
    let listener = tokio::net::TcpListener::bind(a.ecoute)
        .await
        .with_context(|| format!("écoute sur {}", a.ecoute))?;
    serveur::servir(etat, listener, stop_signal()).await
}

async fn status_serve(path: PathBuf, a: StatusArgs) -> anyhow::Result<()> {
    let pw = service_password(a.mot_de_passe_fichier.as_deref())?;
    let ws = rackline_core::workspace::Workspace::open(&path, &pw)
        .await
        .context("ouverture du coffre")?;
    drop(pw);
    let stop = stop_signal();
    let listener = tokio::net::TcpListener::bind(a.ecoute)
        .await
        .with_context(|| format!("écoute sur {}", a.ecoute))?;
    serve::serve(ws, listener, stop).await
}

fn status_install(config: Option<PathBuf>, a: StatusArgs) -> anyhow::Result<()> {
    install_service(serve::service::Kind::Statut, config, a.ecoute)
}

fn install_service(
    kind: serve::service::Kind,
    config: Option<PathBuf>,
    ecoute: SocketAddr,
) -> anyhow::Result<()> {
    use serve::service::{self, Plan, RealSystem};
    anyhow::ensure!(
        cfg!(target_os = "linux"),
        "--installer-service : Linux avec systemd seulement"
    );
    let mut sys = RealSystem;
    let (user, config) =
        service::target_user(&mut sys, std::env::var("SUDO_USER").ok(), config.as_deref())?;
    let pw = prompt_password()?;
    service::check_password(&config, &pw)?;
    let plan = Plan {
        kind,
        user,
        exe: std::env::current_exe()?,
        config,
        listen: ecoute.to_string(),
        encrypted: service::has_systemd_creds(&mut sys),
    };
    for line in service::install(&mut sys, &plan, &pw)? {
        println!("✓ {line}");
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let args = Args::parse();
    let rt = tokio::runtime::Runtime::new().expect("runtime tokio");
    let res = match args.command {
        None => rt.block_on(tui::run(
            &args.config.clone().unwrap_or_else(Config::default_path),
        )),
        Some(Command::Serveur(a)) if a.installer_service => {
            install_service(serve::service::Kind::Serveur, args.config, a.ecoute)
        }
        Some(Command::Serveur(a)) => rt.block_on(serveur_run(
            args.config.unwrap_or_else(Config::default_path),
            a,
        )),
        Some(Command::Status(a)) if a.installer_service => status_install(args.config, a),
        Some(Command::Status(a)) => {
            let path = args.config.unwrap_or_else(Config::default_path);
            if a.serve {
                rt.block_on(status_serve(path, a))
            } else {
                rt.block_on(tui::run_status(&path))
            }
        }
    };
    match res {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rackline : {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
