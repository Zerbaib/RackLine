//! Tunnel WireGuard en espace utilisateur, optionnel.
//!
//! Rackline tourne en général sur le LAN : le tunnel est désactivé par
//! défaut et tout se fait en direct. Quand il est activé, le tunnel est
//! monté sans interface réseau ni droits root :
//!
//! - [`boringtun`] chiffre et déchiffre les paquets WireGuard, échangés en
//!   UDP avec le pair ;
//! - [`smoltcp`] fournit une pile TCP/IP virtuelle à l'intérieur du tunnel ;
//! - chaque destination joignable par le tunnel est exposée sur un port
//!   local (`127.0.0.1:port`) : sqlx et le client SSH s'y connectent comme
//!   à n'importe quel serveur.
//!
//! Une seule tâche (le « pilote ») possède l'état WireGuard et la pile
//! TCP. Les connexions locales lui parlent par un canal de commandes.
//! Elles gardent ce canal ouvert : une session SSH survit donc au
//! verrouillage de l'application, même si le [`Tunnel`] est libéré.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use smoltcp::iface::{Config as IfaceConfig, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium};
use smoltcp::socket::tcp;
use smoltcp::wire::{HardwareAddress, IpCidr, IpEndpoint, Ipv4Address};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot, watch};
use zeroize::Zeroizing;

use crate::config::TunnelConfig;
use crate::{Error, Result};

/// MTU par défaut dans le tunnel. Plus bas que les 1420 de wg-quick :
/// la taille des segments TCP annoncée au pair en découle, et des
/// datagrammes WireGuard trop gros se perdent sur les liens à MTU réduite
/// (4G, PPPoE, tunnels imbriqués) : les petits échanges passent, les
/// gros paquets (certificat TLS de MariaDB par exemple) restent bloqués.
pub const DEFAULT_MTU: u16 = 1280;
/// Taille des tampons UDP (paquet + en-têtes WireGuard).
const UDP_BUF: usize = 2048;
/// Tampons TCP de chaque connexion dans la pile virtuelle.
const TCP_BUF: usize = 256 * 1024;
/// Connexions entrantes simultanées acceptées par écoute.
const BACKLOG: usize = 4;
/// Délai maximal entre deux tours du pilote (minuteries WireGuard).
const TICK: Duration = Duration::from_millis(250);

/// Réseau IPv4 au format CIDR (`10.0.0.0/24`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Net {
    pub addr: Ipv4Addr,
    pub prefix: u8,
}

impl Net {
    /// Lit `a.b.c.d/n` (ou une adresse seule, vue comme `/32`).
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        let (addr, prefix) = match s.split_once('/') {
            Some((a, p)) => (a, p.trim().parse::<u8>().ok().filter(|p| *p <= 32)),
            None => (s, Some(32)),
        };
        match (addr.trim().parse::<Ipv4Addr>(), prefix) {
            (Ok(addr), Some(prefix)) => Ok(Self { addr, prefix }),
            _ => Err(Error::Config(format!("réseau invalide : « {s} »"))),
        }
    }

    /// Lit une liste séparée par des virgules (AllowedIPs).
    pub fn parse_list(s: &str) -> Result<Vec<Self>> {
        s.split(',')
            .filter(|p| !p.trim().is_empty())
            .map(Self::parse)
            .collect()
    }

    /// Vrai si l'adresse appartient au réseau.
    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        let mask = u32::MAX
            .checked_shl(32 - u32::from(self.prefix))
            .unwrap_or(0);
        u32::from(ip) & mask == u32::from(self.addr) & mask
    }
}

/// Lit une clé WireGuard (32 octets en base64).
pub fn parse_key(s: &str) -> Result<[u8; 32]> {
    B64.decode(s.trim())
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
        .ok_or_else(|| Error::Config("clé WireGuard invalide (32 octets en base64)".into()))
}

/// Clé publique (base64) d'une clé privée (base64).
pub fn public_key(private_key: &str) -> Result<String> {
    let secret = StaticSecret::from(parse_key(private_key)?);
    Ok(B64.encode(PublicKey::from(&secret).as_bytes()))
}

