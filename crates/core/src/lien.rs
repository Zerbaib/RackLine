//! Lien entre sites : chaque instance relaie les autres vers les hôtes de
//! son réseau.
//!
//! Une instance qui a un nom de site lance une **passerelle** : elle écoute
//! sur un port TCP (à l'intérieur du tunnel WireGuard s'il est activé,
//! sinon sur le réseau local) et s'annonce dans la base toutes les 30 s.
//! Une autre instance, sur un autre site, lit cette annonce, se connecte à
//! la passerelle et lui demande un hôte ; la passerelle ouvre la connexion
//! depuis son réseau et relaie les octets dans les deux sens.
//!
//! Quand les postes ne peuvent parler qu'au serveur de la base, le service
//! [`relayeur`] installé dessus les relie : les deux côtés s'y connectent en
//! sortie, et l'échange décrit plus haut passe à travers lui.
//!
//! Sécurité :
//!
//! - les deux côtés prouvent qu'ils ont la clé du coffre de la base
//!   (défis aléatoires scellés), sans jamais l'envoyer ;
//! - seul un hôte enregistré dans la base peut être demandé, par son
//!   numéro : la passerelle n'ouvre pas d'adresse arbitraire ;
//! - SSH reste chiffré de bout en bout, avec la même vérification
//!   d'empreinte : la passerelle ne voit ni mot de passe ni contenu.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore, watch};
use tokio::task::JoinHandle;

use crate::config::SiteConfig;
use crate::db::Db;
use crate::model::{Host, Id, Instance};
use crate::tunnel::Tunnel;
use crate::vault::{MasterKey, Sealed, random_bytes};
use crate::{Error, Result};

pub mod relayeur;

use relayeur::{Numero, Role, Salon};

/// Port TCP de la passerelle par défaut.
pub const PORT: u16 = 8487;
/// Intervalle entre deux annonces.
const ANNONCE: Duration = Duration::from_secs(30);
/// Âge (secondes) au-delà duquel une instance est vue comme éteinte. Le
/// cache des instances peut lui-même avoir 60 s.
pub const EXPIRATION: i64 = 100;

/// Adresse annoncée par une instance connectée au service relais.
const PAR_RELAIS: &str = "relais";
/// Préfixe des adresses à l'intérieur du tunnel WireGuard.
const WG: &str = "wg:";
const MAGIE: &[u8; 4] = b"RLL1";
const AAD_PASSERELLE: &[u8] = b"rackline-lien-v1:passerelle";
const AAD_DEMANDE: &[u8] = b"rackline-lien-v1:demande";
/// Demande sans hôte : essai du lien.
const ESSAI: Id = 0;
const DEFI: usize = 32;
const NONCE: usize = 24;

/// Délai pour joindre une passerelle et s'authentifier.
const DELAI_LIEN: Duration = Duration::from_secs(5);
/// Délai laissé à la passerelle pour joindre l'hôte.
const DELAI_HOTE: Duration = Duration::from_secs(5);
/// Délai pour décider qu'un hôte n'est pas joignable en direct.
const DELAI_DIRECT: Duration = Duration::from_millis(2500);
/// Un hôte joint en direct n'est pas retesté avant ce délai.
const DIRECT_VALABLE: Duration = Duration::from_secs(300);
/// Une connexion préparée mais pas utilisée est rouverte après ce délai.
const PRETE_VALABLE: Duration = Duration::from_secs(15);
/// Attente avant de rappeler le service relais.
const REPRISE_RELAIS: Duration = Duration::from_secs(10);
/// Connexions en cours d'authentification, au plus.
const MAX_ACCUEIL: usize = 32;

// ---------- échanges ----------

async fn envoyer(s: &mut TcpStream, data: &[u8]) -> Result<()> {
    let n = u16::try_from(data.len()).map_err(|_| Error::Invalid("trame trop longue".into()))?;
    let mut trame = n.to_be_bytes().to_vec();
    trame.extend_from_slice(data);
    s.write_all(&trame).await?;
    Ok(())
}

async fn recevoir(s: &mut TcpStream, max: usize) -> Result<Vec<u8>> {
    let n = usize::from(s.read_u16().await?);
    if n > max {
        return Err(Error::Invalid("trame trop longue".into()));
    }
    let mut buf = vec![0u8; n];
    s.read_exact(&mut buf).await?;
    Ok(buf)
}

