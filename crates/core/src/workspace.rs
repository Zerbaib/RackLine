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
//!
//! Si MariaDB ne répond pas, l'espace de travail passe sur son cache (voir
//! [`crate::cache`]) : lectures depuis la copie locale, écritures refusées.
//!
//! En mode serveur (section `[serveur]` du fichier local), il n'y a ni
//! MariaDB ni tunnel sur le poste : le mot de passe du compte ouvre la clé
//! de compte, la base est celle du compte sur le serveur et les hôtes sont
//! joints par son relais. Le cache et le mode hors ligne marchent pareil.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use crate::base::Base;
use crate::cache::{CACHE_TTL, Link, LinkEvent, LinkState, Snapshot};
use crate::config::{Config, ServeurConfig};
use crate::db::Db;
use crate::tree::Tree;
use crate::tunnel::{Settings, Status, Tunnel};
use crate::vault::{MasterKey, VaultMeta};
use crate::{Error, Result};

/// AAD du jeton de l'appareil dans le fichier local (mode serveur).
const AAD_JETON: &[u8] = b"config:serveur.jeton";

use crate::serveur::ClientServeur;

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
    /// La base : MariaDB en direct, ou le compte sur le serveur.
    pub db: Base,
    keys: Keys,
    /// Tunnel WireGuard monté à l'ouverture, s'il est activé.
    tunnel: Option<Tunnel>,
    /// Copie de la base pour le mode hors ligne.
    cache: std::sync::RwLock<Snapshot>,
    cache_path: PathBuf,
    link: std::sync::Mutex<Link>,
}

impl Workspace {
    /// Dérive les deux clés à partir du mot de passe maître et se connecte.
    pub async fn open(config_path: &Path, password: &str) -> Result<Self> {
        let mut config = Config::load(config_path)?;
        if config.serveur.is_some() {
            return Self::open_serveur(config, config_path, password).await;
        }
        let had_local = config.vault.local.is_some();
        let local = config.unlock_local(password.as_bytes())?;
        if !had_local {
            config.save(config_path)?;
        }
        let (db, tunnel) = connect(&config, &local).await?;
        let cache_path = Snapshot::path(config_path);
        let db = match db {
            Ok(db) => db,
            Err(Error::Offline(reason)) => {
                return Self::open_offline(config, config_path, password, local, tunnel, reason)
                    .await;
            }
            Err(e) => return Err(e),
        };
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
        let snapshot = Snapshot::take(&db).await.unwrap_or_default();
        let _ = snapshot.save(&cache_path, &local);
        Ok(Self {
            config,
            config_path: config_path.to_owned(),
            db: db.into(),
            keys: Keys { local, db: db_key },
            tunnel,
            cache: std::sync::RwLock::new(snapshot),
            cache_path,
            link: std::sync::Mutex::new(Link::online(crate::cache::now())),
        })
    }

    /// Ouverture alors que la base ne répond pas : le coffre de la base
    /// est ouvert avec la méta du cache, s'il a moins de 30 min.
    async fn open_offline(
        config: Config,
        config_path: &Path,
        password: &str,
        local: MasterKey,
        tunnel: Option<Tunnel>,
        reason: String,
    ) -> Result<Self> {
        let cache_path = Snapshot::path(config_path);
        let snapshot = Snapshot::load(&cache_path, &local)
            .map_err(|_| Error::Offline(format!("{reason} (aucun cache local)")))?;
        let now = crate::cache::now();
        let age = now - snapshot.taken;
        if age >= CACHE_TTL {
            return Err(Error::Offline(format!(
                "{reason} (cache trop ancien : {})",
                crate::cache::duration(age)
            )));
        }
        let meta = snapshot
            .vault_meta
            .clone()
            .ok_or_else(|| Error::Offline(format!("{reason} (cache sans coffre)")))?;
        let db_key = meta.unlock(password.as_bytes())?;
        let d = &config.database;
        let db_password = config.db_password(&local)?;
        let (host, port) = route(tunnel.as_ref(), &d.host, d.port).await?;
        let db = Db::lazy(&host, port, &d.user, &db_password, &d.name);
        let link = Link::offline(now, snapshot.taken, &short_reason(&reason));
        Ok(Self {
            config,
            config_path: config_path.to_owned(),
            db: db.into(),
            keys: Keys { local, db: db_key },
            tunnel,
            cache: std::sync::RwLock::new(snapshot),
            cache_path,
            link: std::sync::Mutex::new(link),
        })
    }