/// Génère une paire de clés : (privée, publique), en base64.
pub fn generate_keypair() -> Result<(Zeroizing<String>, String)> {
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(seed.as_mut()).map_err(|e| Error::Crypto(format!("aléa système : {e}")))?;
    let private = Zeroizing::new(B64.encode(seed.as_ref()));
    let public = public_key(&private)?;
    Ok((private, public))
}

/// Vérifie la configuration du tunnel sans le monter (ni résolution DNS).
pub fn check(c: &TunnelConfig) -> Result<()> {
    Net::parse(&c.address)?;
    parse_key(&c.peer_public_key)
        .map_err(|_| Error::Config("clé publique du pair invalide".into()))?;
    Net::parse_list(&c.allowed_ips)?;
    match c.endpoint.trim().rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && p.parse::<u16>().is_ok() => Ok(()),
        _ => Err(Error::Config(format!(
            "endpoint invalide : « {} » (attendu hôte:port)",
            c.endpoint
        ))),
    }
}

/// Paramètres complets du tunnel, clé privée déchiffrée.
pub struct Settings {
    private_key: StaticSecret,
    peer_public_key: PublicKey,
    /// Clé pré-partagée (PresharedKey), si le pair en impose une.
    preshared_key: Option<Zeroizing<[u8; 32]>>,
    /// Adresse du pair (résolue).
    pub endpoint: SocketAddr,
    /// Adresse locale dans le tunnel.
    pub address: Ipv4Addr,
    /// Réseaux joints par le tunnel.
    pub allowed: Vec<Net>,
    pub keepalive: Option<u16>,
    /// MTU dans le tunnel.
    pub mtu: u16,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // La clé privée n'apparaît jamais dans les journaux.
        f.debug_struct("Settings")
            .field("endpoint", &self.endpoint)
            .field("address", &self.address)
            .field("allowed", &self.allowed)
            .field("keepalive", &self.keepalive)
            .field("mtu", &self.mtu)
            .field("preshared_key", &self.preshared_key.is_some())
            .finish_non_exhaustive()
    }
}

impl Settings {
    /// Construit les paramètres depuis la configuration locale, clés
    /// déchiffrées (la clé pré-partagée est facultative).
    pub async fn from_config(
        c: &TunnelConfig,
        private_key: &str,
        preshared_key: Option<&str>,
    ) -> Result<Self> {
        let preshared_key = preshared_key
            .map(|k| {
                parse_key(k)
                    .map(Zeroizing::new)
                    .map_err(|_| Error::Config("clé pré-partagée invalide".into()))
            })
            .transpose()?;
        let endpoint = tokio::net::lookup_host(c.endpoint.trim())
            .await
            .ok()
            .and_then(|mut a| a.find(SocketAddr::is_ipv4))
            .ok_or_else(|| Error::Config(format!("endpoint invalide : « {} »", c.endpoint)))?;
        Ok(Self {
            private_key: StaticSecret::from(parse_key(private_key)?),
            peer_public_key: PublicKey::from(parse_key(&c.peer_public_key)?),
            preshared_key,
            endpoint,
            address: Net::parse(&c.address)?.addr,
            allowed: Net::parse_list(&c.allowed_ips)?,
            keepalive: Some(c.keepalive).filter(|k| *k > 0),
            mtu: c.mtu.clamp(576, 1420),
        })
    }

    /// Vrai si l'adresse doit passer par le tunnel.
    pub fn routes(&self, ip: Ipv4Addr) -> bool {
        self.allowed.iter().any(|n| n.contains(ip))
    }
}

/// État du tunnel, pour l'affichage.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// Temps écoulé depuis la dernière poignée de main réussie.
    pub handshake: Option<Duration>,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    /// Datagrammes UDP reçus du pair, poignée de main comprise : s'il en
    /// arrive sans poignée de main réussie, le pair répond mais les clés
    /// ne concordent pas (le plus souvent la clé pré-partagée).
    pub datagrams_rx: u64,
}

