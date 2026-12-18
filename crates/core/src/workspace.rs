//! Espace de travail : configuration + coffre + base, prêts à l'emploi.
//!
//! C'est le point d'entrée commun de la CLI, de la TUI et de la GUI :
//!
//! 1. le mot de passe maître ouvre le coffre local (mot de passe MariaDB,
//!    clé WireGuard) ;
//! 2. si le tunnel est activé, il est monté (sinon connexion directe) ;
//!    MariaDB et les hôtes dans AllowedIPs sont alors joints à travers lui ;
//! 3. connexion à MariaDB, migrations ;
//! 4. le même mot de passe ouvre le coffre de la base (créé au premier
//!    lancement).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::db::Db;
use crate::tree::Tree;
use crate::tunnel::{Settings, Status, Tunnel};
use crate::vault::{MasterKey, VaultMeta};
use crate::{Error, Result};

/// Clés dérivées du mot de passe maître.
#[derive(Debug, Clone)]
struct Keys {
    /// Clé du coffre local (fichier de configuration).
    local: MasterKey,
    /// Clé du coffre de la base.
    db: MasterKey,
}

/// Espace de travail ouvert.
#[derive(Debug)]
pub struct Workspace {
    pub config: Config,
    pub config_path: PathBuf,
    pub db: Db,
    keys: Keys,
    /// Tunnel WireGuard monté à l'ouverture, s'il est activé.
    tunnel: Option<Tunnel>,
}

impl Workspace {
    /// Dérive les deux clés à partir du mot de passe maître et se connecte.
    pub async fn open(config_path: &Path, password: &str) -> Result<Self> {
        let mut config = Config::load(config_path)?;
        let had_local = config.vault.local.is_some();
        let local = config.unlock_local(password.as_bytes())?;
        if !had_local {
            config.save(config_path)?;
        }
        let (db, tunnel) = connect(&config, &local).await?;
        let db_key = match db.vault_meta().await? {
            Some(meta) => meta.unlock(password.as_bytes())?,
            None => {
                // Mêmes paramètres Argon2 que le coffre local.
                let params = config
                    .vault
                    .local
                    .as_ref()
                    .map(|m| m.params)
                    .unwrap_or_default();
                let (meta, key) = VaultMeta::create(password.as_bytes(), params)?;
                db.save_vault_meta(&meta).await?;
                key
            }
        };
        Ok(Self {
            config,
            config_path: config_path.to_owned(),
            db,
            keys: Keys { local, db: db_key },
            tunnel,
        })
    }

    /// Clé du coffre de la base.
    pub fn key(&self) -> &MasterKey {
        &self.keys.db
    }

    /// Clé du coffre local (mot de passe MariaDB, clé WireGuard).
    pub fn local_key(&self) -> &MasterKey {
        &self.keys.local
    }

    /// État du tunnel WireGuard (`None` : connexion directe).
    pub fn tunnel_status(&self) -> Option<Status> {
        self.tunnel.as_ref().map(Tunnel::status)
    }

    /// Clé publique WireGuard de Rackline (à déclarer chez le pair), si
    /// une clé privée est enregistrée.
    pub fn wg_public_key(&self) -> Option<String> {
        let private = self.config.wg_private_key(&self.keys.local).ok()?;
        crate::tunnel::public_key(&private).ok()
    }

    /// Enregistre la clé privée WireGuard (chiffrée). `générer` crée une
    /// nouvelle paire de clés.
    pub fn set_wg_private_key(&mut self, value: &str) -> Result<()> {
        let value = value.trim();
        let private = if value == "générer" {
            crate::tunnel::generate_keypair()?.0
        } else {
            crate::tunnel::parse_key(value)?;
            zeroize::Zeroizing::new(value.to_owned())
        };
        self.config.set_wg_private_key(&self.keys.local, &private)
    }

    /// Enregistre la configuration locale.
    pub fn save_config(&self) -> Result<()> {
        self.config.save(&self.config_path)
    }

    /// Arbre des catégories et des hôtes.
    pub async fn tree(&self) -> Result<Tree> {
        let (cats, hosts) = tokio::try_join!(self.db.categories(), self.db.hosts())?;
        Ok(Tree::build(&cats, &hosts))
    }

