//! `rackline` (alias `rl`) : gestionnaire de connexions SSH en ligne de
//! commande.

mod cmd;
mod output;
mod session;
mod tui;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// Gestionnaire de connexions SSH : hôtes, catégories, coffre chiffré.
#[derive(Debug, Parser)]
#[command(name = "rackline", version, about, propagate_version = true)]
pub struct Cli {
    /// Fichier de configuration (défaut : ~/.config/rackline/config.toml).
    #[arg(long, global = true, env = "RACKLINE_CONFIG")]
    pub config: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Configure l'accès à MariaDB et crée le coffre.
    Init(cmd::init::InitArgs),
    /// Déverrouille le coffre pour les commandes suivantes.
    Unlock {
        /// Durée avant verrouillage, en minutes (défaut : configuration).
        #[arg(long)]
        minutes: Option<u32>,
    },
    /// Verrouille le coffre (oublie les clés).
    Lock,
    /// État du coffre, de la base et du tunnel.
    Status,
    /// Liste les hôtes, en arbre.
    Ls {
        /// Catégorie à afficher (`Homelab/Réseau`).
        category: Option<String>,
        /// Filtre sur le nom, l'adresse, le type ou les notes.
        #[arg(short, long)]
        search: Option<String>,
    },
    /// Affiche la fiche d'un hôte.
    Show { host: String },
    /// Ajoute un hôte.
    Add(cmd::hosts::AddArgs),
    /// Modifie un hôte.
    Edit(cmd::hosts::EditArgs),
    /// Supprime un hôte.
    Rm {
        host: String,
        /// Ne pas demander de confirmation.
        #[arg(short, long)]
        yes: bool,
    },
    /// Déplace un hôte dans une catégorie (`/` pour la racine).
    Mv { host: String, category: String },
    /// Gère les catégories.
    #[command(subcommand)]
    Cat(cmd::categories::CatCommand),
    /// Gère les identifiants (utilisateur + mot de passe).
    #[command(subcommand)]
    Cred(cmd::secrets::CredCommand),
    /// Gère les clés SSH.
    #[command(subcommand)]
    Key(cmd::secrets::KeyCommand),
    /// Active, désactive ou règle le tunnel WireGuard.
    #[command(subcommand)]
    Tunnel(cmd::tunnel::TunnelCommand),
    /// Lance l'interface terminal.
    Tui,
    /// Agent interne (lancé par `unlock`).
    #[command(hide = true)]
    Agent {
        #[arg(long)]
        minutes: u32,
    },
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let rt = tokio::runtime::Runtime::new().expect("runtime tokio");
    match rt.block_on(cmd::run(cli)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rackline : {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
