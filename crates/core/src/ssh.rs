//! Client SSH intégré : connexion, vérification d'empreinte et shell
//! interactif.
//!
//! La clé de l'hôte est vérifiée à chaque connexion (TOFU) : la première
//! empreinte est enregistrée, une empreinte différente ensuite bloque la
//! connexion. Le shell tourne dans une tâche tokio : l'interface lui envoie
//! des [`ShellCmd`] et reçoit des [`ShellEvent`]. Il ne dépend pas de
//! l'espace de travail : une session reste ouverte quand le coffre se
//! verrouille.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::error::{Error, Result};

/// Délai maximal pour joindre l'hôte.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Méthode d'authentification, essayées dans l'ordre.
pub enum Auth {
    Password(Zeroizing<String>),
    /// Clé privée OpenSSH (texte).
    Key(Zeroizing<String>),
}

/// Où et comment se connecter.
pub struct Target {
    pub address: String,
    pub port: u16,
    pub user: String,
    pub auth: Vec<Auth>,
}

/// Clé présentée par l'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    pub key_type: String,
    pub fingerprint: String,
}

/// Commande envoyée au shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellCmd {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

/// Ce qui sort du shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    Data(Vec<u8>),
    /// Session terminée (code de sortie s'il est connu).
    Closed(Option<u32>),
}

/// Shell interactif ouvert.
pub struct Shell {
    tx: mpsc::UnboundedSender<ShellCmd>,
    pub events: mpsc::UnboundedReceiver<ShellEvent>,
}

impl Shell {
    pub fn write(&self, data: &[u8]) {
        let _ = self.tx.send(ShellCmd::Data(data.to_vec()));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.tx.send(ShellCmd::Resize(cols.into(), rows.into()));
    }

    pub fn close(&self) {
        let _ = self.tx.send(ShellCmd::Close);
    }

    /// Sépare l'envoi (clonable) de la réception des événements.
    pub fn split(self) -> (ShellWriter, mpsc::UnboundedReceiver<ShellEvent>) {
        (ShellWriter(self.tx), self.events)
    }

    /// Événements déjà arrivés, sans attendre.
    pub fn drain(&mut self) -> Vec<ShellEvent> {
        let mut out = Vec::new();
        while let Ok(e) = self.events.try_recv() {
            out.push(e);
        }
        out
    }
}

/// Côté envoi d'un shell, après [`Shell::split`].
#[derive(Clone)]
pub struct ShellWriter(mpsc::UnboundedSender<ShellCmd>);

impl ShellWriter {
    pub fn write(&self, data: &[u8]) {
        let _ = self.0.send(ShellCmd::Data(data.to_vec()));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.0.send(ShellCmd::Resize(cols.into(), rows.into()));
    }

    pub fn close(&self) {
        let _ = self.0.send(ShellCmd::Close);
    }
}

/// Empreinte d'une clé publique, au format d'OpenSSH (`SHA256:…`).
pub fn host_key(key: &PublicKeyOrCertificate) -> HostKey {
    let key = key.public_key();
    HostKey {
        key_type: key.algorithm().as_str().to_owned(),
        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
    }
}

/// La clé présentée est-elle acceptable ? Aucune clé connue : on accepte
/// (premier contact). Sinon elle doit correspondre à une clé connue.
pub fn key_accepted(known: &[HostKey], presented: &HostKey) -> bool {
    known.is_empty() || known.contains(presented)
}

pub(crate) struct Handler {
    known: Vec<HostKey>,
    seen: Arc<Mutex<Option<HostKey>>>,
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let k = host_key(key);
        let ok = key_accepted(&self.known, &k);
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(k);
        Ok(ok)
    }
}

pub(crate) fn ssh_err(e: impl std::fmt::Display) -> Error {
    Error::Ssh(e.to_string())
}