    // ---------- serveur RackLine ----------

    /// Première connexion de ce poste à un compte du serveur : enregistre
    /// l'appareil, écrit la section `[serveur]` du fichier local et ouvre
    /// l'espace de travail.
    pub async fn connecter_serveur(
        config_path: &Path,
        url: &str,
        login: &str,
        password: &str,
        appareil: &str,
    ) -> Result<Self> {
        let config = Config::load(config_path)?;
        Self::connecter_serveur_avec(config, config_path, url, login, password, appareil).await
    }

    async fn connecter_serveur_avec(
        mut config: Config,
        config_path: &Path,
        url: &str,
        login: &str,
        password: &str,
        appareil: &str,
    ) -> Result<Self> {
        let o = ClientServeur::connecter(url, login, password, appareil).await?;
        config.serveur = Some(ServeurConfig {
            url: o.client.url().to_owned(),
            login: o.client.compte().login,
            appareil: appareil.trim().to_owned(),
            kdf: o.kdf,
            enveloppe: o.enveloppe,
            jeton: o.cle.seal_str(o.client.jeton(), AAD_JETON)?,
        });
        config.save(config_path)?;
        Self::serveur_en_ligne(config, config_path, o.client, o.cle).await
    }

    /// Déverrouillage en mode serveur. Le mot de passe ouvre l'enveloppe
    /// gardée sur le poste (ce qui marche sans réseau), puis la session est
    /// rouverte sur le serveur. Appareil révoqué ou expiré : il est
    /// réenregistré avec le même mot de passe.
    async fn open_serveur(config: Config, config_path: &Path, password: &str) -> Result<Self> {
        let s = config.serveur.clone().expect("section [serveur]");
        let cles = crate::compte::ClesPoste::deriver(password.as_bytes(), &s.kdf)?;
        let cle = match cles.ouvrir(&s.enveloppe) {
            Ok(c) => c,
            // Mot de passe changé depuis un autre appareil : le serveur
            // tranche (cet appareil a été déconnecté à ce moment-là).
            Err(Error::BadPassword) => {
                return Self::connecter_serveur_avec(
                    config,
                    config_path,
                    &s.url,
                    &s.login,
                    password,
                    &s.appareil,
                )
                .await
                .map_err(|e| match e {
                    Error::Offline(_) => Error::BadPassword,
                    e => e,
                });
            }
            Err(e) => return Err(e),
        };
        let jeton = cle.open_str(&s.jeton, AAD_JETON)?;
        let client = ClientServeur::hors_ligne(&s.url, &s.login, &jeton, cles.connexion.clone())?;
        match client.renouveler().await {
            Ok(_) => Self::serveur_en_ligne(config, config_path, client, cle).await,
            Err(Error::Offline(reason)) => {
                let cache_path = Snapshot::path(config_path);
                let snapshot = Snapshot::load(&cache_path, &cle)
                    .map_err(|_| Error::Offline(format!("{reason} (aucun cache local)")))?;
                let now = crate::cache::now();
                let age = now - snapshot.taken;
                if age >= CACHE_TTL {
                    return Err(Error::Offline(format!(
                        "{reason} (cache trop ancien : {})",
                        crate::cache::duration(age)
                    )));
                }
                let link = Link::offline(now, snapshot.taken, &short_reason(&reason));
                Ok(Self {
                    config,
                    config_path: config_path.to_owned(),
                    db: Base::Serveur(std::sync::Arc::new(client)),
                    keys: Keys {
                        local: cle.clone(),
                        db: cle,
                    },
                    tunnel: None,
                    cache: std::sync::RwLock::new(snapshot),
                    cache_path,
                    link: std::sync::Mutex::new(link),
                })
            }
            Err(e @ (Error::BadPassword | Error::NotFound(_))) => Err(e),
            Err(Error::Invalid(m)) if m.starts_with("trop d'essais") => Err(Error::Invalid(m)),
            Err(_) => {
                Self::connecter_serveur_avec(
                    config,
                    config_path,
                    &s.url,
                    &s.login,
                    password,
                    &s.appareil,
                )
                .await
            }
        }
    }