impl Status {
    /// Vrai si une poignée de main a eu lieu dans les 3 dernières minutes
    /// (WireGuard en refait une toutes les 2 minutes).
    pub fn up(&self) -> bool {
        self.handshake.is_some_and(|d| d < Duration::from_secs(180))
    }
}

/// Identifiant d'une connexion relayée.
type ConnId = u64;

/// Données vers une connexion locale (`None` : le distant a fermé).
type ToLocal = mpsc::UnboundedSender<Option<Vec<u8>>>;

/// Commandes envoyées au pilote.
enum Cmd {
    /// Ouvre une connexion TCP dans le tunnel.
    Open {
        remote: SocketAddr,
        to_local: ToLocal,
        reply: oneshot::Sender<Result<ConnId>>,
    },
    /// Données reçues de la connexion locale.
    Data(ConnId, Vec<u8>),
    /// La connexion locale a fermé son côté écriture.
    Close(ConnId),
    /// Accepte les connexions entrantes dans le tunnel sur `port` et les
    /// relaie vers `target` (passerelle entre sites, pair de test).
    Listen { port: u16, target: SocketAddr },
}

/// Tunnel monté. Le libérer ferme les ports locaux ; les connexions déjà
/// ouvertes continuent jusqu'à leur fermeture.
pub struct Tunnel {
    cmd: mpsc::UnboundedSender<Cmd>,
    status: Arc<Mutex<Status>>,
    shutdown: watch::Sender<()>,
    forwards: Mutex<HashMap<SocketAddr, u16>>,
    /// Écoutes déjà demandées.
    listens: Mutex<Vec<(u16, SocketAddr)>>,
    allowed: Vec<Net>,
    /// Adresse locale dans le tunnel.
    pub address: Ipv4Addr,
    /// Port UDP local.
    pub local_port: u16,
}

impl std::fmt::Debug for Tunnel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnel")
            .field("address", &self.address)
            .field("local_port", &self.local_port)
            .finish_non_exhaustive()
    }
}

impl Tunnel {
    /// Monte le tunnel : socket UDP vers le pair et pilote en tâche de fond.
    /// La poignée de main part dès le montage.
    pub async fn start(settings: Settings) -> Result<Self> {
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
        let local_port = udp.local_addr()?.port();
        let index = u32::from(local_port) << 8;
        let tunn = Tunn::new(
            settings.private_key,
            settings.peer_public_key,
            settings.preshared_key.as_deref().copied(),
            settings.keepalive,
            index,
            None,
        );
        let (cmd, rx) = mpsc::unbounded_channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let driver = Driver::new(
            tunn,
            udp,
            settings.endpoint,
            settings.address,
            settings.mtu,
            cmd.downgrade(),
            status.clone(),
        );
        tokio::spawn(driver.run(rx));
        Ok(Self {
            cmd,
            status,
            shutdown: watch::channel(()).0,
            forwards: Mutex::new(HashMap::new()),
            listens: Mutex::new(Vec::new()),
            allowed: settings.allowed,
            address: settings.address,
            local_port,
        })
    }

    /// Vrai si l'adresse passe par le tunnel (AllowedIPs). Le poste
    /// lui-même (127.0.0.0/8) reste toujours en direct, même avec
    /// `0.0.0.0/0`.
    pub fn routes(&self, ip: Ipv4Addr) -> bool {
        !ip.is_loopback() && self.allowed.iter().any(|n| n.contains(ip))
    }

    /// Attend la première poignée de main, au plus `delay`, et rend l'état.
    pub async fn wait_handshake(&self, delay: Duration) -> Status {
        let end = tokio::time::Instant::now() + delay;
        loop {
            let st = self.status();
            if st.handshake.is_some() || tokio::time::Instant::now() >= end {
                return st;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// État courant (poignée de main, octets échangés).
    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Expose `remote` (joint par le tunnel) sur un port local et rend ce
    /// port. Le même port est réutilisé pour une même destination.
    pub async fn forward(&self, remote: SocketAddr) -> Result<u16> {
        if let Some(port) = self
            .forwards
            .lock()
            .ok()
            .and_then(|f| f.get(&remote).copied())
        {
            return Ok(port);
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let (cmd, mut stop) = (self.cmd.downgrade(), self.shutdown.subscribe());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.changed() => break,
                    acc = listener.accept() => {
                        let (Ok((stream, _)), Some(cmd)) = (acc, cmd.upgrade()) else {
                            break;
                        };
                        tokio::spawn(open_and_bridge(stream, remote, cmd));
                    }
                }
            }
        });
        if let Ok(mut f) = self.forwards.lock() {
            f.insert(remote, port);
        }
        Ok(port)
    }

