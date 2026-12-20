//! Ce dont `rl serveur` a besoin pour tourner : l'annuaire et, si le
//! tunnel est activé, WireGuard pour joindre la base et les hôtes.
//!
//! Le serveur reprend la configuration locale habituelle
//! (`config.toml`) : accès MariaDB et tunnel, protégés par le mot de passe
//! du coffre local. La base nommée dans `[database]` n'est pas utilisée :
//! l'annuaire vit dans `rackline_serveur` et chaque compte dans sa base.

use std::path::Path;

use sqlx::mysql::MySqlConnectOptions;

use super::annuaire::{Annuaire, BASE_ANNUAIRE, PREFIXE_COMPTES};
use crate::Result;
use crate::config::Config;
use crate::tunnel::Tunnel;
use crate::workspace::{mount_tunnel, route};

/// Annuaire ouvert et tunnel monté.
pub struct Socle {
    pub annuaire: Annuaire,
    tunnel: Option<Tunnel>,
}

impl std::fmt::Debug for Socle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Socle")
            .field("tunnel", &self.tunnel.is_some())
            .finish_non_exhaustive()
    }
}

impl Socle {
    /// Ouvre la configuration locale, monte le tunnel s'il est activé et
    /// ouvre l'annuaire.
    pub async fn ouvrir(config_path: &Path, mot_de_passe: &str) -> Result<Self> {
        let mut config = Config::load(config_path)?;
        let neuf = config.vault.local.is_none();
        let local = config.unlock_local(mot_de_passe.as_bytes())?;
        if neuf {
            config.save(config_path)?;
        }
        let tunnel = mount_tunnel(&config, &local).await?;
        let d = &config.database;
        let mdp = config.db_password(&local)?;
        let (hote, port) = route(tunnel.as_ref(), &d.host, d.port).await?;
        let opts = MySqlConnectOptions::new()
            .host(&hote)
            .port(port)
            .username(&d.user)
            .password(&mdp)
            .charset("utf8mb4");
        let annuaire = Annuaire::ouvrir(opts, BASE_ANNUAIRE, PREFIXE_COMPTES).await?;
        Ok(Self { annuaire, tunnel })
    }

    /// Socle sans tunnel autour d'un annuaire déjà ouvert (tests).
    pub fn avec_annuaire(annuaire: Annuaire) -> Self {
        Self {
            annuaire,
            tunnel: None,
        }
    }

    /// Tunnel monté ?
    pub fn tunnel_actif(&self) -> bool {
        self.tunnel.is_some()
    }

    /// Adresse et port où joindre `adresse:port` (à travers le tunnel s'il
    /// mène à cette adresse).
    pub async fn joindre(&self, adresse: &str, port: u16) -> Result<(String, u16)> {
        route(self.tunnel.as_ref(), adresse, port).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ouverture_depuis_la_configuration() {
        let dir = crate::testing::temp_dir("socle");
        let Some(path) = crate::testing::test_config(&dir, "maitre-local").await else {
            return;
        };
        // Mauvais mot de passe du coffre local.
        assert!(Socle::ouvrir(&path, "faux").await.is_err());
        let s = Socle::ouvrir(&path, "maitre-local").await.unwrap();
        assert!(!s.tunnel_actif());
        assert!(format!("{s:?}").contains("tunnel: false"));
        s.annuaire.nombre_de_comptes().await.unwrap();
        // Sans tunnel, l'adresse est rendue telle quelle.
        assert_eq!(
            s.joindre("10.1.2.3", 22).await.unwrap(),
            ("10.1.2.3".to_owned(), 22)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn socle_de_test() {
        let Some(a) = crate::testing::test_annuaire().await else {
            return;
        };
        let s = Socle::avec_annuaire(a);
        assert!(!s.tunnel_actif());
    }
}