/// Se connecte, vérifie la clé de l'hôte et s'authentifie. Rend la
/// session et la clé présentée (à enregistrer au premier contact).
/// Algorithmes proposés aux serveurs, du plus sûr au plus ancien : le serveur
/// choisit le premier qu'il connaît. Les anciens (AES-CBC, HMAC-SHA1,
/// Diffie-Hellman SHA-1) ne servent qu'aux équipements qui n'ont rien d'autre
/// (vieux RouterOS, Cisco IOS, SwOS…).
pub fn preferred() -> russh::Preferred {
    use russh::{cipher, kex, mac};
    use std::borrow::Cow;
    russh::Preferred {
        kex: Cow::Owned(vec![
            kex::CURVE25519,
            kex::CURVE25519_PRE_RFC_8731,
            kex::ECDH_SHA2_NISTP256,
            kex::ECDH_SHA2_NISTP384,
            kex::ECDH_SHA2_NISTP521,
            kex::DH_GEX_SHA256,
            kex::DH_G16_SHA512,
            kex::DH_G18_SHA512,
            kex::DH_G14_SHA256,
            kex::DH_G14_SHA1,
            kex::DH_GEX_SHA1,
            kex::DH_G1_SHA1,
            kex::EXTENSION_SUPPORT_AS_CLIENT,
            kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
        ]),
        cipher: Cow::Owned(vec![
            cipher::CHACHA20_POLY1305,
            cipher::AES_256_GCM,
            cipher::AES_128_GCM,
            cipher::AES_256_CTR,
            cipher::AES_192_CTR,
            cipher::AES_128_CTR,
            cipher::AES_256_CBC,
            cipher::AES_192_CBC,
            cipher::AES_128_CBC,
        ]),
        mac: Cow::Owned(vec![
            mac::HMAC_SHA512_ETM,
            mac::HMAC_SHA256_ETM,
            mac::HMAC_SHA512,
            mac::HMAC_SHA256,
            mac::HMAC_SHA1_ETM,
            mac::HMAC_SHA1,
        ]),
        ..russh::Preferred::default()
    }
}

/// Méthode d'authentification qui a marché pour chaque `user@hôte:port`,
/// le temps que l'appli tourne. Elle est essayée d'abord aux connexions
/// suivantes : chaque échec (une clé refusée avant le bon mot de passe) est
/// journalisé par l'hôte, et les protections anti-bruteforce (RouterOS,
/// fail2ban) finissent par bloquer l'adresse après quelques relevés.
static AUTH_MEMO: std::sync::LazyLock<Mutex<std::collections::HashMap<String, bool>>> =
    std::sync::LazyLock::new(Default::default);

fn is_key(a: &Auth) -> bool {
    matches!(a, Auth::Key(_))
}

/// Les méthodes, celle qui a marché la dernière fois en tête.
fn ordered_auth<'a>(memo_key: &str, auth: &'a [Auth]) -> Vec<&'a Auth> {
    let mut v: Vec<&Auth> = auth.iter().collect();
    let known = AUTH_MEMO
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(memo_key)
        .copied();
    if let Some(key_first) = known {
        // Tri stable : l'ordre de la fiche est gardé pour le reste.
        v.sort_by_key(|a| is_key(a) != key_first);
    }
    v
}

fn remember_auth(memo_key: String, auth: &Auth) {
    AUTH_MEMO
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(memo_key, is_key(auth));
}

pub(crate) async fn connect(
    target: &Target,
    known: &[HostKey],
) -> Result<(client::Handle<Handler>, HostKey)> {
    let seen = Arc::new(Mutex::new(None));
    let handler = Handler {
        known: known.to_vec(),
        seen: seen.clone(),
    };
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        preferred: preferred(),
        ..Default::default()
    });
    let addr = (target.address.as_str(), target.port);
    let connected = tokio::time::timeout(CONNECT_TIMEOUT, client::connect(config, addr, handler))
        .await
        .map_err(|_| {
            Error::Ssh(format!(
                "{}:{} injoignable (délai dépassé)",
                target.address, target.port
            ))
        })?;
    let presented = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let session = match (connected, presented.clone()) {
        (Ok(s), _) => s,
        (Err(_), Some(k)) if !key_accepted(known, &k) => {
            return Err(Error::HostKeyChanged(format!(
                "{} {}",
                k.key_type, k.fingerprint
            )));
        }
        (Err(e), _) => return Err(ssh_err(e)),
    };
    let presented = presented.ok_or_else(|| Error::Ssh("aucune clé d'hôte reçue".into()))?;

    let mut session = session;
    let mut authenticated = false;
    let memo_key = format!("{}@{}:{}", target.user, target.address, target.port);
    for auth in ordered_auth(&memo_key, &target.auth) {
        let res = match auth {
            Auth::Password(pw) => session
                .authenticate_password(&target.user, pw.as_str())
                .await
                .map_err(ssh_err)?,
            Auth::Key(pem) => {
                let key = russh::keys::decode_secret_key(pem, None)
                    .map_err(|e| Error::Ssh(format!("clé privée illisible : {e}")))?;
                let hash = session
                    .best_supported_rsa_hash()
                    .await
                    .map_err(ssh_err)?
                    .flatten();
                session
                    .authenticate_publickey(
                        &target.user,
                        PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                    )
                    .await
                    .map_err(ssh_err)?
            }
        };
        if res.success() {
            remember_auth(memo_key, auth);
            authenticated = true;
            break;
        }
    }
    if !authenticated {
        return Err(Error::Ssh(format!(
            "authentification refusée pour {}",
            target.user
        )));
    }

    Ok((session, presented))
}