    async fn serveur_en_ligne(
        config: Config,
        config_path: &Path,
        client: ClientServeur,
        cle: MasterKey,
    ) -> Result<Self> {
        let db = Base::Serveur(std::sync::Arc::new(client));
        let cache_path = Snapshot::path(config_path);
        let snapshot = Snapshot::take_base(&db).await.unwrap_or_default();
        let _ = snapshot.save(&cache_path, &cle);
        Ok(Self {
            config,
            config_path: config_path.to_owned(),
            db,
            keys: Keys {
                local: cle.clone(),
                db: cle,
            },
            tunnel: None,
            cache: std::sync::RwLock::new(snapshot),
            cache_path,
            link: std::sync::Mutex::new(Link::online(crate::cache::now())),
        })
    }

    /// Le client du serveur, en mode serveur.
    pub fn serveur(&self) -> Option<&std::sync::Arc<ClientServeur>> {
        self.db.serveur()
    }

    /// Déconnecte ce poste du serveur : l'appareil est révoqué (si le
    /// serveur répond) et la section `[serveur]` retirée du fichier local,
    /// avec le cache. Le poste repart sur le premier lancement.
    pub async fn deconnecter_serveur(mut self) -> Result<()> {
        if let Some(c) = self.db.serveur() {
            let _ = c.deconnecter().await;
        }
        self.config.serveur = None;
        self.config.save(&self.config_path)?;
        let _ = std::fs::remove_file(&self.cache_path);
        Ok(())
    }

    // ---------- liaison avec la base ----------

    /// État de la liaison avec la base.
    pub fn link_state(&self) -> LinkState {
        self.link.lock().unwrap().state(crate::cache::now())
    }

    /// Prochain essai de reconnexion (secondes Unix), hors ligne.
    pub fn next_probe(&self) -> Option<i64> {
        self.link.lock().unwrap().next_probe(crate::cache::now())
    }

    /// Journal des chutes, fins de cache et retours.
    pub fn link_journal(&self) -> Vec<LinkEvent> {
        self.link.lock().unwrap().journal().to_vec()
    }

    /// Alertes pas encore montrées (vidées à la lecture).
    pub fn take_alerts(&self) -> Vec<LinkEvent> {
        self.link.lock().unwrap().take_alerts()
    }

    /// Moment de la copie utilisée par le cache.
    pub fn cache_taken(&self) -> i64 {
        self.cache.read().unwrap().taken
    }

    /// À appeler régulièrement (chaque seconde suffit) : reteste la base
    /// quand c'est dû, rafraîchit le cache, annonce la fin du cache.
    pub async fn tick(&self) {
        if let Some(job) = self.probe_if_due() {
            let r = job.await;
            self.probe_done(r);
        }
    }

    /// Reteste la base tout de suite.
    pub async fn retry(&self) -> LinkState {
        let r = self.probe_job().await;
        self.probe_done(r);
        self.link_state()
    }

