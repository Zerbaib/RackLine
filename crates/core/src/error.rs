//! Erreurs communes du cœur.

use thiserror::Error;

/// Résultat utilisé dans tout le cœur.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Erreur du cœur de Rackline.
///
/// Les messages ne contiennent jamais de secret.
#[derive(Debug, Error)]
pub enum Error {
    /// Erreur d'entrée/sortie (fichier de configuration, socket...).
    #[error("entrée/sortie : {0}")]
    Io(#[from] std::io::Error),

    /// Configuration locale invalide ou absente.
    #[error("configuration : {0}")]
    Config(String),

    /// Erreur MariaDB.
    #[error("base de données : {0}")]
    Db(String),

    /// Base MariaDB injoignable (réseau, délai dépassé, serveur arrêté).
    /// Rackline bascule alors sur son cache.
    #[error("base hors ligne : {0}")]
    Offline(String),

    /// Hôte ou instance d'un autre site injoignable.
    #[error("lien entre sites : {0}")]
    Lien(String),

    /// Élément introuvable (hôte, catégorie, identifiant...).
    #[error("introuvable : {0}")]
    NotFound(String),

    /// Erreur cryptographique (le message ne contient aucun secret).
    #[error("chiffrement : {0}")]
    Crypto(String),

    /// Mot de passe maître incorrect.
    #[error("mot de passe maître incorrect")]
    BadPassword,

    /// Le coffre est verrouillé.
    #[error("coffre verrouillé : saisissez le mot de passe maître")]
    Locked,

    /// Donnée invalide fournie par l'utilisateur.
    #[error("invalide : {0}")]
    Invalid(String),

    /// Échec de connexion ou de session SSH.
    #[error("SSH : {0}")]
    Ssh(String),

    /// L'hôte présente une clé différente de celle enregistrée : connexion
    /// refusée (attaque possible ou hôte réinstallé).
    #[error(
        "empreinte SSH changée ({0}) : connexion refusée. Si l'hôte a été réinstallé, oubliez l'ancienne empreinte (touche o) puis reconnectez-vous"
    )]
    HostKeyChanged(String),
}
