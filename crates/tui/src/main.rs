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
    #[arg(long, env = "RACKLINE_CONFIG")]
    config: Option<PathBuf>,
}

fn main() -> std::process::ExitCode {
    let args = Args::parse();
    let path = args.config.unwrap_or_else(Config::default_path);
    let rt = tokio::runtime::Runtime::new().expect("runtime tokio");
    match rt.block_on(tui::run(&path)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rackline : {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