    /// Accepte les connexions entrantes dans le tunnel sur `port` et les
    /// relaie vers `target`. Sans effet si cette écoute existe déjà.
    pub fn listen(&self, port: u16, target: SocketAddr) {
        if let Ok(mut l) = self.listens.lock() {
            if l.contains(&(port, target)) {
                return;
            }
            l.push((port, target));
        }
        // Plusieurs sockets en écoute : des connexions qui arrivent en même
        // temps sont toutes acceptées.
        for _ in 0..BACKLOG {
            let _ = self.cmd.send(Cmd::Listen { port, target });
        }
    }
}

/// Ouvre la connexion dans le tunnel puis relaie le flux local.
async fn open_and_bridge(stream: TcpStream, remote: SocketAddr, cmd: mpsc::UnboundedSender<Cmd>) {
    let (to_local, from_tunnel) = mpsc::unbounded_channel();
    let (reply, rx) = oneshot::channel();
    if cmd
        .send(Cmd::Open {
            remote,
            to_local,
            reply,
        })
        .is_err()
    {
        return;
    }
    if let Ok(Ok(id)) = rx.await {
        bridge(stream, id, cmd, from_tunnel).await;
    }
}

/// Relaie dans les deux sens entre un flux local et une connexion du
/// tunnel, jusqu'à la fermeture côté tunnel.
async fn bridge(
    stream: TcpStream,
    id: ConnId,
    cmd: mpsc::UnboundedSender<Cmd>,
    mut from_tunnel: mpsc::UnboundedReceiver<Option<Vec<u8>>>,
) {
    let (mut r, mut w) = stream.into_split();
    let mut buf = vec![0u8; 16 * 1024];
    let mut local_open = true;
    loop {
        tokio::select! {
            n = r.read(&mut buf), if local_open => match n {
                Ok(n) if n > 0 => {
                    if cmd.send(Cmd::Data(id, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                _ => {
                    local_open = false;
                    let _ = cmd.send(Cmd::Close(id));
                }
            },
            msg = from_tunnel.recv() => match msg {
                Some(Some(data)) => {
                    if w.write_all(&data).await.is_err() {
                        let _ = cmd.send(Cmd::Close(id));
                        break;
                    }
                }
                _ => break,
            },
        }
    }
    let _ = w.shutdown().await;
}

/// Interface réseau virtuelle : les paquets IP passent par des files.
struct VirtualDevice {
    mtu: usize,
    /// Paquets reçus du tunnel, à donner à la pile.
    rx: VecDeque<Vec<u8>>,
    /// Paquets produits par la pile, à chiffrer.
    tx: VecDeque<Vec<u8>>,
}

struct RxToken(Vec<u8>);
struct TxToken<'a>(&'a mut VecDeque<Vec<u8>>);

impl smoltcp::phy::RxToken for RxToken {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl smoltcp::phy::TxToken for TxToken<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut p = vec![0u8; len];
        let r = f(&mut p);
        self.0.push_back(p);
        r
    }
}

impl Device for VirtualDevice {
    type RxToken<'a> = RxToken;
    type TxToken<'a> = TxToken<'a>;

    fn receive(
        &mut self,
        _: smoltcp::time::Instant,
    ) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let p = self.rx.pop_front()?;
        Some((RxToken(p), TxToken(&mut self.tx)))
    }

    fn transmit(&mut self, _: smoltcp::time::Instant) -> Option<Self::TxToken<'_>> {
        Some(TxToken(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = self.mtu;
        c
    }
}

/// Connexion TCP relayée par le pilote.
struct Conn {
    handle: SocketHandle,
    to_local: ToLocal,
    /// Données de la connexion locale pas encore acceptées par la pile.
    pending: VecDeque<u8>,
    /// Le côté local a fermé : fermer la connexion une fois `pending` vidé.
    closing: bool,
    /// Connexion établie au moins une fois.
    established: bool,
    /// Fin de flux déjà signalée à la connexion locale.
    eof: bool,
    /// Réponse à `Open`, envoyée quand la connexion est établie.
    reply: Option<oneshot::Sender<Result<ConnId>>>,
}

/// Écoute entrante.
struct Listener {
    handle: SocketHandle,
    port: u16,
    target: SocketAddr,
}

/// Pilote : possède WireGuard, la pile TCP et le socket UDP.
struct Driver {
    tunn: Tunn,
    udp: UdpSocket,
    /// Adresse courante du pair : mise à jour à chaque paquet authentifié
    /// (itinérance WireGuard).
    peer: SocketAddr,
    iface: Interface,
    device: VirtualDevice,
    sockets: SocketSet<'static>,
    conns: HashMap<ConnId, Conn>,
    listeners: Vec<Listener>,
    next_id: ConnId,
    next_port: u16,
    cmd: mpsc::WeakUnboundedSender<Cmd>,
    status: Arc<Mutex<Status>>,
    buf: Vec<u8>,
    /// Datagrammes reçus du pair.
    datagrams_rx: u64,
}

fn now() -> smoltcp::time::Instant {
    smoltcp::time::Instant::now()
}

fn tcp_socket() -> tcp::Socket<'static> {
    let mut s = tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0; TCP_BUF]),
        tcp::SocketBuffer::new(vec![0; TCP_BUF]),
    );
    // Détecte les connexions mortes (client coupé net, pair injoignable).
    s.set_keep_alive(Some(smoltcp::time::Duration::from_secs(30)));
    s.set_timeout(Some(smoltcp::time::Duration::from_secs(120)));
    s
}