fn sceller(cle: &MasterKey, parts: &[&[u8]], aad: &[u8]) -> Result<Vec<u8>> {
    let s = cle.seal(&parts.concat(), aad)?;
    Ok([s.nonce, s.ciphertext].concat())
}

fn desceller(cle: &MasterKey, data: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    if data.len() < NONCE {
        return Err(Error::Invalid("trame trop courte".into()));
    }
    let (nonce, ciphertext) = data.split_at(NONCE);
    let clair = cle.open(
        &Sealed {
            nonce: nonce.to_vec(),
            ciphertext: ciphertext.to_vec(),
        },
        aad,
    )?;
    Ok(clair.to_vec())
}

/// Connexion sans attente des petits paquets, et coupée si l'autre bout
/// disparaît.
fn regler(s: &TcpStream) {
    let _ = s.set_nodelay(true);
    let _ = socket2::SockRef::from(s).set_tcp_keepalive(
        &socket2::TcpKeepalive::new()
            .with_time(Duration::from_secs(60))
            .with_interval(Duration::from_secs(20)),
    );
}

/// Côté demandeur : authentification mutuelle puis demande de l'hôte.
async fn demander(s: &mut TcpStream, cle: &MasterKey, hote: Id) -> Result<()> {
    let refus = || {
        Error::Invalid(
            "la réponse ne vient pas d'une instance RackLine de la même base (port pris par un autre programme ?)".into(),
        )
    };
    let nc = random_bytes::<DEFI>()?;
    let ng = tokio::time::timeout(DELAI_LIEN, async {
        envoyer(s, &[MAGIE.as_slice(), &nc].concat()).await?;
        let r = recevoir(s, 512).await?;
        if r.len() < DEFI {
            return Err(refus());
        }
        let (ng, preuve) = r.split_at(DEFI);
        let clair = desceller(cle, preuve, AAD_PASSERELLE).map_err(|_| refus())?;
        if clair != [nc.as_slice(), ng].concat() {
            return Err(refus());
        }
        Ok(ng.to_vec())
    })
    .await
    .map_err(|_| Error::Lien("pas de réponse".into()))??;
    envoyer(
        s,
        &sceller(cle, &[&ng, &nc, &hote.to_be_bytes()], AAD_DEMANDE)?,
    )
    .await?;
    let r = tokio::time::timeout(DELAI_HOTE + DELAI_LIEN, recevoir(s, 1024))
        .await
        .map_err(|_| Error::Lien("la passerelle n'a pas répondu".into()))??;
    match r.split_first() {
        Some((0, _)) => Ok(()),
        Some((_, msg)) => Err(Error::Invalid(String::from_utf8_lossy(msg).into_owned())),
        None => Err(refus()),
    }
}

/// Côté passerelle : authentification mutuelle, rend l'hôte demandé.
async fn accueillir(s: &mut TcpStream, cle: &MasterKey) -> Result<Id> {
    let intrus = || Error::Invalid("demande non authentifiée".into());
    let r = recevoir(s, MAGIE.len() + DEFI).await?;
    let nc = r
        .strip_prefix(MAGIE.as_slice())
        .filter(|n| n.len() == DEFI)
        .ok_or_else(intrus)?;
    let ng = random_bytes::<DEFI>()?;
    let preuve = sceller(cle, &[nc, &ng], AAD_PASSERELLE)?;
    envoyer(s, &[ng.as_slice(), &preuve].concat()).await?;
    let d = desceller(cle, &recevoir(s, 512).await?, AAD_DEMANDE)?;
    let id = d
        .strip_prefix([ng.as_slice(), nc].concat().as_slice())
        .and_then(|id| <[u8; 8]>::try_from(id).ok())
        .ok_or_else(intrus)?;
    Ok(Id::from_be_bytes(id))
}

// ---------- côté demandeur ----------

/// Port local relié à un hôte par une passerelle.
struct Port {
    local: u16,
    /// Connexion déjà ouverte par la dernière vérification, donnée au
    /// prochain client.
    prete: Arc<Mutex<Option<(TcpStream, Instant)>>>,
    /// Passerelle à utiliser pour les connexions suivantes.
    via: Arc<Mutex<Instance>>,
}

/// De quoi ouvrir une connexion vers une autre instance.
#[derive(Clone)]
struct Acces {
    cle: MasterKey,
    tunnel: Option<Arc<Tunnel>>,
    /// Adresse du service relais.
    relais: (String, u16),
}

