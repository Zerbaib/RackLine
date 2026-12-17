//! Outils de test partagés (bases jetables, configuration de test).
//!
//! Les tests MariaDB ne tournent que si `RACKLINE_TEST_DB_URL` est défini,
//! par exemple `mysql://rackline:motdepasse@127.0.0.1:3306`. L'utilisateur
//! doit pouvoir créer des bases `rackline_t_*`. Sans cette variable, les
//! fonctions rendent `None` et les tests concernés s'arrêtent tôt.

use std::path::{Path, PathBuf};

use sqlx::mysql::MySqlPoolOptions;

use crate::config::Config;
use crate::db::Db;
use crate::vault::KdfParams;

/// URL du serveur de test, sans base.
pub fn server_url() -> Option<String> {
    std::env::var("RACKLINE_TEST_DB_URL")
        .ok()
        .map(|u| u.trim_end_matches('/').to_owned())
}

/// Crée une base vide et rend son nom.
pub async fn create_database() -> Option<String> {
    let base = server_url()?;
    let name = format!(
        "rackline_t_{}",
        hex::encode(crate::vault::random_bytes::<6>().ok()?)
    );
    let admin = MySqlPoolOptions::new()
        .max_connections(1)
        .connect(&base)
        .await
        .expect("serveur MariaDB de test injoignable");
    sqlx::query(&format!("CREATE DATABASE `{name}`"))
        .execute(&admin)
        .await
        .expect("création de la base de test");
    admin.close().await;
    Some(name)
}

/// Base jetable, migrations appliquées.
pub async fn test_db() -> Option<Db> {
    let base = server_url()?;
    let name = create_database().await?;
    Some(
        Db::connect_url(&format!("{base}/{name}"))
            .await
            .expect("connexion de test"),
    )
}

/// Éléments d'une URL `mysql://utilisateur:motdepasse@hôte:port`.
#[derive(Debug, PartialEq, Eq)]
pub struct ServerParts {
    pub user: String,
    pub password: String,
    pub host: String,
    pub port: u16,
}

/// Découpe l'URL du serveur de test.
pub fn parse_server_url(url: &str) -> Option<ServerParts> {
    let rest = url
        .strip_prefix("mysql://")
        .or_else(|| url.strip_prefix("mariadb://"))?;
    let (userinfo, hostport) = rest.rsplit_once('@')?;
    let (user, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
    let hostport = hostport.trim_end_matches('/');
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (hostport, 3306),
    };
    Some(ServerParts {
        user: user.to_owned(),
        password: password.to_owned(),
        host: host.to_owned(),
        port,
    })
}

/// Écrit dans `dir` une configuration qui pointe vers une base jetable,
/// protégée par `master` (Argon2 allégé pour les tests).
pub async fn test_config(dir: &Path, master: &str) -> Option<PathBuf> {
    let parts = parse_server_url(&server_url()?)?;
    let name = create_database().await?;
    let mut config = Config::default();
    config.database.host = parts.host;
    config.database.port = parts.port;
    config.database.user = parts.user;
    config.database.name = name;
    let key = config
        .unlock_local_with(master.as_bytes(), KdfParams::insecure_for_tests())
        .ok()?;
    config.set_db_password(&key, &parts.password).ok()?;
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join("config.toml");
    config.save(&path).ok()?;
    Some(path)
}

/// Dossier temporaire unique pour un test.
pub fn temp_dir(tag: &str) -> PathBuf {
    let id = hex::encode(crate::vault::random_bytes::<6>().unwrap_or_default());
    std::env::temp_dir().join(format!("rackline-{tag}-{id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_url() {
        assert_eq!(
            parse_server_url("mysql://u:p@h:3307").unwrap(),
            ServerParts {
                user: "u".into(),
                password: "p".into(),
                host: "h".into(),
                port: 3307
            }
        );
        assert_eq!(parse_server_url("mysql://root@db/").unwrap().port, 3306);
        assert!(parse_server_url("postgres://x@y").is_none());
        assert!(parse_server_url("mysql://u:p@h:abc").is_none());
    }
}
