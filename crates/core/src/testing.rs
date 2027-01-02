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

/// Paire de clés Ed25519 jetable, au format OpenSSH.
pub fn ed25519_key() -> russh::keys::PrivateKey {
    let seed = crate::vault::random_bytes::<32>().expect("aléa");
    russh::keys::PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(
        &seed,
    ))
}

/// Texte OpenSSH d'une clé privée.
pub fn openssh_pem(key: &russh::keys::PrivateKey) -> zeroize::Zeroizing<String> {
    key.to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .expect("encodage OpenSSH")
}

/// Serveur SSH de test (en mémoire, port local aléatoire).
///
/// Accepte `admin` / `secret` et la clé [`TestSsh::client_key`]. Le shell
/// dit bonjour, renvoie ce qu'il reçoit, annonce les changements de
/// taille et se ferme sur `exit`.
pub struct TestSsh {
    pub port: u16,
    /// Dossier servi en SFTP (dossier de départ de la session).
    pub sftp_root: PathBuf,
    pub host_key: crate::ssh::HostKey,
    pub client_key: zeroize::Zeroizing<String>,
}

pub const SSH_USER: &str = "admin";

/// Sortie du script Linux sur une Debian/Proxmox (serveur de test).
pub const LINUX_OUTPUT: &str = "#os
PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"
NAME=\"Debian GNU/Linux\"
#kernel
6.8.12-5-pve
#uptime
1051200.42 3921000.10
#cpus
16
#load
2.15 1.80 1.42 3/812 40211
#netdev
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 5000000   100    0    0    0     0          0         0  5000000   100    0    0    0     0       0          0
  eno1: 1000000000 900000 0 0 0 0 0 0 400000000 500000 0 0 0 0 0 0
 vmbr0: 990000000 800000 0 0 0 0 0 0 390000000 400000 0 0 0 0 0 0
#stat
cpu  1000 0 500 8000 500 0 0 0 0 0
cpu  1100 0 550 8300 550 0 0 0 0 0
#netdev2
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 6000000   110    0    0    0     0          0         0  6000000   110    0    0    0     0       0          0
  eno1: 1002097152 901000 0 0 0 0 0 0 400524288 500500 0 0 0 0 0 0
 vmbr0: 991000000 800500 0 0 0 0 0 0 391000000 400500 0 0 0 0 0 0
#mem
MemTotal:       32768000 kB
MemFree:         1000000 kB
MemAvailable:   19660800 kB
SwapTotal:       4194304 kB
SwapFree:        3145728 kB
#df
Filesystem     1024-blocks      Used Available Capacity Mounted on
/dev/mapper/pve-root 98304000 49152000 49152000      50% /
#temp
48000
41500
#model
ProLiant DL360 Gen10
#pve
pve-manager/8.3.2/3e76eec21c4a14a7 (running kernel: 6.8.12-5-pve)
#net
eno1  lo  vmbr0
#fin
";

/// Sortie de `/system resource print; /system health print` (RouterOS 7).
pub const ROUTEROS_OUTPUT: &str = "                   uptime: 2w3d4h5m6s
                  version: 7.16.1 (stable)
               build-time: 2024-10-10 14:03:32
                 free-memory: 896.0MiB
             total-memory: 1024.0MiB
                      cpu: ARM64
                cpu-count: 4
                 cpu-load: 3%
           free-hdd-space: 900.5MiB
          total-hdd-space: 1024.0MiB
        architecture-name: arm64
               board-name: RB5009UG+S+
                 platform: MikroTik
Columns: NAME, VALUE, TYPE
#  NAME              VALUE  TYPE
0  cpu-temperature   45     C
1  board-temperature 38     C
";
pub const SSH_PASSWORD: &str = "secret";

struct SshServer {
    client_key: russh::keys::PublicKey,
    /// Dossier servi par le sous-système SFTP.
    sftp_root: PathBuf,
    /// Canaux ouverts, gardés jusqu'à leur requête (shell, exec, sftp).
    channels: std::collections::HashMap<russh::ChannelId, russh::Channel<russh::server::Msg>>,
    /// Canaux relayés vers `sftp-server` (pas d'écho dessus).
    sftp: std::collections::HashSet<russh::ChannelId>,
}

impl Clone for SshServer {
    fn clone(&self) -> Self {
        Self {
            client_key: self.client_key.clone(),
            sftp_root: self.sftp_root.clone(),
            channels: Default::default(),
            sftp: Default::default(),
        }
    }
}