impl Acces {
    fn salon(&self) -> Salon {
        self.cle.deriver(b"rackline-lien-v1:salon")
    }

    /// Ouvre une connexion au service relais.
    async fn relais(&self, role: Role, numero: &Numero) -> Result<TcpStream> {
        let (h, p) = &self.relais;
        let (h, p) = crate::workspace::route(self.tunnel.as_deref(), h, *p).await?;
        let mut s = tokio::time::timeout(DELAI_LIEN, TcpStream::connect((h.as_str(), p)))
            .await
            .map_err(|_| Error::Lien("le serveur du relais ne répond pas".into()))?
            .map_err(|_| Error::Lien("pas de service relais sur ce serveur".into()))?;
        regler(&s);
        relayeur::se_presenter(&mut s, role, &self.salon(), numero).await?;
        Ok(s)
    }
}

/// Connexions de ce poste vers les hôtes des autres sites.
pub struct Relais {
    acces: Acces,
    ports: tokio::sync::Mutex<HashMap<Id, Port>>,
    directs: Mutex<HashMap<(String, u16), Instant>>,
    arret: watch::Sender<()>,
}

impl std::fmt::Debug for Relais {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relais").finish_non_exhaustive()
    }
}

/// Ouvre une connexion vers `hote` à travers l'instance.
async fn joindre(acces: &Acces, via: &Instance, hote: Id) -> Result<TcpStream> {
    let (cle, tunnel) = (&acces.cle, acces.tunnel.as_ref());
    let mut derniere = Error::Lien("aucune adresse annoncée".into());
    for adresse in &via.addresses {
        if adresse == PAR_RELAIS {
            let essai = async {
                let n = relayeur::numero(&via.uid)?;
                let mut s = acces.relais(Role::Appel, &n).await?;
                demander(&mut s, cle, hote).await?;
                Ok(s)
            };
            match essai.await {
                Ok(s) => return Ok(s),
                Err(e @ Error::Invalid(_)) => return Err(e),
                Err(e) => derniere = e,
            }
            continue;
        }
        let (wg, a) = match adresse.strip_prefix(WG) {
            Some(a) => (true, a),
            None => (false, adresse.as_str()),
        };
        let Ok(SocketAddr::V4(a)) = a.parse::<SocketAddr>() else {
            continue;
        };
        if wg && tunnel.is_some_and(|t| t.address == *a.ip()) {
            derniere = Error::Invalid(format!(
                "même adresse WireGuard que ce poste ({}) : il faut une clé et une adresse par poste",
                a.ip()
            ));
            continue;
        }
        let essai = async {
            let cible = match tunnel {
                Some(t) if wg || t.routes(*a.ip()) => {
                    SocketAddr::from((Ipv4Addr::LOCALHOST, t.forward(a.into()).await?))
                }
                _ => a.into(),
            };
            let mut s = tokio::time::timeout(DELAI_LIEN, TcpStream::connect(cible))
                .await
                .map_err(|_| Error::Lien("délai dépassé".into()))??;
            regler(&s);
            demander(&mut s, cle, hote).await?;
            Ok(s)
        };
        match essai.await {
            Ok(s) => return Ok(s),
            // La passerelle a répondu : une autre adresse n'y changera rien.
            Err(e @ Error::Invalid(_)) => return Err(e),
            Err(e) => {
                let aide = if wg {
                    ". Installez le service rackline-relais sur le serveur de la base"
                } else {
                    ""
                };
                // L'échec du relais, essayé d'abord, explique mieux.
                if !via.addresses.iter().any(|a| a == PAR_RELAIS) {
                    derniere = Error::Lien(format!("{a} : {}{aide}", court(&e)));
                }
            }
        }
    }
    Err(derniere)
}

/// Message d'erreur sans le préfixe de sa catégorie.
fn court(e: &Error) -> String {
    match e {
        Error::Lien(m) | Error::Offline(m) | Error::Invalid(m) | Error::NotFound(m) => m.clone(),
        Error::Io(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => "connexion fermée".into(),
        Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            "connexion refusée".into()
        }
        e => e.to_string(),
    }
}

impl Relais {
    pub(crate) fn new(cle: MasterKey, tunnel: Option<Arc<Tunnel>>, relais: (String, u16)) -> Self {
        Self {
            acces: Acces {
                cle,
                tunnel,
                relais,
            },
            ports: Default::default(),
            directs: Default::default(),
            arret: watch::channel(()).0,
        }
    }