/// Exécute une commande et rend sa sortie standard (sans pseudo-terminal).
pub async fn exec(target: &Target, known: &[HostKey], command: &str) -> Result<(String, HostKey)> {
    let (session, presented) = connect(target, known).await?;
    let mut channel = session.channel_open_session().await.map_err(ssh_err)?;
    channel.exec(true, command).await.map_err(ssh_err)?;
    let mut out = Vec::new();
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } => out.extend_from_slice(&data),
            ChannelMsg::Eof | ChannelMsg::Close => break,
            _ => {}
        }
    }
    let _ = session
        .disconnect(Disconnect::ByApplication, "", "fr")
        .await;
    Ok((String::from_utf8_lossy(&out).into_owned(), presented))
}

/// Exécute une commande en passant sa sortie (standard et erreur) au fil de
/// l'eau à `output`. Rend le code de sortie (absent si l'hôte n'en donne
/// pas) et la clé présentée. Le délai `timeout` couvre la connexion et
/// l'exécution.
pub async fn run(
    target: &Target,
    known: &[HostKey],
    command: &str,
    timeout: Duration,
    mut output: impl FnMut(String) + Send,
) -> Result<(Option<u32>, HostKey)> {
    let work = async {
        let (session, presented) = connect(target, known).await?;
        let mut channel = session.channel_open_session().await.map_err(ssh_err)?;
        channel.exec(true, command).await.map_err(ssh_err)?;
        let mut code = None;
        // Le code de sortie arrive souvent après la fin des données : on lit
        // jusqu'à la fermeture du canal.
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    output(String::from_utf8_lossy(&data).into_owned());
                }
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        let _ = session
            .disconnect(Disconnect::ByApplication, "", "fr")
            .await;
        Ok((code, presented))
    };
    tokio::time::timeout(timeout, work).await.map_err(|_| {
        Error::Ssh(format!(
            "délai dépassé ({} s) pour {}:{}",
            timeout.as_secs(),
            target.address,
            target.port
        ))
    })?
}

/// Se connecte, vérifie la clé de l'hôte, s'authentifie et ouvre un shell
/// avec un pseudo-terminal `cols`×`rows`. Rend aussi la clé présentée,
/// pour l'enregistrer au premier contact.
pub async fn open_shell(
    target: &Target,
    known: &[HostKey],
    cols: u16,
    rows: u16,
) -> Result<(Shell, HostKey)> {
    let (session, presented) = connect(target, known).await?;
    let mut channel = session.channel_open_session().await.map_err(ssh_err)?;
    channel
        .request_pty(false, "xterm-256color", cols.into(), rows.into(), 0, 0, &[])
        .await
        .map_err(ssh_err)?;
    channel.request_shell(false).await.map_err(ssh_err)?;

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut code = None;
        loop {
            tokio::select! {
                msg = channel.wait() => match msg {
                    Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        let _ = ev_tx.send(ShellEvent::Data(data.to_vec()));
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                    Some(_) => {}
                },
                cmd = cmd_rx.recv() => match cmd {
                    Some(ShellCmd::Data(d)) => {
                        if channel.data_bytes(d).await.is_err() {
                            break;
                        }
                    }
                    Some(ShellCmd::Resize(c, r)) => {
                        let _ = channel.window_change(c, r, 0, 0).await;
                    }
                    Some(ShellCmd::Close) | None => {
                        let _ = channel.close().await;
                        break;
                    }
                },
            }
        }
        let _ = session
            .disconnect(Disconnect::ByApplication, "", "fr")
            .await;
        let _ = ev_tx.send(ShellEvent::Closed(code));
    });
    Ok((
        Shell {
            tx: cmd_tx,
            events: ev_rx,
        },
        presented,
    ))
}

#[cfg(test)]
mod tests;