/// Chemin du `sftp-server` d'OpenSSH, s'il est installé.
pub fn sftp_server_bin() -> Option<PathBuf> {
    [
        "/usr/lib/openssh/sftp-server",
        "/usr/libexec/openssh/sftp-server",
        "/usr/lib/ssh/sftp-server",
        "/usr/libexec/sftp-server",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

impl russh::server::Handler for SshServer {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<russh::server::Auth, Self::Error> {
        Ok(if user == SSH_USER && password == SSH_PASSWORD {
            russh::server::Auth::Accept
        } else {
            russh::server::Auth::reject()
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: russh::server::VerifiedPublicKey<'_>,
    ) -> Result<russh::server::Auth, Self::Error> {
        Ok(if user == SSH_USER && key.public_key == &self.client_key {
            russh::server::Auth::Accept
        } else {
            russh::server::Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: russh::Channel<russh::server::Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    /// Sous-système `sftp` : relayé vers le vrai `sftp-server` d'OpenSSH,
    /// démarré dans `sftp_root`.
    async fn subsystem_request(
        &mut self,
        channel: russh::ChannelId,
        name: &str,
        session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        let (Some(ch), Some(bin), "sftp") =
            (self.channels.remove(&channel), sftp_server_bin(), name)
        else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        let child = tokio::process::Command::new(bin)
            .arg("-d")
            .arg(&self.sftp_root)
            .current_dir(&self.sftp_root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let Ok(mut child) = child else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        self.sftp.insert(channel);
        session.channel_success(channel)?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        tokio::spawn(async move {
            if let (Some(stdin), Some(stdout)) = (stdin, stdout) {
                let mut io = tokio::io::join(stdout, stdin);
                let mut stream = ch.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut io).await;
            }
            let _ = child.kill().await;
        });
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: russh::ChannelId,
        session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        // Le shell est géré par `data` : on lâche le canal.
        self.channels.remove(&channel);
        session.data(channel, &b"bienvenue sur test\r\n"[..])?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: russh::ChannelId,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        session.data(channel, format!("taille {cols}x{rows}\r\n").into_bytes())?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: russh::ChannelId,
        command: &[u8],
        session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        self.channels.remove(&channel);
        let command = String::from_utf8_lossy(command);
        // Commandes de test des commandes groupées.
        if let Some(text) = command.strip_prefix("echo ") {
            session.channel_success(channel)?;
            session.data(channel, format!("{text}\n").into_bytes())?;
            session.eof(channel)?;
            session.exit_status_request(channel, 0)?;
            session.close(channel)?;
            return Ok(());
        }
        if command.starts_with("fail") {
            session.channel_success(channel)?;
            session.extended_data(channel, 1, b"erreur simulee\n".to_vec())?;
            session.eof(channel)?;
            session.exit_status_request(channel, 3)?;
            session.close(channel)?;
            return Ok(());
        }
        if command.starts_with("sleep") {
            // Ne répond jamais : sert à tester le délai.
            session.channel_success(channel)?;
            return Ok(());
        }
        let out = if command.contains("#os") {
            LINUX_OUTPUT
        } else if command.starts_with("/system") {
            ROUTEROS_OUTPUT
        } else {
            "commande inconnue\n"
        };
        session.channel_success(channel)?;
        session.data(channel, out.as_bytes().to_vec())?;
        session.exit_status_request(channel, 0)?;
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: russh::ChannelId,
        data: &[u8],
        session: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        if self.sftp.contains(&channel) {
            return Ok(());
        }
        if data.starts_with(b"exit") {
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
        } else {
            session.data(channel, data.to_vec())?;
        }
        Ok(())
    }
}

/// Démarre un serveur SSH de test.
pub async fn ssh_server() -> TestSsh {
    ssh_server_with(russh::Preferred::default()).await
}

/// Serveur SSH de test limité aux algorithmes donnés (équipement ancien).
pub async fn ssh_server_with(preferred: russh::Preferred) -> TestSsh {
    use std::sync::Arc;
    let host = ed25519_key();
    let client = ed25519_key();
    let host_key = crate::ssh::host_key(&host.public_key().clone().into());
    let config = Arc::new(russh::server::Config {
        keys: vec![host],
        auth_rejection_time: std::time::Duration::from_millis(1),
        auth_rejection_time_initial: Some(std::time::Duration::ZERO),
        preferred,
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port local");
    let port = listener.local_addr().expect("adresse").port();
    let sftp_root = temp_dir("sftp");
    std::fs::create_dir_all(&sftp_root).expect("dossier sftp");
    let handler = SshServer {
        client_key: client.public_key().clone(),
        sftp_root: sftp_root.clone(),
        channels: Default::default(),
        sftp: Default::default(),
    };
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (config, handler) = (config.clone(), handler.clone());
            tokio::spawn(async move {
                if let Ok(s) = russh::server::run_stream(config, stream, handler).await {
                    let _ = s.await;
                }
            });
        }
    });
    TestSsh {
        port,
        host_key,
        client_key: openssh_pem(&client),
        sftp_root,
    }
}

/// Adresse du pair WireGuard de test dans le tunnel.
pub const WG_PEER_IP: std::net::Ipv4Addr = std::net::Ipv4Addr::new(10, 66, 0, 1);

/// Pair WireGuard de test, en mémoire : un vrai tunnel (boringtun + smoltcp)
/// qui écoute sur 127.0.0.1 et relaie les ports demandés.
pub struct WgPeer {
    pub tunnel: crate::tunnel::Tunnel,
    /// Configuration du côté client (activée, clé privée à part).
    pub client: crate::config::TunnelConfig,
    /// Clé privée du client, en base64.
    pub client_private_key: zeroize::Zeroizing<String>,
    /// Clé pré-partagée commune au pair et au client, en base64.
    pub preshared_key: zeroize::Zeroizing<String>,
}

/// Monte un pair WireGuard local (10.66.0.1) prêt à accepter le client
/// 10.66.0.2.
pub async fn wg_peer() -> WgPeer {
    use crate::config::TunnelConfig;
    use crate::tunnel::{Settings, Tunnel, generate_keypair};
    let (peer_priv, peer_pub) = generate_keypair().expect("clés");
    let (client_priv, client_pub) = generate_keypair().expect("clés");
    // Comme beaucoup de serveurs, le pair impose une clé pré-partagée.
    let (psk, _) = generate_keypair().expect("clés");
    let peer_conf = TunnelConfig {
        enabled: true,
        address: format!("{WG_PEER_IP}/24"),
        peer_public_key: client_pub,
        // Inconnu : appris au premier paquet du client (itinérance).
        endpoint: "127.0.0.1:9".into(),
        allowed_ips: "10.66.0.2/32".into(),
        keepalive: 0,
        // MTU de wg-quick côté serveur, plus petite côté client.
        mtu: 1420,
        private_key: None,
        preshared_key: None,
    };
    let settings = Settings::from_config(&peer_conf, &peer_priv, Some(&psk))
        .await
        .expect("réglages du pair");
    let tunnel = Tunnel::start(settings).await.expect("pair WireGuard");
    let client = TunnelConfig {
        enabled: true,
        address: "10.66.0.2/32".into(),
        peer_public_key: peer_pub,
        endpoint: format!("127.0.0.1:{}", tunnel.local_port),
        allowed_ips: "10.66.0.0/24".into(),
        keepalive: 0,
        mtu: crate::tunnel::DEFAULT_MTU,
        private_key: None,
        preshared_key: None,
    };
    WgPeer {
        tunnel,
        client,
        client_private_key: client_priv,
        preshared_key: psk,
    }
}

/// Fait passer la base d'une configuration de test par le pair WireGuard :
/// le pair relaie MariaDB sur 10.66.0.1:3306 et le client est activé.
pub fn route_db_through(path: &Path, master: &str, peer: &WgPeer) {
    let mut c = Config::load(path).expect("config");
    let db: std::net::SocketAddr = format!("{}:{}", c.database.host, c.database.port)
        .parse()
        .expect("adresse MariaDB");
    peer.tunnel.listen(3306, db);
    let local = c.unlock_local(master.as_bytes()).expect("coffre local");
    c.tunnel = peer.client.clone();
    c.set_wg_private_key(&local, &peer.client_private_key)
        .expect("clé");
    c.set_wg_psk_input(&local, &peer.preshared_key)
        .expect("clé pré-partagée");
    c.database.host = WG_PEER_IP.to_string();
    c.database.port = 3306;
    c.save(path).expect("config");
}

/// Serveur WireGuard de test qui relie plusieurs postes entre eux, comme
/// un routeur : il ne fait que transmettre les paquets d'un pair à l'autre.
pub struct WgHub {
    /// Un client prêt par poste : réglages et clé privée.
    pub clients: Vec<(crate::config::TunnelConfig, zeroize::Zeroizing<String>)>,
    tache: tokio::task::JoinHandle<()>,
}

impl Drop for WgHub {
    fn drop(&mut self) {
        self.tache.abort();
    }
}

/// Lance un serveur pour `n` postes, de 10.77.0.2 à 10.77.0.(n+1).
pub async fn wg_hub(n: u8) -> WgHub {
    use crate::tunnel::{generate_keypair, parse_key};
    use boringtun::noise::{Tunn, TunnResult};
    use boringtun::x25519::{PublicKey, StaticSecret};
    use std::net::{Ipv4Addr, SocketAddr};

    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("UDP");
    let endpoint = udp.local_addr().expect("adresse").to_string();
    let (hub_priv, hub_pub) = generate_keypair().expect("clés");
    let mut clients = Vec::new();
    let mut pairs: Vec<(Ipv4Addr, Tunn, Option<SocketAddr>)> = Vec::new();
    for i in 0..n {
        let (privee, publique) = generate_keypair().expect("clés");
        let ip = Ipv4Addr::new(10, 77, 0, i + 2);
        pairs.push((
            ip,
            Tunn::new(
                StaticSecret::from(parse_key(&hub_priv).expect("clé")),
                PublicKey::from(parse_key(&publique).expect("clé")),
                None,
                None,
                u32::from(i) + 1,
                None,
            ),
            None,
        ));
        clients.push((
            crate::config::TunnelConfig {
                enabled: true,
                address: format!("{ip}/32"),
                peer_public_key: hub_pub.clone(),
                endpoint: endpoint.clone(),
                // Seulement le serveur : les postes se joignent quand même.
                allowed_ips: "10.77.0.1/32".into(),
                keepalive: 1,
                ..Default::default()
            },
            privee,
        ));
    }
    let tache = tokio::spawn(async move {
        let (mut recu, mut buf, mut buf2) = (vec![0u8; 2048], vec![0u8; 2048], vec![0u8; 2048]);
        while let Ok((n, de)) = udp.recv_from(&mut recu).await {
            let mut transmettre = None;
            for (_, tunn, adresse) in &mut pairs {
                let mut entree = &recu[..n];
                let mut reconnu = false;
                loop {
                    match tunn.decapsulate(Some(de.ip()), entree, &mut buf) {
                        TunnResult::WriteToNetwork(out) => {
                            let _ = udp.send_to(out, de).await;
                            (reconnu, entree) = (true, &[]);
                        }
                        TunnResult::WriteToTunnelV4(p, _) => {
                            transmettre = Some(p.to_vec());
                            reconnu = true;
                            break;
                        }
                        TunnResult::Done => {
                            reconnu |= !entree.is_empty();
                            break;
                        }
                        _ => break,
                    }
                }
                if reconnu {
                    *adresse = Some(de);
                    break;
                }
            }
            let Some(p) = transmettre.filter(|p| p.len() >= 20) else {
                continue;
            };
            let vers = Ipv4Addr::new(p[16], p[17], p[18], p[19]);
            if let Some((_, tunn, Some(a))) = pairs.iter_mut().find(|(ip, ..)| *ip == vers)
                && let TunnResult::WriteToNetwork(out) = tunn.encapsulate(&p, &mut buf2)
            {
                let _ = udp.send_to(out, *a).await;
            }
        }
    });
    WgHub { clients, tache }
}

/// Deuxième poste sur la même base qu'une configuration de test.
pub fn autre_poste(path: &Path, tag: &str) -> PathBuf {
    let dir = temp_dir(tag);
    std::fs::create_dir_all(&dir).expect("dossier");
    let autre = dir.join("config.toml");
    std::fs::copy(path, &autre).expect("copie");
    autre
}

/// Service relais de test ; rend son adresse et sa tâche.
pub async fn relayeur(port: u16) -> (String, tokio::task::JoinHandle<()>) {
    let l = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("port du relais");
    let adresse = l.local_addr().expect("adresse").to_string();
    (adresse, tokio::spawn(crate::lien::relayeur::servir(l)))
}

/// Règle le site (port libre) et, s'il y en a un, le tunnel d'un poste.
pub fn regler_poste(
    path: &Path,
    master: &str,
    site: &str,
    client: Option<&(crate::config::TunnelConfig, zeroize::Zeroizing<String>)>,
) {
    let mut c = Config::load(path).expect("config");
    c.site = crate::config::SiteConfig {
        name: site.into(),
        port: 0,
        ..Default::default()
    };
    if let Some((t, cle)) = client {
        let local = c.unlock_local(master.as_bytes()).expect("coffre local");
        c.tunnel = t.clone();
        c.set_wg_private_key(&local, cle).expect("clé");
    }
    c.save(path).expect("config");
}

/// Serveur TCP d'écho sur 127.0.0.1 (ferme quand le client ferme).
pub async fn echo_server() -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("écho");
    let addr = l.local_addr().expect("adresse");
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                while let Ok(n) = s.read(&mut buf).await {
                    if n == 0 || s.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    addr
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
