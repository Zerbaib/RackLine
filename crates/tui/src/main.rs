//! `rackline` (alias `rl`) : gestionnaire de connexions SSH en interface
//! terminal.

mod serve;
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

async fn status_serve(path: PathBuf, a: StatusArgs) -> anyhow::Result<()> {
    let creds = std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
    let pw = match serve::password_from(a.mot_de_passe_fichier.as_deref(), creds)? {
        Some(pw) => pw,
        None => prompt_password()?,
    };
    let ws = rackline_core::workspace::Workspace::open(&path, &pw)
        .await
        .context("ouverture du coffre")?;
    drop(pw);
    let stop = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let stop = async move {
        let mut term =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = stop => {}
            _ = async { if let Some(t) = term.as_mut() { t.recv().await; } else { std::future::pending::<()>().await } } => {}
        }
    };
    let listener = tokio::net::TcpListener::bind(a.ecoute)
        .await
        .with_context(|| format!("écoute sur {}", a.ecoute))?;
    serve::serve(ws, listener, stop).await
}

fn status_install(config: Option<PathBuf>, a: StatusArgs) -> anyhow::Result<()> {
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
        user,
        exe: std::env::current_exe()?,
        config,
        listen: a.ecoute.to_string(),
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
