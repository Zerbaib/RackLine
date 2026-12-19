//! Logique de la GUI, indépendante de Tauri (testable sans fenêtre).
//!
//! Chaque commande Tauri de `main.rs` appelle une fonction de ce module.
//! L'état garde l'espace de travail ouvert ; il est vidé au verrouillage,
//! ce qui efface les clés de la mémoire.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use rackline_core::backup;
use rackline_core::config::Config;
use rackline_core::metrics::RemoteMetrics;
use rackline_core::model::{Host, HostKind, Id, NewHost};
use rackline_core::poste::{Monitor, Snapshot};
use rackline_core::sftp::{Entry as SftpEntry, Sftp};
use rackline_core::ssh::{ShellEvent, ShellWriter};
use rackline_core::tree::Tree;
use rackline_core::workspace::Workspace;
use rackline_core::{Error, Result};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

/// État partagé de la GUI.
pub struct GuiState {
    pub config_path: PathBuf,
    inner: Mutex<Inner>,
    /// Créé au premier relevé, hors du thread principal : sous Windows,
    /// sysinfo initialise COM (WMI) en mode MTA, ce qui fait échouer
    /// l'OleInitialize de la fenêtre si c'est fait avant, sur ce thread.
    monitor: Mutex<Option<Monitor>>,
    /// Sessions SSH ouvertes, indépendantes du coffre : elles restent
    /// ouvertes quand il se verrouille.
    sessions: std::sync::Mutex<HashMap<u32, ShellWriter>>,
    next_session: AtomicU32,
    /// Sessions SFTP ouvertes (connexion gardée au verrouillage, mais
    /// aucune opération tant que le coffre est verrouillé).
    sftp: std::sync::Mutex<HashMap<u32, Arc<Sftp>>>,
    /// Dossier local des téléchargements SFTP.
    pub download_dir: std::sync::Mutex<PathBuf>,
    /// Commandes groupées en cours ou terminées (par onglet).
    batches: std::sync::Mutex<HashMap<u32, rackline_core::batch::Batch>>,
}

/// Une machine d'une commande groupée, pour la page.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BatchHostView {
    pub id: Id,
    pub name: String,
    /// queued, running, ok, failed ou unreachable.
    pub state: &'static str,
    pub code: Option<u32>,
    pub duration: Option<String>,
    pub last_line: String,
    /// Sortie complète, seulement pour la machine demandée.
    pub output: Option<String>,
}

/// État d'une commande groupée, pour la page.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BatchView {
    pub command: String,
    pub parallel: usize,
    pub timeout: String,
    pub elapsed: String,
    pub ok: usize,
    pub failed: usize,
    pub unreachable: usize,
    pub running: usize,
    pub queued: usize,
    pub finished: bool,
    pub hosts: Vec<BatchHostView>,
}

/// Session SFTP ouverte.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SftpOpened {
    pub id: u32,
    pub home: String,
    pub new_fingerprint: Option<String>,
}

/// Reçoit la sortie des sessions SSH (événements Tauri, ou tests).
pub trait SessionSink: Send + Sync + 'static {
    fn data(&self, id: u32, data: Vec<u8>);
    fn closed(&self, id: u32, reason: String);
}

/// Session ouverte, avec l'empreinte enregistrée au premier contact.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Opened {
    pub id: u32,
    pub new_fingerprint: Option<String>,
}

struct Inner {
    ws: Option<Workspace>,
    last_activity: Instant,
}

/// Liaison avec la base (mode hors ligne).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LinkView {
    pub link: rackline_core::cache::LinkState,
    /// Prochain essai (secondes Unix), hors ligne.
    pub next_probe: Option<i64>,
    /// Moment de la copie du cache.
    pub cache_taken: i64,
    pub now: i64,
    /// Alertes nouvelles depuis le dernier appel.
    pub alerts: Vec<rackline_core::cache::LinkEvent>,
    pub journal: Vec<rackline_core::cache::LinkEvent>,
}

/// État global affiché dans la barre du haut.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Status {
    pub configured: bool,
    pub unlocked: bool,
    pub tunnel_enabled: bool,
    pub tunnel_address: String,
    /// Tunnel monté (coffre ouvert et tunnel activé).
    pub tunnel_mounted: bool,
    /// Secondes depuis la dernière poignée de main WireGuard.
    pub tunnel_handshake: Option<u64>,
    pub tunnel_up: bool,
    pub database: String,
    pub lock_after_minutes: u32,
    pub hosts: usize,
    /// Sessions SSH ouvertes (elles survivent au verrouillage).
    pub sessions: usize,
    /// Hôtes publiés sur la page de statut.
    pub public_hosts: usize,
}

/// Paramètres du premier lancement.
#[derive(Debug, Clone, Deserialize)]
pub struct SetupForm {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub name: String,
    pub db_password: String,
    pub master: String,
    /// Tunnel WireGuard, s'il faut le monter pour joindre la base.
    #[serde(default)]
    pub tunnel: Option<rackline_core::config::TunnelInput>,
}

