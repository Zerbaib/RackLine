//! `rackline-relais` : service à installer sur le serveur de la base, qui
//! relie entre elles des instances de Rackline qui ne peuvent parler qu'à
//! lui.

use std::net::SocketAddr;

use clap::Parser;
use rackline_core::lien::relayeur;

/// Relais entre les sites Rackline : il transporte du SSH déjà chiffré, sans
/// mot de passe ni accès à la base.
#[derive(Debug, Parser)]
#[command(name = "rackline-relais", version, about)]
struct Args {
    /// Adresse et port d'écoute.
    #[arg(long, env = "RACKLINE_RELAIS_ECOUTE", default_value_t = SocketAddr::from(([0, 0, 0, 0], relayeur::PORT)))]
    ecoute: SocketAddr,
}

fn main() -> std::process::ExitCode {
    let args = Args::parse();
    let rt = tokio::runtime::Runtime::new().expect("runtime tokio");
    println!("rackline-relais : écoute sur {}", args.ecoute);
    match rt.block_on(relayeur::lancer(args.ecoute)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rackline-relais : {} : {e}", args.ecoute);
            std::process::ExitCode::FAILURE
        }
    }
}