    /// Essaie le lien vers une instance et rend le temps de réponse.
    pub async fn essayer(&self, via: &Instance) -> Result<Duration> {
        let debut = Instant::now();
        joindre(&self.acces, via, ESSAI).await?;
        Ok(debut.elapsed())
    }

    /// Vrai si l'adresse répond en direct (réponse gardée 5 min).
    async fn direct(&self, adresse: &str, port: u16) -> bool {
        let cle = (adresse.to_owned(), port);
        let recent = |t: &Instant| t.elapsed() < DIRECT_VALABLE;
        if self.directs.lock().unwrap().get(&cle).is_some_and(recent) {
            return true;
        }
        let ok = matches!(
            tokio::time::timeout(DELAI_DIRECT, TcpStream::connect((adresse, port))).await,
            Ok(Ok(_))
        );
        let mut d = self.directs.lock().unwrap();
        if ok {
            d.insert(cle, Instant::now());
        } else {
            d.remove(&cle);
        }
        ok
    }

    /// Port local relié à l'hôte par la première instance qui le joint.
    async fn port(&self, hote: &Host, passerelles: &[Instance]) -> Result<u16> {
        let mut echecs = Vec::new();
        for via in passerelles {
            match joindre(&self.acces, via, hote.id).await {
                Ok(s) => return self.exposer(hote.id, via, s).await,
                Err(e) => echecs.push(format!("{} : {}", via.name, court(&e))),
            }
        }
        Err(Error::Lien(echecs.join(" ; ")))
    }

    async fn exposer(&self, hote: Id, via: &Instance, s: TcpStream) -> Result<u16> {
        let mut ports = self.ports.lock().await;
        if let Some(p) = ports.get(&hote) {
            *p.via.lock().unwrap() = via.clone();
            *p.prete.lock().unwrap() = Some((s, Instant::now()));
            return Ok(p.local);
        }
        let ecoute = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = Port {
            local: ecoute.local_addr()?.port(),
            prete: Arc::new(Mutex::new(Some((s, Instant::now())))),
            via: Arc::new(Mutex::new(via.clone())),
        };
        let local = port.local;
        let (prete, via) = (port.prete.clone(), port.via.clone());
        let acces = self.acces.clone();
        let mut arret = self.arret.subscribe();
        tokio::spawn(async move {
            loop {
                let mut client = tokio::select! {
                    _ = arret.changed() => break,
                    a = ecoute.accept() => match a {
                        Ok((c, _)) => c,
                        Err(_) => continue,
                    },
                };
                let ouverte = prete
                    .lock()
                    .unwrap()
                    .take()
                    .filter(|(_, t)| t.elapsed() < PRETE_VALABLE);
                let (acces, via) = (acces.clone(), via.clone());
                // Tâche à part : une session ouverte survit au verrouillage.
                tokio::spawn(async move {
                    let distant = match ouverte {
                        Some((s, _)) => Ok(s),
                        None => {
                            let via = via.lock().unwrap().clone();
                            joindre(&acces, &via, hote).await
                        }
                    };
                    if let Ok(mut d) = distant {
                        let _ = client.set_nodelay(true);
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut d).await;
                    }
                });
            }
        });
        ports.insert(hote, port);
        Ok(local)
    }
}

/// Par où passer pour joindre un hôte. Préparé par l'espace de travail,
/// puis résolu sans lui (en tâche de fond pour les métriques).
pub struct Chemin {
    pub(crate) hote: Host,
    pub(crate) relais: Arc<Relais>,
    /// Site de ce poste.
    pub(crate) ici: Option<Id>,
    /// Nom du site de l'hôte, s'il en a un.
    pub(crate) site: Option<String>,
    /// Instances des autres postes qui peuvent relayer vers l'hôte.
    pub(crate) instances: Vec<Instance>,
}