/// Réglages du tunnel ouverts avec le seul coffre local.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LocalTunnel {
    pub tunnel: rackline_core::config::TunnelInput,
    pub has_private_key: bool,
    pub has_preshared_key: bool,
    /// Clé publique à déclarer chez le pair.
    pub public_key: String,
}

/// Configuration saisie au premier lancement, sans l'enregistrer.
fn setup_config(form: &SetupForm) -> Result<(Config, rackline_core::vault::MasterKey)> {
    if form.master.is_empty() {
        return Err(Error::Invalid("mot de passe maître vide".into()));
    }
    let mut config = Config::default();
    config.database.host = form.host.trim().into();
    config.database.port = form.port;
    config.database.user = form.user.trim().into();
    config.database.name = form.name.trim().into();
    let key = config.unlock_local(form.master.as_bytes())?;
    config.set_db_password(&key, &form.db_password)?;
    if let Some(t) = &form.tunnel {
        config.apply_tunnel(&key, t)?;
    }
    Ok((config, key))
}

/// Hôte tel que saisi dans le formulaire.
#[derive(Debug, Clone, Deserialize)]
pub struct HostForm {
    pub id: Option<Id>,
    pub category_id: Option<Id>,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub kind: String,
    pub credential_id: Option<Id>,
    pub ssh_key_id: Option<Id>,
    pub notes: String,
    /// Page de statut : publier l'hôte (absent : inchangé).
    #[serde(default)]
    pub public: Option<bool>,
    #[serde(default)]
    pub public_name: String,
    #[serde(default)]
    pub public_group: String,
}

/// Réglages de la page de statut, hôtes et sondes.
#[derive(Debug, Clone, Serialize)]
pub struct StatusPageView {
    pub settings: rackline_core::statut::Settings,
    pub hosts: Vec<PublicHostView>,
    pub probes: Vec<rackline_core::statut::Probe>,
}

/// Un hôte et sa publication.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicHostView {
    pub id: Id,
    pub name: String,
    pub public: bool,
    pub public_name: String,
    pub public_group: String,
}

/// Fiche d'un hôte, prête à afficher.
#[derive(Debug, Clone, Serialize)]
pub struct HostDetail {
    pub host: Host,
    pub category_path: Option<String>,
    pub credential: Option<String>,
    pub ssh_key: Option<String>,
    pub fingerprints: Vec<String>,
    /// Nom et groupe publics, si l'hôte est sur la page de statut.
    pub public: Option<rackline_core::statut::PublicHost>,
}

/// Entrées du coffre (sans aucun secret).
#[derive(Debug, Clone, Serialize)]
pub struct VaultView {
    pub credentials: Vec<CredentialView>,
    pub keys: Vec<KeyView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CredentialView {
    pub id: Id,
    pub name: String,
    pub username: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct KeyView {
    pub id: Id,
    pub name: String,
    pub key_type: String,
    pub public_key: String,
}

/// Compteurs pour le formulaire d'export.
#[derive(Debug, Serialize)]
pub struct BackupInfo {
    pub counts: backup::Counts,
    pub default_path: String,
}

/// Contenu et aperçu d'une sauvegarde avant restauration.
#[derive(Debug, Serialize)]
pub struct BackupPreview {
    pub created: String,
    pub origin: String,
    pub contents: String,
    pub preview: String,
}

/// Réglages modifiables depuis la GUI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Settings {
    pub tunnel_enabled: bool,
    pub tunnel_address: String,
    pub peer_public_key: String,
    pub endpoint: String,
    pub allowed_ips: String,
    pub keepalive: u16,
    /// Vide = inchangée. Jamais renvoyée par `settings()`.
    #[serde(default)]
    pub private_key: String,
    pub has_private_key: bool,
    /// Vide = inchangée, `aucune` = retirée. Jamais renvoyée.
    #[serde(default)]
    pub preshared_key: String,
    #[serde(default)]
    pub has_preshared_key: bool,
    /// Clé publique de Rackline, à déclarer chez le pair (lecture seule).
    #[serde(default)]
    pub public_key: String,
    pub lock_after_minutes: u32,
}

impl GuiState {
    pub fn new(config_path: PathBuf) -> Self {
        Self {
            config_path,
            inner: Mutex::new(Inner {
                ws: None,
                last_activity: Instant::now(),
            }),
            monitor: Mutex::new(None),
            sessions: Default::default(),
            next_session: AtomicU32::new(1),
            sftp: Default::default(),
            batches: Default::default(),
            download_dir: std::sync::Mutex::new(
                dirs::download_dir()
                    .filter(|d| d.is_dir())
                    .or_else(dirs::home_dir)
                    .unwrap_or_else(|| PathBuf::from(".")),
            ),
        }
    }

