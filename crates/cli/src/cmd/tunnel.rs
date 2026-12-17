//! `rackline tunnel …` : réglage du tunnel WireGuard optionnel.

use std::path::Path;

use anyhow::Result;
use clap::Subcommand;
use rackline_core::config::Config;

use crate::session;

#[derive(Debug, Subcommand)]
pub enum TunnelCommand {
    /// Active le tunnel : la base et les sessions SSH passent par WireGuard.
    On,
    /// Désactive le tunnel : connexion directe (appli sur le LAN).
    Off,
    /// Règle le profil WireGuard local.
    Set {
        /// Adresse dans le tunnel (`10.66.0.2`).
        #[arg(long)]
        address: Option<String>,
        /// Clé publique du pair.
        #[arg(long)]
        peer: Option<String>,
        /// `hôte:port` du pair.
        #[arg(long)]
        endpoint: Option<String>,
        /// Réseaux joints par le tunnel.
        #[arg(long)]
        allowed_ips: Option<String>,
        /// Keepalive en secondes.
        #[arg(long)]
        keepalive: Option<u16>,
        /// Demande et enregistre la clé privée (chiffrée).
        #[arg(long)]
        private_key: bool,
    },
}

pub async fn run(path: &Path, c: TunnelCommand) -> Result<()> {
    let mut config = Config::load(path)?;
    match c {
        TunnelCommand::On => {
            config.tunnel.enabled = true;
            println!("Tunnel WireGuard activé.");
        }
        TunnelCommand::Off => {
            config.tunnel.enabled = false;
            println!("Tunnel WireGuard désactivé : connexion directe.");
        }
        TunnelCommand::Set {
            address,
            peer,
            endpoint,
            allowed_ips,
            keepalive,
            private_key,
        } => {
            let t = &mut config.tunnel;
            if let Some(v) = address {
                t.address = v;
            }
            if let Some(v) = peer {
                t.peer_public_key = v;
            }
            if let Some(v) = endpoint {
                t.endpoint = v;
            }
            if let Some(v) = allowed_ips {
                t.allowed_ips = v;
            }
            if let Some(v) = keepalive {
                t.keepalive = v;
            }
            if private_key {
                let master = session::ask_master_password("Mot de passe maître : ")?;
                let key = config.unlock_local(master.as_bytes())?;
                let pk =
                    zeroize::Zeroizing::new(rpassword::prompt_password("Clé privée WireGuard : ")?);
                config.set_wg_private_key(&key, pk.trim())?;
            }
            println!("Profil WireGuard enregistré.");
        }
    }
    config.save(path)?;
    Ok(())
}