    /// Paramètres de connexion SSH d'un hôte : la clé SSH d'abord, puis le
    /// mot de passe de l'identifiant. Sans identifiant, l'utilisateur est
    /// `root`.
    pub async fn ssh_target(&self, host: &crate::model::Host) -> Result<crate::ssh::Target> {
        use crate::ssh::Auth;
        let mut auth = Vec::new();
        let mut user = "root".to_owned();
        if let Some(id) = host.ssh_key_id {
            auth.push(Auth::Key(
                self.db.ssh_key(id).await?.private_key(&self.keys.db)?,
            ));
        }
        if let Some(id) = host.credential_id {
            let c = self.db.credential(id).await?;
            auth.push(Auth::Password(c.secret(&self.keys.db)?));
            user = c.username;
        }
        if auth.is_empty() {
            return Err(Error::Invalid(format!(
                "aucun identifiant ni clé SSH pour {}",
                host.name
            )));
        }
        let (address, port) = route(self.tunnel.as_ref(), &host.address, host.port).await?;
        Ok(crate::ssh::Target {
            address,
            port,
            user,
            auth,
        })
    }

    /// Ouvre un shell SSH sur l'hôte. Au premier contact, l'empreinte est
    /// enregistrée et rendue ; ensuite elle doit correspondre.
    pub async fn open_shell(
        &self,
        host: &crate::model::Host,
        cols: u16,
        rows: u16,
    ) -> Result<(crate::ssh::Shell, Option<crate::ssh::HostKey>)> {
        let target = self.ssh_target(host).await?;
        let known = self.known_keys(host.id).await?;
        let (shell, key) = crate::ssh::open_shell(&target, &known, cols, rows).await?;
        if known.is_empty() {
            self.db
                .trust_host_key(host.id, &key.key_type, &key.fingerprint)
                .await?;
            return Ok((shell, Some(key)));
        }
        Ok((shell, None))
    }

    /// Ouvre une session SFTP sur l'hôte, avec la même vérification
    /// d'empreinte qu'un shell.
    pub async fn open_sftp(
        &self,
        host: &crate::model::Host,
    ) -> Result<(crate::sftp::Sftp, Option<crate::ssh::HostKey>)> {
        let target = self.ssh_target(host).await?;
        let known = self.known_keys(host.id).await?;
        let (sftp, key) = crate::sftp::open(&target, &known).await?;
        if known.is_empty() {
            self.db
                .trust_host_key(host.id, &key.key_type, &key.fingerprint)
                .await?;
            return Ok((sftp, Some(key)));
        }
        Ok((sftp, None))
    }

    /// Prépare la lecture des métriques d'un hôte : les secrets sont
    /// déchiffrés maintenant, la connexion se fait dans la tâche rendue
    /// (qui ne garde pas l'espace de travail : on peut la lancer en fond).
    pub async fn metrics_job(
        &self,
        host: &crate::model::Host,
    ) -> Result<
        impl std::future::Future<Output = Result<crate::metrics::RemoteMetrics>>
        + Send
        + 'static
        + use<>,
    > {
        let target = self.ssh_target(host).await?;
        let known = self.known_keys(host.id).await?;
        let (db, id, kind) = (self.db.clone(), host.id, host.kind);
        Ok(async move {
            let (m, key) = crate::metrics::collect(&target, &known, kind).await?;
            if known.is_empty() {
                db.trust_host_key(id, &key.key_type, &key.fingerprint)
                    .await?;
            }
            Ok(m)
        })
    }