    /// Exécute `f` avec l'espace de travail ouvert, en verrouillant d'abord
    /// si le délai d'inactivité est dépassé.
    async fn with_ws<T>(&self, f: impl AsyncFnOnce(&mut Workspace) -> Result<T>) -> Result<T> {
        let mut inner = self.inner.lock().await;
        if let Some(ws) = &inner.ws {
            let minutes = ws.config.vault.lock_after_minutes;
            if minutes > 0
                && inner.last_activity.elapsed() >= Duration::from_secs(u64::from(minutes) * 60)
            {
                inner.ws = None;
            }
        }
        inner.last_activity = Instant::now();
        let ws = inner.ws.as_mut().ok_or(Error::Locked)?;
        f(ws).await
    }

    /// Comme `with_ws`, pour une modification : refusée hors ligne.
    async fn with_ws_write<T>(
        &self,
        f: impl AsyncFnOnce(&mut Workspace) -> Result<T>,
    ) -> Result<T> {
        self.with_ws(async |ws| {
            ws.writable()?;
            f(ws).await
        })
        .await
    }

    /// Force l'expiration (tests).
    #[cfg(test)]
    async fn expire(&self) {
        self.inner.lock().await.last_activity = Instant::now() - Duration::from_secs(3600 * 24);
    }

    pub async fn status(&self) -> Status {
        let inner = self.inner.lock().await;
        let config = match &inner.ws {
            Some(ws) => ws.config.clone(),
            None => Config::load(&self.config_path).unwrap_or_default(),
        };
        let hosts = match &inner.ws {
            Some(ws) => ws.hosts().await.map(|h| h.len()).unwrap_or(0),
            None => 0,
        };
        let public_hosts = match &inner.ws {
            Some(ws) => ws.db.public_hosts().await.map(|p| p.len()).unwrap_or(0),
            None => 0,
        };
        let tunnel = inner.ws.as_ref().and_then(Workspace::tunnel_status);
        Status {
            configured: self.config_path.exists(),
            unlocked: inner.ws.is_some(),
            tunnel_enabled: config.tunnel.enabled,
            tunnel_address: config.tunnel.address.clone(),
            tunnel_mounted: tunnel.is_some(),
            tunnel_handshake: tunnel
                .as_ref()
                .and_then(|t| t.handshake)
                .map(|d| d.as_secs()),
            tunnel_up: tunnel.as_ref().is_some_and(|t| t.up()),
            database: format!(
                "{}@{}:{}",
                config.database.name, config.database.host, config.database.port
            ),
            lock_after_minutes: config.vault.lock_after_minutes,
            hosts,
            sessions: self.ssh_count(),
            public_hosts,
        }
    }

    /// Premier lancement : écrit la configuration et ouvre le coffre.
    pub async fn setup(&self, form: SetupForm) -> Result<()> {
        let (config, _) = setup_config(&form)?;
        config.save(&self.config_path)?;
        match Workspace::open(&self.config_path, &form.master).await {
            Ok(ws) => {
                self.set_ws(ws).await;
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&self.config_path);
                Err(e)
            }
        }
    }

    /// Essaie la configuration du premier lancement : tunnel puis base.
    pub async fn setup_test(&self, form: SetupForm) -> Result<String> {
        let (config, key) = setup_config(&form)?;
        rackline_core::workspace::test_connection(&config, &key).await
    }

    /// Réglages du tunnel avec le seul coffre local (écran de verrouillage).
    pub async fn local_tunnel(&self, password: &str) -> Result<LocalTunnel> {
        let (config, key) = Config::open_local(&self.config_path, password)?;
        Ok(LocalTunnel {
            tunnel: config.tunnel_input(),
            has_private_key: config.tunnel.private_key.is_some(),
            has_preshared_key: config.tunnel.preshared_key.is_some(),
            public_key: config.wg_public_key(&key).unwrap_or_default(),
        })
    }

    /// Enregistre les réglages du tunnel puis déverrouille.
    pub async fn save_local_tunnel(
        &self,
        password: &str,
        tunnel: rackline_core::config::TunnelInput,
    ) -> Result<()> {
        let (mut config, key) = Config::open_local(&self.config_path, password)?;
        config.apply_tunnel(&key, &tunnel)?;
        config.save(&self.config_path)?;
        self.unlock(password).await
    }

    async fn set_ws(&self, ws: Workspace) {
        let mut inner = self.inner.lock().await;
        inner.ws = Some(ws);
        inner.last_activity = Instant::now();
    }

    pub async fn unlock(&self, password: &str) -> Result<()> {
        let ws = Workspace::open(&self.config_path, password).await?;
        self.set_ws(ws).await;
        Ok(())
    }

    /// Verrouille : l'espace de travail et ses clés sont effacés.
    pub async fn lock(&self) {
        self.inner.lock().await.ws = None;
    }

    /// Suivi de la base : lance l'essai dû (sans garder le verrou pendant
    /// le délai d'une base injoignable) et rend l'état et les alertes.
    /// N'entre pas dans le délai d'inactivité.
    pub async fn link(&self) -> Result<LinkView> {
        self.link_with(false).await
    }

