//! Serveur RackLine (`rl serveur`) : comptes, appareils, accès aux bases.
//!
//! Le serveur tourne sur le LAN, à côté de MariaDB, derrière un reverse
//! proxy HTTPS. Chaque compte a sa propre base (le schéma Rackline
//! habituel) ; l'annuaire ne garde que de quoi authentifier.
//!
//! - [`annuaire`] : comptes, invitations, appareils, journal ;
//! - [`operation`] : écritures demandées par un poste sur la base de son compte ;
//! - [`socle`] : configuration locale, tunnel et annuaire du serveur ;
//! - [`client`] : côté poste, connexion au serveur, base et écritures ;
//! - [`relais`] : côté poste, ports locaux reliés aux hôtes par le serveur.

pub mod annuaire;
pub mod client;
pub mod operation;
pub mod relais;
pub mod socle;

pub use annuaire::{Annuaire, Appareil, Compte, Connexion, Evenement};
pub use client::{ClientServeur, Ouverture};
pub use operation::Operation;
pub use relais::Relais;
pub use socle::Socle;