/// Vrai si l'adresse désigne la machine elle-même.
fn boucle(adresse: &str) -> bool {
    adresse == "localhost" || adresse.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

impl Chemin {
    /// Adresse et port où se connecter pour parler à l'hôte.
    ///
    /// - Hôte du site de ce poste : en direct, sinon par le tunnel ou un
    ///   autre poste du site (portable en déplacement).
    /// - Hôte d'un autre site : par une instance de ce site, sinon par le
    ///   tunnel si son adresse est dans AllowedIPs.
    /// - Hôte sans site : comme avant (tunnel ou direct), puis par les
    ///   autres instances s'il ne répond pas en direct.
    pub async fn ouvrir(self) -> Result<(String, u16)> {
        let h = &self.hote;
        let tunnel = self.relais.acces.tunnel.as_deref();
        let local = |p: u16| (Ipv4Addr::LOCALHOST.to_string(), p);
        let tout_droit = (h.address.clone(), h.port);
        let en_ligne: Vec<Instance> = self
            .instances
            .iter()
            // 127.0.0.1 sans site : ce poste, pas celui d'en face.
            .filter(|i| i.online() && (h.site_id.is_some() || !boucle(&h.address)))
            .cloned()
            .collect();
        let par_tunnel = crate::workspace::route(tunnel, &h.address, h.port).await?;
        let dans_tunnel = par_tunnel != tout_droit;

        if h.site_id.is_none() || h.site_id == self.ici {
            let sans_site = h.site_id.is_none();
            if sans_site && dans_tunnel {
                return Ok(par_tunnel);
            }
            if en_ligne.is_empty() && !dans_tunnel {
                return Ok(tout_droit);
            }
            if self.relais.direct(&h.address, h.port).await {
                return Ok(tout_droit);
            }
            if dans_tunnel {
                return Ok(par_tunnel);
            }
            return match self.relais.port(h, &en_ligne).await {
                Ok(p) => Ok(local(p)),
                Err(e) => Err(Error::Lien(format!(
                    "{}:{} ne répond pas en direct, ni par les autres instances ({})",
                    h.address,
                    h.port,
                    court(&e)
                ))),
            };
        }

        let site = self.site.as_deref().unwrap_or("site inconnu");
        let echec = if en_ligne.is_empty() {
            match self.instances.iter().map(|i| i.age).min() {
                Some(age) => format!(
                    "aucune instance RackLine en ligne sur « {site} » (dernier signe de vie il y a {})",
                    crate::cache::duration(age)
                ),
                None => format!("aucune instance RackLine sur « {site} »"),
            }
        } else {
            match self.relais.port(h, &en_ligne).await {
                Ok(p) => return Ok(local(p)),
                Err(e) => format!("site « {site} » : {}", court(&e)),
            }
        };
        if dans_tunnel {
            return Ok(par_tunnel);
        }
        Err(Error::Lien(echec))
    }
}

// ---------- côté passerelle ----------

/// État de la passerelle, pour l'affichage.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EtatPasserelle {
    /// Site annoncé (`None` : pas encore annoncé).
    pub site: Option<Id>,
    /// Dernier problème rencontré.
    pub erreur: Option<String>,
    /// Connectée au service relais.
    pub par_relais: bool,
    /// Connexions relayées en ce moment.
    pub relais: usize,
}

/// Passerelle de ce poste. Elle ne dépend pas de l'espace de travail : elle
/// continue quand l'écran est verrouillé. La libérer l'arrête.
#[derive(Debug)]
pub struct Passerelle {
    etat: Arc<Mutex<EtatPasserelle>>,
    taches: Vec<JoinHandle<()>>,
    /// Port d'écoute réel.
    pub port: u16,
}

/// De quoi lancer une passerelle.
pub(crate) struct Depart {
    pub site: SiteConfig,
    pub cle: MasterKey,
    pub db: Db,
    pub tunnel: Option<Arc<Tunnel>>,
    /// Adresse de la base : dit quelle adresse locale annoncer.
    pub base: (String, u16),
    /// Adresse du service relais.
    pub relais: (String, u16),
    /// Hôtes connus, utilisés si la base ne répond pas.
    pub hotes: Vec<Host>,
}

struct Service {
    d: Depart,
    etat: Arc<Mutex<EtatPasserelle>>,
    hotes: RwLock<Vec<Host>>,
    /// Demande une annonce sans attendre la prochaine.
    annoncer: Notify,
    /// Connexions en cours d'authentification.
    places: Arc<Semaphore>,
}

/// Adresse IPv4 de ce poste vue du réseau qui mène à `vers` ; aucune
/// donnée n'est envoyée.
async fn adresse_locale(vers: &(String, u16)) -> Option<Ipv4Addr> {
    for cible in [(vers.0.as_str(), vers.1), ("192.0.2.1", 9)] {
        let Ok(s) = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else {
            continue;
        };
        if s.connect(cible).await.is_ok()
            && let Ok(IpAddr::V4(ip)) = s.local_addr().map(|a| a.ip())
            && !ip.is_loopback()
        {
            return Some(ip);
        }
    }
    None
}