    /// Comme [`Self::tick`], mais l'essai est rendu pour tourner en fond
    /// (la TUI ne doit pas geler pendant le délai d'une base injoignable).
    /// Le résultat va ensuite à [`Self::probe_done`].
    pub fn probe_if_due(
        &self,
    ) -> Option<impl std::future::Future<Output = Result<Snapshot>> + Send + 'static + use<>> {
        let now = crate::cache::now();
        let due = {
            let mut l = self.link.lock().unwrap();
            l.check_expiry(now);
            l.probe_due(now)
        };
        due.then(|| self.probe_job())
    }

    /// Essai de la base, à lancer où l'on veut.
    pub fn probe_job(
        &self,
    ) -> impl std::future::Future<Output = Result<Snapshot>> + Send + 'static + use<> {
        let was_online = self.link_state().is_online();
        self.link.lock().unwrap().probed(crate::cache::now());
        let db = self.db.clone();
        async move {
            let s = Snapshot::take_base(&db).await?;
            if !was_online {
                // Ouvert hors ligne : migrations peut-être pas encore passées.
                let _ = db.migrate().await;
            }
            Ok(s)
        }
    }

    /// Résultat d'un essai : cache rafraîchi et retour, ou panne.
    pub fn probe_done(&self, r: Result<Snapshot>) {
        match r {
            Ok(s) => {
                let _ = s.save(&self.cache_path, &self.keys.local);
                *self.cache.write().unwrap() = s;
                self.link.lock().unwrap().up(crate::cache::now());
            }
            Err(e) => self.went_down(&e),
        }
    }

    fn went_down(&self, e: &Error) {
        let reason = match e {
            Error::Offline(r) => short_reason(r),
            other => other.to_string(),
        };
        let now = crate::cache::now();
        let mut l = self.link.lock().unwrap();
        l.down(now, &reason);
        l.check_expiry(now);
    }

    /// Remplace le suivi de la liaison (tests des interfaces).
    #[cfg(any(test, feature = "testing"))]
    pub fn set_link(&self, link: Link) {
        *self.link.lock().unwrap() = link;
    }

    /// Refuse une modification quand la base est hors ligne.
    pub fn writable(&self) -> Result<()> {
        if self.link_state().is_online() {
            Ok(())
        } else {
            Err(Error::Offline(
                "modification impossible tant que la base est hors ligne".into(),
            ))
        }
    }

    /// Lecture depuis la base, ou depuis le cache si elle ne répond pas.
    async fn read<T>(
        &self,
        online: impl AsyncFnOnce(&Base) -> Result<T>,
        cached: impl FnOnce(&Snapshot) -> Result<T>,
    ) -> Result<T> {
        if self.link_state().is_online() {
            match online(&self.db).await {
                Err(e @ Error::Offline(_)) => self.went_down(&e),
                r => return r,
            }
        }
        match self.link_state() {
            LinkState::Expired { .. } => {
                Err(Error::Offline("base hors ligne et cache expiré".into()))
            }
            _ => cached(&self.cache.read().unwrap()),
        }
    }

    /// Tous les hôtes.
    pub async fn hosts(&self) -> Result<Vec<crate::model::Host>> {
        self.read(async |db| db.hosts().await, |c| Ok(c.hosts.clone()))
            .await
    }

    /// Un hôte.
    pub async fn host(&self, id: crate::model::Id) -> Result<crate::model::Host> {
        self.read(async |db| db.host(id).await, |c| c.host(id))
            .await
    }

    /// Une catégorie.
    pub async fn category(&self, id: crate::model::Id) -> Result<crate::model::Category> {
        self.read(async |db| db.category(id).await, |c| c.category(id))
            .await
    }

    /// Tous les identifiants (secrets chiffrés).
    pub async fn credentials(&self) -> Result<Vec<crate::model::Credential>> {
        self.read(
            async |db| db.credentials().await,
            |c| Ok(c.credentials.clone()),
        )
        .await
    }

    /// Un identifiant.
    pub async fn credential(&self, id: crate::model::Id) -> Result<crate::model::Credential> {
        self.read(async |db| db.credential(id).await, |c| c.credential(id))
            .await
    }

    /// Toutes les clés SSH (parties privées chiffrées).
    pub async fn ssh_keys(&self) -> Result<Vec<crate::model::SshKey>> {
        self.read(async |db| db.ssh_keys().await, |c| Ok(c.ssh_keys.clone()))
            .await
    }

    /// Une clé SSH.
    pub async fn ssh_key(&self, id: crate::model::Id) -> Result<crate::model::SshKey> {
        self.read(async |db| db.ssh_key(id).await, |c| c.ssh_key(id))
            .await
    }

    /// Empreintes connues d'un hôte.
    pub async fn known_hosts(
        &self,
        host_id: crate::model::Id,
    ) -> Result<Vec<crate::model::KnownHost>> {
        self.read(
            async |db| db.known_hosts(host_id).await,
            |c| Ok(c.known_hosts(host_id)),
        )
        .await
    }

    /// Retient une empreinte au premier contact ; hors ligne, elle reste
    /// dans le cache jusqu'au retour de la base.
    async fn trust(&self, host_id: crate::model::Id, key: &crate::ssh::HostKey) -> Result<()> {
        if self.link_state().is_online() {
            match self
                .db
                .trust_host_key(host_id, &key.key_type, &key.fingerprint)
                .await
            {
                Err(e @ Error::Offline(_)) => self.went_down(&e),
                r => return r,
            }
        }
        self.cache
            .write()
            .unwrap()
            .trust(host_id, &key.key_type, &key.fingerprint);
        Ok(())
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
        self.config.wg_public_key(&self.keys.local)
    }

    /// Enregistre la clé privée WireGuard (chiffrée). `générer` crée une
    /// nouvelle paire de clés.
    pub fn set_wg_private_key(&mut self, value: &str) -> Result<()> {
        self.config.set_wg_key_input(&self.keys.local, value)
    }

    /// Applique des réglages du tunnel saisis (clés comprises), après
    /// vérification. Le tunnel s'applique au prochain déverrouillage.
    pub fn apply_tunnel(&mut self, input: &crate::config::TunnelInput) -> Result<()> {
        self.config.apply_tunnel(&self.keys.local, input)
    }

    /// Enregistre la configuration locale.
    pub fn save_config(&self) -> Result<()> {
        self.config.save(&self.config_path)
    }

    /// Arbre des catégories et des hôtes.
    pub async fn tree(&self) -> Result<Tree> {
        self.read(
            async |db| {
                let (cats, hosts) = tokio::try_join!(db.categories(), db.hosts())?;
                Ok(Tree::build(&cats, &hosts))
            },
            |c| Ok(Tree::build(&c.categories, &c.hosts)),
        )
        .await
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
                self.ssh_key(id).await?.private_key(&self.keys.db)?,
            ));
        }
        if let Some(id) = host.credential_id {
            let c = self.credential(id).await?;
            auth.push(Auth::Password(c.secret(&self.keys.db)?));
            user = c.username;
        }
        if auth.is_empty() {
            return Err(Error::Invalid(format!(
                "aucun identifiant ni clé SSH pour {}",
                host.name
            )));
        }
        let (address, port) = self.reach(host).await?;
        Ok(crate::ssh::Target {
            address,
            port,
            user,
            auth,
        })
    }

    /// Adresse et port où joindre le port SSH d'un hôte (à travers le
    /// tunnel s'il passe par lui).
    pub async fn reach(&self, host: &crate::model::Host) -> Result<(String, u16)> {
        if let Some(c) = self.db.serveur() {
            // Mode serveur : port local relié à l'hôte par le relais.
            return Ok((
                Ipv4Addr::LOCALHOST.to_string(),
                c.port_relais(host.id).await?,
            ));
        }
        route(self.tunnel.as_ref(), &host.address, host.port).await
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
            self.trust(host.id, &key).await?;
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
            self.trust(host.id, &key).await?;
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
                // Hors ligne, l'empreinte sera retenue à la prochaine
                // connexion interactive.
                match db.trust_host_key(id, &key.key_type, &key.fingerprint).await {
                    Err(Error::Offline(_)) | Ok(()) => {}
                    Err(e) => return Err(e),
                }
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
        let hosts = self.hosts().await?;
        if let Some(h) = hosts.iter().find(|h| h.name.eq_ignore_ascii_case(name)) {
            return Ok(h.clone());
        }
        let lower = name.to_lowercase();
        let found: Vec<_> = hosts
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
async fn connect(config: &Config, local: &MasterKey) -> Result<(Result<Db>, Option<Tunnel>)> {
    let tunnel = mount_tunnel(config, local).await?;
    let d = &config.database;
    let password = config.db_password(local)?;
    let (host, port) = route(tunnel.as_ref(), &d.host, d.port).await?;
    let db = Db::connect(&host, port, &d.user, &password, &d.name).await;
    Ok((db, tunnel))
}

/// Essaie une configuration sans l'ouvrir : tunnel (s'il est activé),
/// puis base. Rend un résumé à afficher.
pub async fn test_connection(config: &Config, local: &MasterKey) -> Result<String> {
    let (db, tunnel) = connect(config, local).await?;
    // La poignée de main part dès le montage : on lui laisse quelques
    // secondes si l'essai de la base a été plus rapide.
    let wg = match &tunnel {
        Some(t) => Some(t.wait_handshake(HANDSHAKE_WAIT).await),
        None => None,
    };
    let routed = match &tunnel {
        Some(t) => db_routed(t, &config.database.host).await,
        None => false,
    };
    let missed = wg
        .as_ref()
        .filter(|st| st.handshake.is_none())
        .map(|st| handshake_hint(&config.tunnel.endpoint, st));
    if let (Some(hint), Err(e)) = (&missed, &db) {
        return Err(Error::Offline(format!("{hint} ; base : {e}")));
    }
    let db = match db {
        Ok(db) => db,
        Err(e) => {
            return Err(match (&wg, routed) {
                (Some(_), false) => Error::Offline(format!(
                    "poignée de main WireGuard réussie, mais la base ({}) n'est pas dans AllowedIPs : elle est jointe en direct ({e})",
                    config.database.host
                )),
                (Some(_), true) => Error::Offline(format!(
                    "poignée de main WireGuard réussie, mais la base ne répond pas à travers le tunnel : vérifiez son adresse côté pair et le pare-feu ({e})"
                )),
                _ => e,
            });
        }
    };
    let version: String = sqlx::query_scalar("SELECT VERSION()")
        .fetch_one(db.pool())
        .await?;
    db.close().await;
    let mut parts = Vec::new();
    match (wg, missed, routed) {
        (Some(_), Some(hint), _) => parts.push(format!("⚠ {hint}")),
        (Some(_), None, true) => parts.push("✓ poignée de main WireGuard".to_owned()),
        (Some(_), None, false) => parts.push(
            "✓ poignée de main WireGuard, mais la base ne passe pas par le tunnel".to_owned(),
        ),
        (None, _, _) => {}
    }
    parts.push(format!("✓ MariaDB {version} joint"));
    Ok(parts.join(" · "))
}

/// Délai laissé à la poignée de main lors d'un essai.
const HANDSHAKE_WAIT: std::time::Duration = std::time::Duration::from_secs(6);

/// Vrai si la base passe par le tunnel.
async fn db_routed(t: &Tunnel, host: &str) -> bool {
    match host.parse::<Ipv4Addr>() {
        Ok(ip) => t.routes(ip),
        Err(_) => tokio::net::lookup_host((host, 0))
            .await
            .ok()
            .and_then(|mut a| {
                a.find_map(|a| match a.ip() {
                    IpAddr::V4(v) => Some(v),
                    IpAddr::V6(_) => None,
                })
            })
            .is_some_and(|ip| t.routes(ip)),
    }
}

/// Explication d'une poignée de main manquée, selon ce que le pair a
/// renvoyé.
fn handshake_hint(endpoint: &str, st: &crate::tunnel::Status) -> String {
    if st.datagrams_rx > 0 {
        format!(
            "aucune poignée de main WireGuard : le pair ({endpoint}) répond, mais les clés ne concordent pas. Vérifiez la clé pré-partagée (PresharedKey), identique des deux côtés, et la clé publique du pair"
        )
    } else {
        format!(
            "aucune poignée de main WireGuard : le pair ({endpoint}) n'a rien répondu. Vérifiez l'endpoint (hôte et port UDP joignables), la clé publique du pair, et que la clé publique de ce poste est déclarée chez lui"
        )
    }
}

/// Cause courte d'une panne, pour les alertes.
fn short_reason(raw: &str) -> String {
    let l = raw.to_lowercase();
    if l.contains("timed out") {
        "délai dépassé".into()
    } else if l.contains("refused") {
        "connexion refusée".into()
    } else if l.contains("reset") || l.contains("broken pipe") || l.contains("unexpected eof") {
        "connexion coupée".into()
    } else {
        raw.chars().take(80).collect()
    }
}

/// Adresse à utiliser pour joindre `address:port` : un port local relayé
/// par le tunnel si l'adresse est dans AllowedIPs, sinon l'adresse telle
/// quelle (connexion directe).
/// Monte le tunnel WireGuard s'il est activé dans la configuration.
pub(crate) async fn mount_tunnel(config: &Config, local: &MasterKey) -> Result<Option<Tunnel>> {
    if !config.tunnel.enabled {
        return Ok(None);
    }
    let key = config.wg_private_key(local)?;
    let psk = config.wg_preshared_key(local)?;
    let settings =
        Settings::from_config(&config.tunnel, &key, psk.as_deref().map(String::as_str)).await?;
    Ok(Some(Tunnel::start(settings).await?))
}

pub(crate) async fn route(
    tunnel: Option<&Tunnel>,
    address: &str,
    port: u16,
) -> Result<(String, u16)> {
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
        // Essai de la configuration directe, puis d'une base injoignable.
        let (c, k) = Config::open_local(&path, "maitre").unwrap();
        let msg = test_connection(&c, &k).await.unwrap();
        assert!(msg.starts_with("✓ MariaDB"), "{msg}");
        let mut bad = c.clone();
        bad.database.port = 1;
        assert!(test_connection(&bad, &k).await.is_err());
        // Le pair relaie MariaDB (3306) et un serveur SSH (22).
        let peer = testing::wg_peer().await;
        testing::route_db_through(&path, "maitre", &peer);
        let srv = testing::ssh_server().await;
        peer.tunnel
            .listen(22, SocketAddr::from((Ipv4Addr::LOCALHOST, srv.port)));
        let (c, k) = Config::open_local(&path, "maitre").unwrap();
        let msg = test_connection(&c, &k).await.unwrap();
        assert!(msg.contains("poignée de main"), "{msg}");
        // Le pair ne relaie pas ce port : pas de base, poignée signalée.
        let mut other = c.clone();
        other.database.port = 3307;
        let e = test_connection(&other, &k).await.unwrap_err();
        assert!(e.to_string().contains("à travers le tunnel"), "{e}");
        // Base injoignable hors AllowedIPs : signalée comme directe.
        let mut hors = c.clone();
        hors.database.host = "127.0.0.1".into();
        hors.database.port = 1;
        let e = test_connection(&hors, &k).await.unwrap_err();
        assert!(e.to_string().contains("pas dans AllowedIPs"), "{e}");
        // Mauvaise clé pré-partagée : le pair répond, les clés ne concordent pas.
        let mut psk = c.clone();
        let (autre, _) = crate::tunnel::generate_keypair().unwrap();
        psk.set_wg_psk_input(&k, &autre).unwrap();
        let e = test_connection(&psk, &k).await.unwrap_err();
        assert!(e.to_string().contains("clé pré-partagée"), "{e}");
        // Mauvaise clé du pair : rien ne revient.
        let mut muet = c.clone();
        muet.tunnel.peer_public_key = crate::tunnel::generate_keypair().unwrap().1;
        let e = test_connection(&muet, &k).await.unwrap_err();
        assert!(e.to_string().contains("n'a rien répondu"), "{e}");
        // Base hors AllowedIPs : le tunnel est monté mais pas utilisé.
        let mut direct = c.clone();
        let orig = Config::load(
            &testing::test_config(&testing::temp_dir("ws-wg2"), "maitre")
                .await
                .unwrap(),
        )
        .unwrap();
        direct.database.host = orig.database.host.clone();
        direct.database.port = orig.database.port;
        let msg = test_connection(&direct, &k).await.unwrap();
        assert!(msg.contains("ne passe pas"), "{msg}");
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

    /// Hors ligne : lectures depuis le cache, écritures refusées, journal,
    /// expiration, retour ; lancement hors ligne avec un cache récent.
    #[tokio::test]
    async fn mode_hors_ligne() {
        use crate::cache::{EventKind, Link, LinkState, Snapshot};
        let dir = testing::temp_dir("ws-offline");
        let Some(path) = testing::test_config(&dir, "maitre").await else {
            return;
        };
        let ws = Workspace::open(&path, "maitre").await.unwrap();
        let srv = testing::ssh_server().await;
        let key = ws.key().clone();
        let cred = ws
            .db
            .create_credential(&key, "c", testing::SSH_USER, testing::SSH_PASSWORD)
            .await
            .unwrap();
        let cat = ws.db.create_category(None, "Prod").await.unwrap();
        let host = ws
            .db
            .create_host(&NewHost {
                name: "srv".into(),
                address: "127.0.0.1".into(),
                port: srv.port,
                category_id: Some(cat.id),
                credential_id: Some(cred),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(ws.link_state().is_online());
        assert_eq!(ws.next_probe(), None);
        ws.writable().unwrap();
        // Rafraîchissement : la copie contient le nouvel hôte.
        ws.tick().await;
        ws.retry().await;
        assert_eq!(ws.cache.read().unwrap().hosts.len(), 1);
        assert!(ws.cache_taken() > 0);
        assert!(ws.take_alerts().is_empty());
        assert!(Snapshot::path(&path).exists());

        // La base tombe : bascule sur le cache à la première lecture.
        ws.db.close().await;
        let tree = ws.tree().await.unwrap();
        assert!(!tree.rows().is_empty());
        assert!(matches!(ws.link_state(), LinkState::Cached { .. }));
        assert!(ws.next_probe().is_some());
        let alerts = ws.take_alerts();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, EventKind::Down);
        assert!(ws.take_alerts().is_empty());
        assert!(matches!(ws.writable(), Err(Error::Offline(_))));
        assert_eq!(ws.hosts().await.unwrap().len(), 1);
        assert_eq!(ws.host(host.id).await.unwrap().name, "srv");
        assert_eq!(ws.category(cat.id).await.unwrap().name, "Prod");
        assert_eq!(ws.credentials().await.unwrap().len(), 1);
        assert_eq!(
            ws.credential(cred).await.unwrap().username,
            testing::SSH_USER
        );
        assert!(ws.ssh_keys().await.unwrap().is_empty());
        assert!(ws.ssh_key(99).await.is_err());
        assert_eq!(ws.find_host("SR").await.unwrap().id, host.id);
        // Connexion depuis le cache ; l'empreinte apprise reste en cache.
        let (shell, first) = ws.open_shell(&host, 80, 24).await.unwrap();
        assert!(first.is_some());
        drop(shell);
        assert_eq!(ws.cache.read().unwrap().known_hosts(host.id).len(), 1);
        let (_, again) = ws.open_shell(&host, 80, 24).await.unwrap();
        assert!(again.is_none());
        let m = ws.metrics_job(&host).await.unwrap();
        let _ = m.await;
        // Un nouvel essai échoue : pas de seconde alerte.
        assert!(matches!(ws.retry().await, LinkState::Cached { .. }));
        assert!(ws.take_alerts().is_empty());
        // Cache expiré : plus rien n'est lisible.
        let now = crate::cache::now();
        *ws.link.lock().unwrap() = Link::offline(now, now - CACHE_TTL - 1, "x");
        ws.tick().await;
        assert!(matches!(ws.link_state(), LinkState::Expired { .. }));
        assert!(matches!(ws.tree().await, Err(Error::Offline(_))));
        assert!(!ws.link_journal().is_empty());

        // Lancement hors ligne : base injoignable, cache récent.
        let mut cfg = Config::load(&path).unwrap();
        cfg.database.port = 1;
        cfg.save(&path).unwrap();
        let off = Workspace::open(&path, "maitre").await.unwrap();
        assert!(matches!(off.link_state(), LinkState::Cached { .. }));
        assert!(!off.tree().await.unwrap().rows().is_empty());
        assert!(matches!(
            Workspace::open(&path, "faux").await,
            Err(Error::BadPassword)
        ));
        drop(off);
        // Cache trop vieux, puis absent : le lancement échoue clairement.
        let mut old = Snapshot::load(&Snapshot::path(&path), ws.local_key()).unwrap();
        old.taken -= CACHE_TTL;
        old.save(&Snapshot::path(&path), ws.local_key()).unwrap();
        let e = Workspace::open(&path, "maitre").await.unwrap_err();
        assert!(e.to_string().contains("trop ancien"), "{e}");
        old.vault_meta = None;
        old.taken = crate::cache::now();
        old.save(&Snapshot::path(&path), ws.local_key()).unwrap();
        let e = Workspace::open(&path, "maitre").await.unwrap_err();
        assert!(e.to_string().contains("sans coffre"), "{e}");
        std::fs::remove_file(Snapshot::path(&path)).unwrap();
        let e = Workspace::open(&path, "maitre").await.unwrap_err();
        assert!(e.to_string().contains("aucun cache"), "{e}");
    }

    /// Retour de la base après une panne : alerte et cache resynchronisé.
    #[tokio::test]
    async fn retour_de_la_base() {
        use crate::cache::EventKind;
        let dir = testing::temp_dir("ws-retour");
        let Some(path) = testing::test_config(&dir, "maitre").await else {
            return;
        };
        let ws = Workspace::open(&path, "maitre").await.unwrap();
        ws.went_down(&Error::Offline("pool timed out".into()));
        ws.went_down(&Error::Db("autre".into()));
        assert!(!ws.link_state().is_online());
        // Écriture hors ligne : l'empreinte part dans le cache.
        let k = crate::ssh::HostKey {
            key_type: "ssh-ed25519".into(),
            fingerprint: "SHA256:x".into(),
        };
        ws.trust(42, &k).await.unwrap();
        assert!(ws.retry().await.is_online());
        let kinds: Vec<_> = ws.take_alerts().iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [EventKind::Down, EventKind::Back]);
        assert!(ws.link_journal()[0].message.contains("délai dépassé"));
    }

    #[test]
    fn causes_courtes() {
        assert_eq!(
            short_reason("pool timed out while waiting"),
            "délai dépassé"
        );
        assert_eq!(
            short_reason("Connection refused (os error 111)"),
            "connexion refusée"
        );
        assert_eq!(short_reason("connection reset by peer"), "connexion coupée");
        assert_eq!(short_reason("autre chose"), "autre chose");
    }
}