    /// Reteste la base tout de suite.
    pub async fn link_retry(&self) -> Result<LinkView> {
        self.link_with(true).await
    }

    async fn link_with(&self, force: bool) -> Result<LinkView> {
        let result = if force {
            let job = self
                .inner
                .lock()
                .await
                .ws
                .as_ref()
                .map(Workspace::probe_job);
            match job {
                Some(j) => Some(j.await),
                None => return Err(Error::Locked),
            }
        } else {
            let job = self
                .inner
                .lock()
                .await
                .ws
                .as_ref()
                .ok_or(Error::Locked)?
                .probe_if_due();
            match job {
                Some(j) => Some(j.await),
                None => None,
            }
        };
        let inner = self.inner.lock().await;
        let ws = inner.ws.as_ref().ok_or(Error::Locked)?;
        if let Some(r) = result {
            ws.probe_done(r);
        }
        Ok(LinkView {
            link: ws.link_state(),
            next_probe: ws.next_probe(),
            cache_taken: ws.cache_taken(),
            now: rackline_core::cache::now(),
            alerts: ws.take_alerts(),
            journal: ws.link_journal(),
        })
    }

    /// Métriques de ce poste. Comme le reste, masquées quand le coffre
    /// est verrouillé. N'entre pas dans le délai d'inactivité : le
    /// rafraîchissement automatique ne doit pas empêcher le verrouillage.
    pub async fn poste(&self) -> Result<Snapshot> {
        if self.inner.lock().await.ws.is_none() {
            return Err(Error::Locked);
        }
        let mut slot = self.monitor.lock().await;
        let monitor = match slot.take() {
            Some(m) => m,
            None => tokio::task::spawn_blocking(Monitor::new)
                .await
                .expect("relevé de ce poste"),
        };
        Ok(slot.insert(monitor).refresh())
    }