    /// Lance `command` sur `hosts`, au plus `parallel` à la fois, chacune
    /// limitée à `timeout`. Les hôtes sans identifiant échouent tout de
    /// suite ; les autres sont relevés dans une tâche de fond.
    pub async fn run_batch(
        &self,
        hosts: &[crate::model::Host],
        command: &str,
        parallel: usize,
        timeout: std::time::Duration,
    ) -> crate::batch::Batch {
        use crate::batch::{Batch, Event, HostRun, RunState};
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut runs = Vec::new();
        let mut jobs = Vec::new();
        for h in hosts {
            runs.push(HostRun {
                id: h.id,
                name: h.name.clone(),
                state: RunState::Queued,
                output: String::new(),
                started: None,
                clean: Default::default(),
                duration: None,
            });
            let prepared = match self.ssh_target(h).await {
                Ok(t) => self.known_keys(h.id).await.map(|k| (t, k)),
                Err(e) => Err(e),
            };
            match prepared {
                Ok((target, known)) => jobs.push((h.id, target, known)),
                Err(e) => {
                    let _ = tx.send(Event::Finished(
                        h.id,
                        Err(e.to_string()),
                        std::time::Instant::now(),
                    ));
                }
            }
        }
        let (db, cmd) = (self.db.clone(), command.to_owned());
        let task = tokio::spawn(async move {
            let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(parallel.max(1)));
            let mut set = tokio::task::JoinSet::new();
            for (id, target, known) in jobs {
                let Ok(permit) = sem.clone().acquire_owned().await else {
                    break;
                };
                let (tx, db, cmd) = (tx.clone(), db.clone(), cmd.clone());
                set.spawn(async move {
                    let _permit = permit;
                    let _ = tx.send(Event::Started(id, std::time::Instant::now()));
                    let out = tx.clone();
                    let res = crate::ssh::run(&target, &known, &cmd, timeout, move |s| {
                        let _ = out.send(Event::Output(id, s));
                    })
                    .await;
                    let res = match res {
                        Ok((code, key)) => {
                            if known.is_empty() {
                                let _ =
                                    db.trust_host_key(id, &key.key_type, &key.fingerprint).await;
                            }
                            Ok(code)
                        }
                        Err(e) => Err(e.to_string()),
                    };
                    let _ = tx.send(Event::Finished(id, res, std::time::Instant::now()));
                });
            }
            while set.join_next().await.is_some() {}
        });
        Batch::new(command.to_owned(), parallel, timeout, runs, rx, Some(task))
    }

    async fn known_keys(&self, host_id: crate::model::Id) -> Result<Vec<crate::ssh::HostKey>> {
        Ok(self
            .db
            .known_hosts(host_id)
            .await?
            .into_iter()
            .map(|k| crate::ssh::HostKey {
                key_type: k.key_type,
                fingerprint: k.fingerprint,
            })
            .collect())
    }

    /// Trouve un hôte par nom exact, sinon par début de nom s'il est unique.
    pub async fn find_host(&self, name: &str) -> Result<crate::model::Host> {
        if let Ok(h) = self.db.host_by_name(name).await {
            return Ok(h);
        }
        let lower = name.to_lowercase();
        let found: Vec<_> = self
            .db
            .hosts()
            .await?
            .into_iter()
            .filter(|h| h.name.to_lowercase().starts_with(&lower))
            .collect();
        match found.len() {
            1 => Ok(found.into_iter().next().unwrap()),
            0 => Err(Error::NotFound(format!("hôte « {name} »"))),
            _ => Err(Error::Invalid(format!(
                "« {name} » est ambigu : {}",
                found
                    .iter()
                    .map(|h| h.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }
}

/// Monte le tunnel s'il est activé, puis se connecte à MariaDB (à travers
/// le tunnel si son adresse est dans AllowedIPs).
async fn connect(config: &Config, local: &MasterKey) -> Result<(Db, Option<Tunnel>)> {
    let tunnel = if config.tunnel.enabled {
        let key = config.wg_private_key(local)?;
        Some(Tunnel::start(Settings::from_config(&config.tunnel, &key).await?).await?)
    } else {
        None
    };
    let d = &config.database;
    let password = config.db_password(local)?;
    let (host, port) = route(tunnel.as_ref(), &d.host, d.port).await?;
    let db = Db::connect(&host, port, &d.user, &password, &d.name).await?;
    Ok((db, tunnel))
}

/// Adresse à utiliser pour joindre `address:port` : un port local relayé
/// par le tunnel si l'adresse est dans AllowedIPs, sinon l'adresse telle
/// quelle (connexion directe).
async fn route(tunnel: Option<&Tunnel>, address: &str, port: u16) -> Result<(String, u16)> {
    let Some(t) = tunnel else {
        return Ok((address.to_owned(), port));
    };
    let ip = match address.parse::<Ipv4Addr>() {
        Ok(ip) => Some(ip),
        Err(_) => tokio::net::lookup_host((address, port))
            .await
            .ok()
            .and_then(|mut a| {
                a.find_map(|a| match a.ip() {
                    IpAddr::V4(v) => Some(v),
                    IpAddr::V6(_) => None,
                })
            }),
    };
    match ip {
        Some(ip) if t.routes(ip) => {
            let local = t.forward(SocketAddr::from((ip, port))).await?;
            Ok((Ipv4Addr::LOCALHOST.to_string(), local))
        }
        _ => Ok((address.to_owned(), port)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NewHost;
    use crate::testing;

    #[tokio::test]
    async fn ssh_premier_contact_puis_empreinte_changee() {
        let dir = testing::temp_dir("ws-ssh");
        let Some(path) = testing::test_config(&dir, "maitre").await else {
            return;
        };
        let ws = Workspace::open(&path, "maitre").await.unwrap();
        let srv = testing::ssh_server().await;
        let mut host = ws
            .db
            .create_host(&NewHost {
                name: "srv".into(),
                address: "127.0.0.1".into(),
                port: srv.port,
                ..Default::default()
            })
            .await
            .unwrap();
        // Ni identifiant ni clé : refusé avant toute connexion.
        assert!(matches!(
            ws.open_shell(&host, 80, 24).await,
            Err(Error::Invalid(_))
        ));

        let key = ws.key().clone();
        let cred = ws
            .db
            .create_credential(&key, "c", testing::SSH_USER, testing::SSH_PASSWORD)
            .await
            .unwrap();
        let k = ws
            .db
            .create_ssh_key(
                &key,
                "k",
                "ssh-ed25519",
                "ssh-ed25519 AAAA",
                &srv.client_key,
            )
            .await
            .unwrap();
        host.credential_id = Some(cred);
        host.ssh_key_id = Some(k);
        let target = ws.ssh_target(&host).await.unwrap();
        assert_eq!(target.user, testing::SSH_USER);
        assert_eq!(target.auth.len(), 2);

        let (shell, first) = ws.open_shell(&host, 80, 24).await.unwrap();
        assert_eq!(first, Some(srv.host_key.clone()));
        shell.close();
        let (shell, again) = ws.open_shell(&host, 80, 24).await.unwrap();
        assert_eq!(again, None);
        shell.close();

        // Un autre serveur sur la même fiche : empreinte changée.
        let other = testing::ssh_server().await;
        host.port = other.port;
        assert!(matches!(
            ws.open_shell(&host, 80, 24).await,
            Err(Error::HostKeyChanged(_))
        ));
        ws.db.forget_host_keys(host.id).await.unwrap();
        let (shell, new) = ws.open_shell(&host, 80, 24).await.unwrap();
        assert_eq!(new, Some(other.host_key));
        shell.close();

        // Métriques : empreinte connue, puis premier contact enregistré.
        let m = ws.metrics_job(&host).await.unwrap().await.unwrap();
        assert!(m.version.unwrap().starts_with("Debian"));
        ws.db.forget_host_keys(host.id).await.unwrap();
        ws.metrics_job(&host).await.unwrap().await.unwrap();
        assert_eq!(ws.db.known_hosts(host.id).await.unwrap().len(), 1);
        assert_eq!(ws.tunnel_status(), None);

        // SFTP : empreinte connue, puis premier contact enregistré.
        if testing::sftp_server_bin().is_some() {
            let (sftp, k) = ws.open_sftp(&host).await.unwrap();
            assert_eq!(k, None);
            sftp.close().await;
            ws.db.forget_host_keys(host.id).await.unwrap();
            let (sftp, k) = ws.open_sftp(&host).await.unwrap();
            assert!(k.is_some());
            assert!(sftp.list(&sftp.home).await.unwrap().is_empty());
            sftp.close().await;
        }
    }

    #[tokio::test]
    async fn open_find_and_errors() {
        let dir = testing::temp_dir("ws");
        let Some(path) = testing::test_config(&dir, "maitre").await else {
            return;
        };
        let ws = Workspace::open(&path, "maitre").await.unwrap();
        // Le coffre de la base a été créé et se rouvre.
        assert!(ws.db.vault_meta().await.unwrap().is_some());
        assert!(matches!(
            Workspace::open(&path, "faux").await,
            Err(Error::BadPassword)
        ));
        let ws2 = Workspace::open(&path, "maitre").await.unwrap();
        assert_eq!(ws.key().expose_for_tests(), ws2.key().expose_for_tests());
        assert_ne!(
            ws.key().expose_for_tests(),
            ws.local_key().expose_for_tests()
        );

        for (name, addr) in [
            ("pve1", "10.0.0.1"),
            ("pve2", "10.0.0.2"),
            ("rb5009", "10.0.0.3"),
        ] {
            ws.db
                .create_host(&NewHost {
                    name: name.into(),
                    address: addr.into(),
                    port: 22,
                    ..Default::default()
                })
                .await
                .unwrap();
        }
        assert_eq!(ws.find_host("rb").await.unwrap().name, "rb5009");
        assert_eq!(ws.find_host("PVE1").await.unwrap().name, "pve1");
        assert!(matches!(ws.find_host("pve").await, Err(Error::Invalid(_))));
        assert!(matches!(ws.find_host("zzz").await, Err(Error::NotFound(_))));
        assert_eq!(ws.tree().await.unwrap().uncategorized.len(), 3);
        ws.save_config().unwrap();

        // Clé WireGuard : générée, puis importée ; une valeur invalide est
        // refusée.
        let mut ws = ws;
        assert_eq!(ws.wg_public_key(), None);
        ws.set_wg_private_key("générer").unwrap();
        let pk = ws.wg_public_key().unwrap();
        assert_eq!(crate::tunnel::parse_key(&pk).unwrap().len(), 32);
        let (privee, publique) = crate::tunnel::generate_keypair().unwrap();
        ws.set_wg_private_key(&format!(" {} ", privee.as_str()))
            .unwrap();
        assert_eq!(ws.wg_public_key().unwrap(), publique);
        assert!(ws.set_wg_private_key("pas-une-cle").is_err());
        assert_eq!(ws.wg_public_key().unwrap(), publique);

        // Tunnel activé sans clé privée : refusé.
        let mut c = Config::load(&path).unwrap();
        c.tunnel.enabled = true;
        c.save(&path).unwrap();
        assert!(matches!(
            Workspace::open(&path, "maitre").await,
            Err(Error::Config(_))
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn base_et_ssh_a_travers_le_tunnel() {
        let dir = testing::temp_dir("ws-wg");
        let Some(path) = testing::test_config(&dir, "maitre").await else {
            return;
        };
        // Le pair relaie MariaDB (3306) et un serveur SSH (22).
        let peer = testing::wg_peer().await;
        testing::route_db_through(&path, "maitre", &peer);
        let srv = testing::ssh_server().await;
        peer.tunnel
            .listen(22, SocketAddr::from((Ipv4Addr::LOCALHOST, srv.port)));
        let ws = Workspace::open(&path, "maitre").await.unwrap();
        assert!(ws.tunnel_status().unwrap().up());
        let key = ws.key().clone();
        let cred = ws
            .db
            .create_credential(&key, "c", testing::SSH_USER, testing::SSH_PASSWORD)
            .await
            .unwrap();
        let mut host = ws
            .db
            .create_host(&NewHost {
                name: "distant".into(),
                address: testing::WG_PEER_IP.to_string(),
                port: 22,
                credential_id: Some(cred),
                ..Default::default()
            })
            .await
            .unwrap();
        let target = ws.ssh_target(&host).await.unwrap();
        assert_eq!(target.address, "127.0.0.1");
        assert_ne!(target.port, 22);
        let (shell, first) = ws.open_shell(&host, 80, 24).await.unwrap();
        assert_eq!(first, Some(srv.host_key.clone()));
        shell.close();
        let m = ws.metrics_job(&host).await.unwrap().await.unwrap();
        assert!(m.version.unwrap().starts_with("Debian"));

        // Hors AllowedIPs : connexion directe, adresse inchangée.
        host.address = "127.0.0.1".into();
        host.port = srv.port;
        let target = ws.ssh_target(&host).await.unwrap();
        assert_eq!(
            (target.address.as_str(), target.port),
            ("127.0.0.1", srv.port)
        );
        host.address = "localhost".into();
        assert_eq!(ws.ssh_target(&host).await.unwrap().address, "localhost");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
