//! Cœur partagé de Rackline.
//!
//! Ce crate regroupe tout ce qui est commun à la GUI, à la CLI et à la TUI :
//! le modèle de données, le coffre chiffré, l'accès à MariaDB, le tunnel
//! WireGuard optionnel, le client SSH et la collecte des métriques.

pub mod backup;
pub mod base;
pub mod batch;
pub mod cache;
pub mod compte;
pub mod config;
pub mod db;
pub mod error;
pub mod import;
pub mod metrics;
pub mod model;
pub mod poste;
pub mod serveur;
pub mod sftp;
pub mod ssh;
pub mod statut;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod tree;
pub mod tunnel;
pub mod vault;
pub mod workspace;

pub use error::{Error, Result};

/// Version de Rackline, reprise du `Cargo.toml` du workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
