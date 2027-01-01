//! `rackline` (alias `rl`) : gestionnaire de connexions SSH en interface
//! terminal.

mod tui;

use std::path::PathBuf;

use clap::Parser;
use rackline_core::config::Config;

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
    /// disque, charge et réseau.
    Status,
}

fn main() -> std::process::ExitCode {
    let args = Args::parse();
    let rt = tokio::runtime::Runtime::new().expect("runtime tokio");
    let path = args.config.unwrap_or_else(Config::default_path);
    let res = match args.command {
        None => rt.block_on(tui::run(&path)),
        Some(Command::Status) => rt.block_on(tui::run_status(&path)),
    };
    match res {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rackline : {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