    /// Ouvre un shell SSH sur l'hôte ; la sortie part vers `sink`.
    pub async fn ssh_open(
        &self,
        host_id: Id,
        cols: u16,
        rows: u16,
        sink: Arc<dyn SessionSink>,
    ) -> Result<Opened> {
        let (shell, key) = self
            .with_ws(async |ws| {
                let host = ws.host(host_id).await?;
                ws.open_shell(&host, cols, rows).await
            })
            .await?;
        let (writer, mut events) = shell.split();
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        self.lock_sessions().insert(id, writer);
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                match ev {
                    ShellEvent::Data(d) => sink.data(id, d),
                    ShellEvent::Closed(code) => {
                        sink.closed(
                            id,
                            match code {
                                Some(c) => format!("session terminée (code {c})"),
                                None => "session terminée".into(),
                            },
                        );
                        break;
                    }
                }
            }
        });
        Ok(Opened {
            id,
            new_fingerprint: key.map(|k| format!("{} {}", k.key_type, k.fingerprint)),
        })
    }

    fn lock_sessions(&self) -> std::sync::MutexGuard<'_, HashMap<u32, ShellWriter>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn session(&self, id: u32) -> Result<ShellWriter> {
        self.lock_sessions()
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("session {id}")))
    }

    pub fn ssh_write(&self, id: u32, data: &[u8]) -> Result<()> {
        self.session(id)?.write(data);
        Ok(())
    }

    pub fn ssh_resize(&self, id: u32, cols: u16, rows: u16) -> Result<()> {
        self.session(id)?.resize(cols, rows);
        Ok(())
    }

    /// Ferme la session (sans effet si elle est déjà fermée).
    pub fn ssh_close(&self, id: u32) {
        if let Some(w) = self.lock_sessions().remove(&id) {
            w.close();
        }
    }

    // ---------- SFTP ----------

    pub async fn sftp_open(&self, host_id: Id) -> Result<SftpOpened> {
        let (sftp, key) = self
            .with_ws(async |ws| {
                let host = ws.host(host_id).await?;
                ws.open_sftp(&host).await
            })
            .await?;
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        let home = sftp.home.clone();
        self.lock_sftp().insert(id, Arc::new(sftp));
        Ok(SftpOpened {
            id,
            home,
            new_fingerprint: key.map(|k| format!("{} {}", k.key_type, k.fingerprint)),
        })
    }

    fn lock_sftp(&self) -> std::sync::MutexGuard<'_, HashMap<u32, Arc<Sftp>>> {
        self.sftp.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Session SFTP, seulement coffre ouvert (compte comme une activité).
    async fn sftp_session(&self, id: u32) -> Result<Arc<Sftp>> {
        self.with_ws(async |_| Ok(())).await?;
        self.lock_sftp()
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("session SFTP {id}")))
    }

    pub async fn sftp_list(&self, id: u32, path: &str) -> Result<Vec<SftpEntry>> {
        self.sftp_session(id).await?.list(path).await
    }

    /// Télécharge dans le dossier des téléchargements ; rend le chemin local.
    pub async fn sftp_download(&self, id: u32, path: &str) -> Result<String> {
        let s = self.sftp_session(id).await?;
        let name = path
            .rsplit('/')
            .next()
            .filter(|n| !n.is_empty())
            .ok_or_else(|| Error::Invalid("chemin distant invalide".into()))?;
        let dir = self
            .download_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let local = dir.join(name);
        s.download(path, &local).await?;
        Ok(local.display().to_string())
    }

    /// Envoie un fichier lu par la page (glisser-déposer ou sélecteur).
    pub async fn sftp_upload(&self, id: u32, dir: &str, name: &str, data: &[u8]) -> Result<()> {
        if name.is_empty() || name.contains('/') {
            return Err(Error::Invalid("nom de fichier invalide".into()));
        }
        let s = self.sftp_session(id).await?;
        s.write(&rackline_core::sftp::join(dir, name), data).await
    }

    pub async fn sftp_mkdir(&self, id: u32, path: &str) -> Result<()> {
        self.sftp_session(id).await?.mkdir(path).await
    }

    pub async fn sftp_rename(&self, id: u32, from: &str, to: &str) -> Result<()> {
        self.sftp_session(id).await?.rename(from, to).await
    }

    pub async fn sftp_remove(&self, id: u32, path: &str, is_dir: bool) -> Result<()> {
        self.sftp_session(id).await?.remove(path, is_dir).await
    }

    pub async fn sftp_close(&self, id: u32) {
        let s = self.lock_sftp().remove(&id);
        if let Some(s) = s.and_then(|s| Arc::try_unwrap(s).ok()) {
            s.close().await;
        }
    }

    // ---------- Commandes groupées ----------

    fn lock_batches(&self) -> std::sync::MutexGuard<'_, HashMap<u32, rackline_core::batch::Batch>> {
        self.batches.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Vrai si la commande peut modifier les machines (confirmation).
    pub fn batch_needs_confirmation(&self, command: &str) -> bool {
        rackline_core::batch::needs_confirmation(command)
    }

    /// Lance `command` sur les hôtes `host_ids` ; rend l'id de la commande.
    pub async fn batch_start(
        &self,
        host_ids: &[Id],
        command: &str,
        parallel: usize,
        timeout_secs: u64,
    ) -> Result<u32> {
        let command = command.trim();
        if command.is_empty() {
            return Err(Error::Invalid("commande vide".into()));
        }
        if host_ids.is_empty() {
            return Err(Error::Invalid("aucune machine cochée".into()));
        }
        let batch = self
            .with_ws(async |ws| {
                let all = ws.hosts().await?;
                let hosts: Vec<Host> = all
                    .into_iter()
                    .filter(|h| host_ids.contains(&h.id))
                    .collect();
                Ok(ws
                    .run_batch(&hosts, command, parallel, Duration::from_secs(timeout_secs))
                    .await)
            })
            .await?;
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        self.lock_batches().insert(id, batch);
        Ok(id)
    }

    /// État de la commande ; la sortie complète de `selected` est jointe.
    pub fn batch_state(&self, id: u32, selected: Option<Id>) -> Result<BatchView> {
        use rackline_core::batch::{RunState, fmt_duration, fmt_timeout};
        let mut map = self.lock_batches();
        let b = map
            .get_mut(&id)
            .ok_or_else(|| Error::NotFound(format!("commande groupée {id}")))?;
        b.pump();
        let s = b.summary();
        Ok(BatchView {
            command: b.command.clone(),
            parallel: b.parallel,
            timeout: fmt_timeout(b.timeout.as_secs()),
            elapsed: fmt_duration(b.started.elapsed()),
            ok: s.ok,
            failed: s.failed,
            unreachable: s.unreachable,
            running: s.running,
            queued: s.queued,
            finished: b.finished(),
            hosts: b
                .hosts
                .iter()
                .map(|h| BatchHostView {
                    id: h.id,
                    name: h.name.clone(),
                    state: match &h.state {
                        RunState::Queued => "queued",
                        RunState::Running => "running",
                        RunState::Done(Some(0)) => "ok",
                        RunState::Done(_) => "failed",
                        RunState::Failed(_) => "unreachable",
                    },
                    code: match h.state {
                        RunState::Done(c) => c,
                        _ => None,
                    },
                    duration: h.elapsed().map(fmt_duration),
                    last_line: h.last_line(),
                    output: (Some(h.id) == selected).then(|| h.output.clone()),
                })
                .collect(),
        })
    }

    /// Relance la commande sur les échecs ; rend l'id de la nouvelle.
    pub async fn batch_rerun(&self, id: u32) -> Result<u32> {
        let (ids, command, parallel, timeout) = {
            let map = self.lock_batches();
            let b = map
                .get(&id)
                .ok_or_else(|| Error::NotFound(format!("commande groupée {id}")))?;
            (b.failed_ids(), b.command.clone(), b.parallel, b.timeout)
        };
        if ids.is_empty() {
            return Err(Error::Invalid("aucun échec à relancer".into()));
        }
        self.batch_start(&ids, &command, parallel, timeout.as_secs())
            .await
    }

    /// Enregistre toutes les sorties dans le dossier des téléchargements.
    pub fn batch_save(&self, id: u32) -> Result<String> {
        let report = self
            .lock_batches()
            .get(&id)
            .map(|b| b.report())
            .ok_or_else(|| Error::NotFound(format!("commande groupée {id}")))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = self
            .download_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .join(format!("rackline-commande-{stamp}.log"));
        std::fs::write(&path, report)?;
        Ok(path.display().to_string())
    }

    /// Ferme l'onglet : arrête ce qui tourne encore.
    pub fn batch_close(&self, id: u32) {
        self.lock_batches().remove(&id);
    }

    pub fn ssh_count(&self) -> usize {
        self.lock_sessions().len()
    }

    /// Métriques d'un hôte, lues par SSH. L'espace de travail n'est tenu
    /// que le temps de préparer la connexion.
    pub async fn host_metrics(&self, host_id: Id) -> Result<RemoteMetrics> {
        let job = self
            .with_ws(async |ws| {
                let host = ws.host(host_id).await?;
                ws.metrics_job(&host).await
            })
            .await?;
        job.await
    }

    /// Oublie les empreintes d'un hôte (réinstallation).
    pub async fn forget_host_keys(&self, host_id: Id) -> Result<()> {
        self.with_ws(async |ws| ws.db.forget_host_keys(host_id).await)
            .await
    }

    pub async fn tree(&self) -> Result<Tree> {
        self.with_ws(async |ws| ws.tree().await).await
    }

    pub async fn host_detail(&self, id: Id) -> Result<HostDetail> {
        self.with_ws(async |ws| {
            let host = ws.host(id).await?;
            let tree = ws.tree().await?;
            let credential = match host.credential_id {
                Some(c) => {
                    let c = ws.credential(c).await?;
                    Some(format!("{} ({})", c.name, c.username))
                }
                None => None,
            };
            let ssh_key = match host.ssh_key_id {
                Some(k) => Some(ws.ssh_key(k).await?.name),
                None => None,
            };
            let fingerprints = ws
                .known_hosts(id)
                .await?
                .into_iter()
                .map(|k| format!("{} {}", k.key_type, k.fingerprint))
                .collect();
            let public = ws
                .db
                .public_hosts()
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|p| p.host_id == id);
            Ok(HostDetail {
                public,
                category_path: host.category_id.and_then(|c| tree.path_of(c)),
                host,
                credential,
                ssh_key,
                fingerprints,
            })
        })
        .await
    }

    pub async fn save_host(&self, form: HostForm) -> Result<Host> {
        let kind: HostKind = form.kind.parse()?;
        let new = NewHost {
            category_id: form.category_id,
            name: form.name,
            address: form.address,
            port: form.port,
            kind,
            credential_id: form.credential_id,
            ssh_key_id: form.ssh_key_id,
            wg_profile_id: None,
            notes: form.notes,
        };
        self.with_ws_write(async |ws| {
            let h = match form.id {
                Some(id) => ws.db.update_host(id, &new).await?,
                None => ws.db.create_host(&new).await?,
            };
            if let Some(public) = form.public {
                let name = match form.public_name.trim() {
                    "" => h.name.as_str(),
                    n => n,
                };
                ws.db
                    .set_public_host(h.id, public.then_some((name, form.public_group.as_str())))
                    .await?;
            }
            Ok(h)
        })
        .await
    }

    /// Page de statut : réglages, hôtes (publiés ou non) et sondes.
    pub async fn status_page(&self) -> Result<StatusPageView> {
        self.with_ws(async |ws| {
            let public = ws.db.public_hosts().await?;
            let mut hosts = ws.hosts().await?;
            hosts.sort_by_key(|h| h.name.to_lowercase());
            Ok(StatusPageView {
                settings: ws.db.status_settings().await?,
                hosts: hosts
                    .into_iter()
                    .map(|h| {
                        let p = public.iter().find(|p| p.host_id == h.id);
                        PublicHostView {
                            id: h.id,
                            public: p.is_some(),
                            public_name: p.map_or(h.name.clone(), |p| p.public_name.clone()),
                            public_group: p.map(|p| p.public_group.clone()).unwrap_or_default(),
                            name: h.name,
                        }
                    })
                    .collect(),
                probes: ws.db.probes().await?,
            })
        })
        .await
    }

    /// Enregistre les réglages de la page et la publication des hôtes.
    pub async fn save_status_page(
        &self,
        settings: rackline_core::statut::Settings,
        hosts: Vec<PublicHostView>,
    ) -> Result<()> {
        self.with_ws_write(async |ws| {
            ws.db.save_status_settings(&settings).await?;
            for h in &hosts {
                ws.db
                    .set_public_host(
                        h.id,
                        h.public
                            .then_some((h.public_name.as_str(), h.public_group.as_str())),
                    )
                    .await?;
            }
            Ok(())
        })
        .await
    }

    /// Crée (sans `id`) ou modifie une sonde web.
    pub async fn save_probe(
        &self,
        id: Option<Id>,
        probe: rackline_core::statut::NewProbe,
    ) -> Result<rackline_core::statut::Probe> {
        self.with_ws_write(async |ws| match id {
            Some(id) => ws.db.update_probe(id, &probe).await,
            None => ws.db.create_probe(&probe).await,
        })
        .await
    }

    pub async fn delete_probe(&self, id: Id) -> Result<()> {
        self.with_ws_write(async |ws| ws.db.delete_probe(id).await)
            .await
    }

    pub async fn delete_host(&self, id: Id) -> Result<()> {
        self.with_ws_write(async |ws| ws.db.delete_host(id).await)
            .await
    }

    pub async fn move_host(&self, id: Id, category_id: Option<Id>) -> Result<()> {
        self.with_ws_write(async |ws| ws.db.move_host(id, category_id).await)
            .await
    }

    pub async fn create_category(&self, parent_id: Option<Id>, name: &str) -> Result<Id> {
        self.with_ws_write(async |ws| Ok(ws.db.create_category(parent_id, name).await?.id))
            .await
    }

    pub async fn update_category(&self, id: Id, name: &str, parent_id: Option<Id>) -> Result<()> {
        self.with_ws_write(async |ws| {
            ws.db.rename_category(id, name).await?;
            if ws.category(id).await?.parent_id != parent_id {
                ws.db.move_category(id, parent_id).await?;
            }
            Ok(())
        })
        .await
    }

    pub async fn shift_category(&self, id: Id, delta: i32) -> Result<()> {
        self.with_ws_write(async |ws| ws.db.shift_category(id, delta).await)
            .await
    }

    pub async fn delete_category(&self, id: Id) -> Result<()> {
        self.with_ws_write(async |ws| ws.db.delete_category(id).await)
            .await
    }

    pub async fn vault(&self) -> Result<VaultView> {
        self.with_ws(async |ws| {
            Ok(VaultView {
                credentials: ws
                    .db
                    .credentials()
                    .await?
                    .into_iter()
                    .map(|c| CredentialView {
                        id: c.id,
                        name: c.name,
                        username: c.username,
                    })
                    .collect(),
                keys: ws
                    .db
                    .ssh_keys()
                    .await?
                    .into_iter()
                    .map(|k| KeyView {
                        id: k.id,
                        name: k.name,
                        key_type: k.key_type,
                        public_key: k.public_key,
                    })
                    .collect(),
            })
        })
        .await
    }

    pub async fn add_credential(&self, name: &str, username: &str, password: &str) -> Result<Id> {
        if name.trim().is_empty() || username.trim().is_empty() {
            return Err(Error::Invalid("nom et utilisateur obligatoires".into()));
        }
        self.with_ws_write(async |ws| {
            let key = ws.key().clone();
            ws.db
                .create_credential(&key, name, username, password)
                .await
        })
        .await
    }

    /// Importe une clé : `private_key` est le contenu OpenSSH, ou un chemin
    /// de fichier (la clé publique est alors lue dans `<fichier>.pub`).
    pub async fn import_key(&self, name: &str, private_key: &str, public_key: &str) -> Result<Id> {
        let (private, public) = read_key_material(private_key, public_key)?;
        let key_type = public
            .split_whitespace()
            .next()
            .unwrap_or("inconnu")
            .to_owned();
        self.with_ws_write(async |ws| {
            let key = ws.key().clone();
            ws.db
                .create_ssh_key(&key, name, &key_type, public.trim(), &private)
                .await
        })
        .await
    }

    /// Importe des hôtes depuis `~/.ssh/config` ou un export mRemoteNG.
    pub async fn import_hosts(
        &self,
        source: &str,
        path: &str,
        category_id: Option<Id>,
    ) -> Result<rackline_core::import::Report> {
        use rackline_core::import::{Source, expand_home, read};
        let hosts = read(Source::parse(source)?, &expand_home(path.trim()))?;
        if hosts.is_empty() {
            return Err(Error::Invalid(
                "aucun hôte SSH trouvé dans ce fichier".into(),
            ));
        }
        self.with_ws_write(async |ws| ws.import_hosts(&hosts, category_id).await)
            .await
    }

    // ---------- sauvegarde chiffrée ----------

    /// Compteurs actuels et chemin proposé pour l'export.
    pub async fn backup_info(&self) -> Result<BackupInfo> {
        let counts = self.with_ws(async |ws| ws.backup_counts().await).await?;
        let dir = self
            .download_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        Ok(BackupInfo {
            counts,
            default_path: dir.join(backup::default_file_name()).display().to_string(),
        })
    }

    /// Écrit une sauvegarde chiffrée ; rend un résumé de son contenu.
    pub async fn backup_export(
        &self,
        path: &str,
        contents: backup::Contents,
        password: &str,
    ) -> Result<String> {
        let path = rackline_core::import::expand_home(path.trim());
        if path.as_os_str().is_empty() {
            return Err(Error::Invalid("fichier de sauvegarde à choisir".into()));
        }
        let b = self
            .with_ws(async |ws| ws.export_backup(contents).await)
            .await?;
        b.write(&path, password)?;
        Ok(b.counts().summary())
    }

    /// Ouvre une sauvegarde et calcule l'aperçu, sans rien écrire.
    pub async fn backup_inspect(
        &self,
        path: &str,
        password: &str,
        mode: backup::Mode,
    ) -> Result<BackupPreview> {
        let b = read_backup(path, password)?;
        let preview = self
            .with_ws(async |ws| ws.restore_preview(&b, mode).await)
            .await?;
        Ok(BackupPreview {
            created: b.created_at(),
            origin: b.origin().to_owned(),
            contents: b.counts().summary(),
            preview: preview.summary(),
        })
    }

    /// Restaure ; rend le bilan.
    pub async fn backup_restore(
        &self,
        path: &str,
        password: &str,
        mode: backup::Mode,
    ) -> Result<String> {
        let b = read_backup(path, password)?;
        let done = self
            .with_ws_write(async |ws| ws.restore_backup(&b, mode).await)
            .await?;
        Ok(done.summary())
    }

    pub async fn delete_credential(&self, id: Id) -> Result<()> {
        self.with_ws_write(async |ws| ws.db.delete_credential(id).await)
            .await
    }

    pub async fn delete_key(&self, id: Id) -> Result<()> {
        self.with_ws_write(async |ws| ws.db.delete_ssh_key(id).await)
            .await
    }

    pub async fn settings(&self) -> Result<Settings> {
        self.with_ws(async |ws| {
            let c = &ws.config;
            Ok(Settings {
                tunnel_enabled: c.tunnel.enabled,
                tunnel_address: c.tunnel.address.clone(),
                peer_public_key: c.tunnel.peer_public_key.clone(),
                endpoint: c.tunnel.endpoint.clone(),
                allowed_ips: c.tunnel.allowed_ips.clone(),
                keepalive: c.tunnel.keepalive,
                private_key: String::new(),
                has_private_key: c.tunnel.private_key.is_some(),
                preshared_key: String::new(),
                has_preshared_key: c.tunnel.preshared_key.is_some(),
                public_key: ws.wg_public_key().unwrap_or_default(),
                lock_after_minutes: c.vault.lock_after_minutes,
            })
        })
        .await
    }

    pub async fn save_settings(&self, s: Settings) -> Result<()> {
        self.with_ws(async |ws| {
            ws.apply_tunnel(&rackline_core::config::TunnelInput {
                enabled: s.tunnel_enabled,
                address: s.tunnel_address.clone(),
                peer_public_key: s.peer_public_key.clone(),
                endpoint: s.endpoint.clone(),
                allowed_ips: s.allowed_ips.clone(),
                keepalive: s.keepalive,
                private_key: s.private_key.clone(),
                preshared_key: s.preshared_key.clone(),
            })?;
            ws.config.vault.lock_after_minutes = s.lock_after_minutes;
            ws.save_config()
        })
        .await
    }
}

