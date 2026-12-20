//! Serveur RackLine (`rl serveur`) : comptes, appareils, accès aux bases.
//!
//! Le serveur tourne sur le LAN, à côté de MariaDB, derrière un reverse
//! proxy HTTPS. Chaque compte a sa propre base (le schéma Rackline
//! habituel) ; l'annuaire ne garde que de quoi authentifier.
//!
//! - [`annuaire`] : comptes, invitations, appareils, journal.

pub mod annuaire;
pub mod operation;
pub mod socle;

pub use annuaire::{Annuaire, Appareil, Compte, Connexion, Evenement};
pub use operation::Operation;
pub use socle::Socle;