impl Driver {
    fn new(
        tunn: Tunn,
        udp: UdpSocket,
        peer: SocketAddr,
        address: Ipv4Addr,
        mtu: u16,
        cmd: mpsc::WeakUnboundedSender<Cmd>,
        status: Arc<Mutex<Status>>,
    ) -> Self {
        let mut device = VirtualDevice {
            mtu: usize::from(mtu),
            rx: VecDeque::new(),
            tx: VecDeque::new(),
        };
        let mut config = IfaceConfig::new(HardwareAddress::Ip);
        // Graine et premier port aléatoires : après un redémarrage, les
        // nouvelles connexions ne retombent pas sur celles d'avant, que le
        // pair peut encore garder ouvertes.
        let seed = u64::from_le_bytes(crate::vault::random_bytes::<8>().unwrap_or_default());
        config.random_seed = seed;
        let mut iface = Interface::new(config, &mut device, now());
        let ip: Ipv4Address = address;
        iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(ip.into(), 32));
        });
        // Pas d'ARP en mode IP : tout part vers le pair.
        let _ = iface.routes_mut().add_default_ipv4_route(ip);
        Self {
            tunn,
            udp,
            peer,
            iface,
            device,
            sockets: SocketSet::new(Vec::new()),
            conns: HashMap::new(),
            listeners: Vec::new(),
            next_id: 1,
            next_port: 49152 + (seed % 16000) as u16,
            cmd,
            status,
            buf: vec![0u8; UDP_BUF],
            datagrams_rx: 0,
        }
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        let mut udp_buf = vec![0u8; UDP_BUF];
        // Poignée de main dès le montage : l'état du tunnel dit tout de
        // suite si le pair répond, même si rien ne passe encore par lui.
        if let TunnResult::WriteToNetwork(out) =
            self.tunn.format_handshake_initiation(&mut self.buf, false)
        {
            let _ = self.udp.send_to(out, self.peer).await;
        }
        let mut timers = tokio::time::interval(TICK);
        loop {
            self.step().await;
            let delay = self
                .iface
                .poll_delay(now(), &self.sockets)
                .map(|d| Duration::from_millis(d.total_millis()))
                .unwrap_or(TICK)
                .min(TICK);
            tokio::select! {
                r = self.udp.recv_from(&mut udp_buf) => {
                    if let Ok((n, from)) = r {
                        self.incoming(&udp_buf[..n], from).await;
                    }
                }
                c = rx.recv() => match c {
                    Some(c) => self.command(c),
                    // Plus de tunnel ni de connexion : on s'arrête.
                    None => break,
                },
                _ = timers.tick() => self.timers().await,
                _ = tokio::time::sleep(delay) => {}
            }
        }
    }

    /// Un tour de pile : relais des données et envoi des paquets produits.
    async fn step(&mut self) {
        self.iface.poll(now(), &mut self.device, &mut self.sockets);
        self.service();
        self.iface.poll(now(), &mut self.device, &mut self.sockets);
        while let Some(p) = self.device.tx.pop_front() {
            if let TunnResult::WriteToNetwork(out) = self.tunn.encapsulate(&p, &mut self.buf) {
                let _ = self.udp.send_to(out, self.peer).await;
            }
        }
    }

    /// Paquet UDP reçu du pair.
    async fn incoming(&mut self, datagram: &[u8], from: SocketAddr) {
        self.datagrams_rx += 1;
        let mut input = datagram;
        loop {
            match self.tunn.decapsulate(Some(from.ip()), input, &mut self.buf) {
                TunnResult::WriteToNetwork(out) => {
                    self.peer = from;
                    let _ = self.udp.send_to(out, from).await;
                    // Paquets mis en attente pendant la poignée de main.
                    input = &[];
                }
                TunnResult::WriteToTunnelV4(p, _) => {
                    self.peer = from;
                    self.device.rx.push_back(p.to_vec());
                    break;
                }
                _ => break,
            }
        }
        self.update_status();
    }

    /// Minuteries WireGuard (poignée de main, keepalive).
    async fn timers(&mut self) {
        if let TunnResult::WriteToNetwork(out) = self.tunn.update_timers(&mut self.buf) {
            let _ = self.udp.send_to(out, self.peer).await;
        }
        self.update_status();
    }

    fn update_status(&self) {
        let (handshake, tx, rx, _, _) = self.tunn.stats();
        if let Ok(mut s) = self.status.lock() {
            *s = Status {
                handshake,
                tx_bytes: tx as u64,
                rx_bytes: rx as u64,
                datagrams_rx: self.datagrams_rx,
            };
        }
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Open {
                remote,
                to_local,
                reply,
            } => {
                let IpAddr::V4(ip) = remote.ip() else {
                    let _ = reply.send(Err(Error::Invalid("IPv6 non géré dans le tunnel".into())));
                    return;
                };
                let mut sock = tcp_socket();
                self.next_port = self.next_port.checked_add(1).unwrap_or(49152);
                let remote = IpEndpoint::new(ip.into(), remote.port());
                if let Err(e) = sock.connect(self.iface.context(), remote, self.next_port) {
                    let _ = reply.send(Err(Error::Invalid(format!("connexion tunnel : {e}"))));
                    return;
                }
                let handle = self.sockets.add(sock);
                self.add_conn(handle, to_local, Some(reply));
            }
            Cmd::Data(id, data) => {
                if let Some(c) = self.conns.get_mut(&id) {
                    c.pending.extend(data);
                }
            }
            Cmd::Close(id) => {
                if let Some(c) = self.conns.get_mut(&id) {
                    c.closing = true;
                }
            }
            Cmd::Listen { port, target } => self.add_listener(port, target),
        }
    }

    fn add_conn(
        &mut self,
        handle: SocketHandle,
        to_local: ToLocal,
        reply: Option<oneshot::Sender<Result<ConnId>>>,
    ) -> ConnId {
        let id = self.next_id;
        self.next_id += 1;
        self.conns.insert(
            id,
            Conn {
                handle,
                to_local,
                pending: VecDeque::new(),
                closing: false,
                established: false,
                eof: false,
                reply,
            },
        );
        id
    }

    fn add_listener(&mut self, port: u16, target: SocketAddr) {
        let mut sock = tcp_socket();
        if sock.listen(port).is_ok() {
            let handle = self.sockets.add(sock);
            self.listeners.push(Listener {
                handle,
                port,
                target,
            });
        }
    }

    /// Relaie les données entre les sockets de la pile et les connexions
    /// locales, et retire les connexions terminées.
    fn service(&mut self) {
        // Connexions entrantes : la socket d'écoute devient la connexion,
        // une nouvelle socket reprend l'écoute.
        let accepted: Vec<_> = self
            .listeners
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                let s = self.sockets.get::<tcp::Socket>(l.handle);
                !s.is_listening()
            })
            .map(|(i, _)| i)
            .collect();
        for i in accepted.into_iter().rev() {
            let l = self.listeners.remove(i);
            self.add_listener(l.port, l.target);
            let Some(cmd) = self.cmd.upgrade() else {
                continue;
            };
            let (to_local, from_tunnel) = mpsc::unbounded_channel();
            let id = self.add_conn(l.handle, to_local, None);
            tokio::spawn(async move {
                match TcpStream::connect(l.target).await {
                    Ok(stream) => bridge(stream, id, cmd, from_tunnel).await,
                    Err(_) => {
                        let _ = cmd.send(Cmd::Close(id));
                    }
                }
            });
        }

        let mut done = Vec::new();
        let mut chunk = vec![0u8; 16 * 1024];
        for (id, c) in &mut self.conns {
            let s = self.sockets.get_mut::<tcp::Socket>(c.handle);
            if let Some(reply) = c.reply.take() {
                if s.may_send() {
                    let _ = reply.send(Ok(*id));
                } else if !s.is_open() {
                    let _ = reply.send(Err(Error::Invalid(
                        "connexion refusée à travers le tunnel".into(),
                    )));
                    done.push(*id);
                    continue;
                } else {
                    // Toujours en cours d'établissement.
                    c.reply = Some(reply);
                    continue;
                }
            }
            while s.can_send() && !c.pending.is_empty() {
                let (a, _) = c.pending.as_slices();
                match s.send_slice(a) {
                    Ok(n) if n > 0 => {
                        c.pending.drain(..n);
                    }
                    _ => break,
                }
            }
            while s.can_recv() {
                match s.recv_slice(&mut chunk) {
                    Ok(n) if n > 0 => {
                        let _ = c.to_local.send(Some(chunk[..n].to_vec()));
                    }
                    _ => break,
                }
            }
            if c.closing && c.pending.is_empty() {
                s.close();
            }
            if s.may_send() {
                c.established = true;
            }
            // Le distant a fini d'envoyer, ou la connexion est tombée.
            if (c.established || !s.is_open()) && !s.may_recv() && !c.eof {
                c.eof = true;
                let _ = c.to_local.send(None);
            }
            if !s.is_open() || c.to_local.is_closed() {
                done.push(*id);
            }
        }
        for id in done {
            if let Some(c) = self.conns.remove(&id) {
                let _ = c.to_local.send(None);
                // Fermeture propre si la connexion a été établie, sinon
                // refus (RST). La socket est retirée une fois close.
                let s = self.sockets.get_mut::<tcp::Socket>(c.handle);
                if c.established {
                    s.close();
                } else {
                    s.abort();
                }
            }
        }
        // Sockets abandonnées : retirées une fois fermées.
        let live: std::collections::HashSet<_> = self
            .conns
            .values()
            .map(|c| c.handle)
            .chain(self.listeners.iter().map(|l| l.handle))
            .collect();
        let stale: Vec<_> = self
            .sockets
            .iter()
            .filter(|(h, s)| {
                !live.contains(h) && matches!(s, smoltcp::socket::Socket::Tcp(t) if !t.is_open())
            })
            .map(|(h, _)| h)
            .collect();
        for h in stale {
            self.sockets.remove(h);
        }
    }
}

#[cfg(test)]
mod tests;