/// Lit une clé privée (contenu ou chemin) et sa clé publique.
fn read_key_material(
    private_key: &str,
    public_key: &str,
) -> Result<(zeroize::Zeroizing<String>, String)> {
    let trimmed = private_key.trim();
    let (private, default_pub) = if trimmed.contains("PRIVATE KEY") {
        (zeroize::Zeroizing::new(trimmed.to_owned()), None)
    } else {
        let path = expand_home(trimmed);
        let text = std::fs::read_to_string(&path)?;
        (
            zeroize::Zeroizing::new(text),
            Some(format!("{}.pub", path.display())),
        )
    };
    if !private.contains("PRIVATE KEY") {
        return Err(Error::Invalid("ce n'est pas une clé privée OpenSSH".into()));
    }
    let public = match (public_key.trim(), default_pub) {
        (p, _) if p.starts_with("ssh-") || p.starts_with("ecdsa-") => p.to_owned(),
        ("", Some(path)) => std::fs::read_to_string(path)?,
        ("", None) => return Err(Error::Invalid("clé publique manquante".into())),
        (p, _) => std::fs::read_to_string(expand_home(p))?,
    };
    Ok((private, public))
}

fn expand_home(p: &str) -> PathBuf {
    match (
        p.strip_prefix("~/"),
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")),
    ) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(p),
    }
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;

fn read_backup(path: &str, password: &str) -> Result<backup::Backup> {
    let path = rackline_core::import::expand_home(path.trim());
    if path.as_os_str().is_empty() {
        return Err(Error::Invalid("fichier de sauvegarde à choisir".into()));
    }
    backup::Backup::read(&path, password)
}
