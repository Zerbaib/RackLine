//! Accès à MariaDB.
//!
//! Les requêtes sont écrites à la main (`sqlx::query`) : aucune base n'est
//! nécessaire pour compiler. Les migrations sont embarquées dans le binaire
//! et appliquées à chaque connexion.

mod categories;
mod hosts;
mod known_hosts;
mod secrets;
mod vault_meta;

pub use known_hosts::HostKeyStatus;
pub use secrets::{AAD_CREDENTIAL, AAD_SSH_KEY, AAD_WG_KEY};

use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions};

use crate::{Error, Result};

/// Migrations embarquées (`crates/core/migrations`).
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Connexion à la base Rackline.
#[derive(Debug, Clone)]
pub struct Db {
    pool: MySqlPool,
}

impl Db {
    /// Se connecte et applique les migrations en attente.
    pub async fn connect(
        host: &str,
        port: u16,
        user: &str,
        password: &str,
        name: &str,
    ) -> Result<Self> {
        let opts = MySqlConnectOptions::new()
            .host(host)
            .port(port)
            .username(user)
            .password(password)
            .database(name)
            .charset("utf8mb4");
        let pool = MySqlPoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await?;
        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    /// Se connecte avec une URL `mysql://…` (tests, outils).
    pub async fn connect_url(url: &str) -> Result<Self> {
        let pool = MySqlPoolOptions::new()
            .max_connections(4)
            .connect(url)
            .await?;
        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    /// Applique les migrations en attente.
    pub async fn migrate(&self) -> Result<()> {
        MIGRATOR
            .run(&self.pool)
            .await
            .map_err(|e| Error::Db(e.to_string()))
    }

    /// Pool sous-jacent.
    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// Ferme proprement les connexions.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        match e {
            sqlx::Error::RowNotFound => Error::NotFound("ligne absente".into()),
            other => Error::Db(other.to_string()),
        }
    }
}

/// Outils de test : chaque test a sa propre base jetable.
///
/// Les tests MariaDB ne tournent que si `RACKLINE_TEST_DB_URL` est défini,
/// par exemple `mysql://rackline:motdepasse@127.0.0.1:3306`. L'utilisateur
/// doit pouvoir créer les bases `rackline_t_*`.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub async fn test_db() -> Option<Db> {
        let base = std::env::var("RACKLINE_TEST_DB_URL").ok()?;
        let base = base.trim_end_matches('/');
        let name = format!(
            "rackline_t_{}",
            hex::encode(crate::vault::random_bytes::<6>().unwrap())
        );
        let admin = MySqlPoolOptions::new()
            .max_connections(1)
            .connect(base)
            .await
            .unwrap();
        sqlx::query(&format!("CREATE DATABASE `{name}`"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
        Some(Db::connect_url(&format!("{base}/{name}")).await.unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::testing::test_db;

    #[tokio::test]
    async fn migrations_apply() {
        let Some(db) = test_db().await else { return };
        let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM categories")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(n.0, 0);
        db.migrate().await.unwrap();
    }
}