impl Passerelle {
    pub(crate) async fn lancer(d: Depart) -> Result<Self> {
        // Avec le tunnel, seules les connexions arrivées par lui entrent.
        let ip = match &d.tunnel {
            Some(_) => Ipv4Addr::LOCALHOST,
            None => Ipv4Addr::UNSPECIFIED,
        };
        let ecoute = TcpListener::bind((ip, d.site.port)).await.map_err(|e| {
            Error::Invalid(format!(
                "port {} de la passerelle indisponible : {e}",
                d.site.port
            ))
        })?;
        let port = ecoute.local_addr()?.port();
        if let Some(t) = &d.tunnel {
            t.listen(port, SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
        }
        let etat = Arc::new(Mutex::new(EtatPasserelle::default()));
        let service = Arc::new(Service {
            hotes: RwLock::new(d.hotes.clone()),
            d,
            etat: etat.clone(),
            annoncer: Notify::new(),
            places: Arc::new(Semaphore::new(MAX_ACCUEIL)),
        });
        let annonce = tokio::spawn({
            let s = service.clone();
            async move {
                let mut tic = tokio::time::interval(ANNONCE);
                loop {
                    tokio::select! {
                        _ = tic.tick() => {}
                        _ = s.annoncer.notified() => {}
                    }
                    let r = s.annoncer(port).await;
                    let mut e = s.etat.lock().unwrap();
                    match r {
                        Ok((site, alerte)) => {
                            e.site = Some(site);
                            e.erreur = alerte;
                        }
                        Err(err) => e.erreur = Some(err.to_string()),
                    }
                }
            }
        });
        let par_relais = tokio::spawn(service.clone().suivre_relais());
        let accueil = tokio::spawn(async move {
            loop {
                let Ok(place) = service.places.clone().acquire_owned().await else {
                    break;
                };
                match ecoute.accept().await {
                    Ok((flux, _)) => {
                        tokio::spawn(service.clone().servir(flux, place));
                    }
                    // Plus de descripteurs, par exemple : on laisse souffler.
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            }
        });
        Ok(Self {
            etat,
            taches: vec![annonce, accueil, par_relais],
            port,
        })
    }

    pub fn etat(&self) -> EtatPasserelle {
        self.etat.lock().unwrap().clone()
    }

    /// Arrête la passerelle et attend que son port soit libéré. Les
    /// connexions déjà relayées continuent jusqu'à leur fermeture.
    pub async fn arreter(mut self) {
        for t in self.taches.drain(..) {
            t.abort();
            let _ = t.await;
        }
    }
}

impl Drop for Passerelle {
    fn drop(&mut self) {
        for t in &self.taches {
            t.abort();
        }
    }
}

impl Service {
    /// Annonce ce poste dans la base ; rend son site et une alerte
    /// éventuelle.
    async fn annoncer(&self, port: u16) -> Result<(Id, Option<String>)> {
        let d = &self.d;
        let adresse = match &d.tunnel {
            Some(t) => Some(format!("{WG}{}:{port}", t.address)),
            None => adresse_locale(&d.base)
                .await
                .map(|ip| format!("{ip}:{port}")),
        };
        let relie = self.etat.lock().unwrap().par_relais;
        let adresses: Vec<String> = relie
            .then(|| PAR_RELAIS.to_owned())
            .into_iter()
            .chain(adresse)
            .collect();
        let site =
            d.db.announce_instance(&d.site.uid, &d.site.name, &d.site.machine, &adresses)
                .await?;
        if let Ok(h) = d.db.hosts().await {
            *self.hotes.write().unwrap() = h;
        }
        let double = d.db.instances().await?.into_iter().find(|i| {
            i.uid != d.site.uid
                && i.online()
                && i.addresses
                    .iter()
                    .any(|a| a.starts_with(WG) && adresses.contains(a))
        });
        let alerte = match double {
            Some(i) => Some(format!(
                "{} utilise la même adresse WireGuard que ce poste : il faut une clé et une adresse par poste",
                i.name
            )),
            None if adresses.is_empty() => Some("aucune adresse réseau à annoncer".into()),
            None => None,
        };
        Ok((site.id, alerte))
    }

    /// Garde une connexion d'écoute ouverte sur le service relais, et la
    /// rouvre quand elle tombe.
    async fn suivre_relais(self: Arc<Self>) {
        let acces = Acces {
            cle: self.d.cle.clone(),
            tunnel: self.d.tunnel.clone(),
            relais: self.d.relais.clone(),
        };
        loop {
            if let Ok(numero) = relayeur::numero(&self.d.site.uid)
                && let Ok(s) = acces.relais(Role::Ecoute, &numero).await
            {
                self.etat.lock().unwrap().par_relais = true;
                self.annoncer.notify_one();
                let _ = self.ecouter_relais(s, &acces).await;
                self.etat.lock().unwrap().par_relais = false;
            }
            tokio::time::sleep(REPRISE_RELAIS).await;
        }
    }

    /// Répond aux appels transmis par le relais, jusqu'à la coupure.
    async fn ecouter_relais(self: &Arc<Self>, mut s: TcpStream, acces: &Acces) -> Result<()> {
        let (mut lire, mut ecrire) = s.split();
        let mut battement = tokio::time::interval(relayeur::BATTEMENT);
        let mut limite = tokio::time::Instant::now() + relayeur::SILENCE;
        loop {
            let octet = tokio::select! {
                _ = battement.tick() => {
                    ecrire.write_u8(relayeur::BAT).await?;
                    continue;
                }
                _ = tokio::time::sleep_until(limite) => return Ok(()),
                o = lire.read_u8() => o?,
            };
            limite = tokio::time::Instant::now() + relayeur::SILENCE;
            if octet != relayeur::APPEL {
                continue;
            }
            let mut appel: Numero = [0; relayeur::NUMERO];
            lire.read_exact(&mut appel).await?;
            let (moi, acces) = (self.clone(), acces.clone());
            tokio::spawn(async move {
                if let Ok(place) = moi.places.clone().acquire_owned().await
                    && let Ok(flux) = acces.relais(Role::Reponse, &appel).await
                {
                    moi.servir(flux, place).await;
                }
            });
        }
    }

    async fn servir(
        self: Arc<Self>,
        mut client: TcpStream,
        place: tokio::sync::OwnedSemaphorePermit,
    ) {
        regler(&client);
        let Ok(Ok(id)) =
            tokio::time::timeout(DELAI_LIEN, accueillir(&mut client, &self.d.cle)).await
        else {
            return;
        };
        drop(place);
        if id == ESSAI {
            let _ = envoyer(&mut client, &[0]).await;
            return;
        }
        match self.ouvrir(id).await {
            Ok(mut hote) => {
                if envoyer(&mut client, &[0]).await.is_err() {
                    return;
                }
                self.etat.lock().unwrap().relais += 1;
                let _ = tokio::io::copy_bidirectional(&mut client, &mut hote).await;
                self.etat.lock().unwrap().relais -= 1;
            }
            Err(e) => {
                let msg: String = court(&e).chars().take(200).collect();
                let _ = envoyer(&mut client, &[&[1u8], msg.as_bytes()].concat()).await;
            }
        }
    }

    /// Connexion directe vers un hôte de la base, depuis ce réseau.
    async fn ouvrir(&self, id: Id) -> Result<TcpStream> {
        let hote = match self.d.db.host(id).await {
            Err(Error::Offline(_)) => self
                .hotes
                .read()
                .unwrap()
                .iter()
                .find(|h| h.id == id)
                .cloned()
                .ok_or_else(|| Error::NotFound(format!("hôte {id}")))?,
            r => r?,
        };
        let ici = self.etat.lock().unwrap().site;
        if hote.site_id.is_some() && hote.site_id != ici {
            return Err(Error::Invalid(format!(
                "{} est rattaché à un autre site",
                hote.name
            )));
        }
        let injoignable = |cause: &str| {
            Error::Lien(format!(
                "{} ({}:{}) injoignable depuis « {} » : {cause}",
                hote.name, hote.address, hote.port, self.d.site.name
            ))
        };
        let s = tokio::time::timeout(
            DELAI_HOTE,
            TcpStream::connect((hote.address.as_str(), hote.port)),
        )
        .await
        .map_err(|_| injoignable("délai dépassé"))?
        .map_err(|e| injoignable(&court(&e.into())))?;
        regler(&s);
        Ok(s)
    }
}

#[cfg(test)]
mod tests;
