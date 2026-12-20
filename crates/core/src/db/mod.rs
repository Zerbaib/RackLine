//! Accès à MariaDB.
//!
//! Les requêtes sont écrites à la main (`sqlx::query`) : aucune base n'est
//! nécessaire pour compiler. Les migrations sont embarquées dans le binaire
//! et appliquées à chaque connexion.

mod categories;
mod hosts;
mod known_hosts;
mod secrets;
mod statut;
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
        let pool = Self::options().connect_with(opts).await?;
        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    /// Se connecte avec des options déjà prêtes (bases de comptes du
    /// serveur RackLine) et applique les migrations.
    pub async fn connect_with(opts: MySqlConnectOptions) -> Result<Self> {
        let pool = Self::options()
            .connect_with(opts.charset("utf8mb4"))
            .await?;
        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    /// Prépare la connexion sans joindre la base (lancement hors ligne) :
    /// elle sera ouverte à la première requête.
    pub fn lazy(host: &str, port: u16, user: &str, password: &str, name: &str) -> Self {
        let opts = MySqlConnectOptions::new()
            .host(host)
            .port(port)
            .username(user)
            .password(password)
            .database(name)
            .charset("utf8mb4");
        Self {
            pool: Self::options().connect_lazy_with(opts),
        }
    }

    /// Délai court : une base tombée doit être vue vite pour basculer sur
    /// le cache.
    fn options() -> MySqlPoolOptions {
        MySqlPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(std::time::Duration::from_secs(5))
    }

    /// Vérifie que la base répond.
    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(self.pool()).await?;
        Ok(())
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
            sqlx::Error::Io(_)
            | sqlx::Error::Tls(_)
            | sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::WorkerCrashed => Error::Offline(e.to_string()),
            other => Error::Db(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::test_db;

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

#[cfg(test)]
mod more_tests {
    use crate::Error;
    use crate::model::NewHost;
    use crate::testing::test_db;
    use crate::vault::{KdfParams, VaultMeta};

    #[tokio::test]
    async fn error_paths() {
        let Some(db) = test_db().await else { return };
        // Catégories
        assert!(matches!(db.category(999).await, Err(Error::NotFound(_))));
        assert!(matches!(
            db.create_category(None, "  ").await,
            Err(Error::Invalid(_))
        ));
        let a = db.create_category(None, "A").await.unwrap();
        assert!(matches!(
            db.rename_category(a.id, "").await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            db.rename_category(999, "x").await,
            Err(Error::NotFound(_))
        ));
        assert!(matches!(
            db.move_category(a.id, Some(999)).await,
            Err(Error::NotFound(_))
        ));
        let b = db.create_category(Some(a.id), "B").await.unwrap();
        db.move_category(b.id, None).await.unwrap();
        assert_eq!(db.category(b.id).await.unwrap().parent_id, None);
        db.set_category_position(b.id, 7).await.unwrap();
        assert_eq!(db.category(b.id).await.unwrap().position, 7);
        assert!(matches!(
            db.shift_category(999, 1).await,
            Err(Error::NotFound(_))
        ));
        assert!(matches!(
            db.delete_category(999).await,
            Err(Error::NotFound(_))
        ));

        // Hôtes
        let bad = |name: &str, addr: &str, port: u16| NewHost {
            name: name.into(),
            address: addr.into(),
            port,
            ..Default::default()
        };
        for h in [
            bad("", "1.1.1.1", 22),
            bad("x", " ", 22),
            bad("x", "1.1.1.1", 0),
        ] {
            assert!(matches!(db.create_host(&h).await, Err(Error::Invalid(_))));
        }
        assert!(matches!(db.host(999).await, Err(Error::NotFound(_))));
        assert!(matches!(
            db.host_by_name("zzz").await,
            Err(Error::NotFound(_))
        ));
        assert!(matches!(db.delete_host(999).await, Err(Error::NotFound(_))));
        let h = db.create_host(&bad("h", "1.1.1.1", 22)).await.unwrap();
        db.move_host(h.id, Some(a.id)).await.unwrap();
        assert_eq!(db.host(h.id).await.unwrap().category_id, Some(a.id));
        db.trust_host_key(h.id, "ssh-ed25519", "SHA256:x")
            .await
            .unwrap();
        assert_eq!(
            db.known_hosts(h.id).await.unwrap()[0].fingerprint,
            "SHA256:x"
        );

        // Secrets
        let (_, key) = VaultMeta::create(b"pw", KdfParams::insecure_for_tests()).unwrap();
        assert!(matches!(db.credential(999).await, Err(Error::NotFound(_))));
        assert!(matches!(db.ssh_key(999).await, Err(Error::NotFound(_))));
        let id = db
            .create_wg_profile(&key, "p", "10.0.0.2/32", "k", "pub", "e:1", "0.0.0.0/0")
            .await
            .unwrap();
        db.delete_wg_profile(id).await.unwrap();
        assert!(db.wg_profiles().await.unwrap().is_empty());
        let kid = db
            .create_ssh_key(&key, "k", "t", "pub", "priv")
            .await
            .unwrap();
        assert_eq!(db.ssh_key(kid).await.unwrap().name, "k");

        // Erreurs sqlx
        assert!(matches!(
            Error::from(sqlx::Error::RowNotFound),
            Error::NotFound(_)
        ));
        assert!(matches!(
            Error::from(sqlx::Error::PoolClosed),
            Error::Offline(_)
        ));
        assert!(matches!(
            Error::from(sqlx::Error::Protocol("x".into())),
            Error::Db(_)
        ));
        db.close().await;
        assert!(matches!(db.hosts().await, Err(Error::Offline(_))));
        assert!(matches!(db.ping().await, Err(Error::Offline(_))));
    }

    #[tokio::test]
    async fn connect_errors() {
        let Some(base) = crate::testing::server_url() else {
            return;
        };
        let p = crate::testing::parse_server_url(&base).unwrap();
        let err = super::Db::connect(&p.host, p.port, &p.user, "mauvais-mot-de-passe", "x").await;
        assert!(matches!(err, Err(Error::Db(_))));
        assert!(
            super::Db::connect_url("mysql://x@127.0.0.1:1/x")
                .await
                .is_err()
        );
    }
}
