//! Service relais (`rackline-relais`), à installer sur le serveur de la
//! base : il achemine les connexions entre des instances qui ne peuvent
//! parler qu'à ce serveur.
//!
//! Chaque instance s'y connecte **en sortie**. Une passerelle garde une
//! connexion d'écoute ouverte ; quand une autre instance l'appelle, le
//! relais la prévient, elle ouvre une connexion de réponse, et le relais
//! met les deux bout à bout.
//!
//! Le relais n'a ni mot de passe ni accès à la base. Les instances se
//! retrouvent par un numéro de salon dérivé de la clé de la base, puis
//! s'authentifient entre elles à travers lui (voir [`super`]) : il ne
//! transporte que du SSH déjà chiffré.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, oneshot};

use super::regler;
use crate::vault::random_bytes;
use crate::{Error, Result};

/// Port TCP du relais.
pub const PORT: u16 = 8488;
/// Connexions simultanées, au plus.
const MAX: usize = 1024;
/// Délai pour se présenter.
const DELAI: Duration = Duration::from_secs(5);
/// Délai laissé à une passerelle pour répondre à un appel.
const DELAI_REPONSE: Duration = Duration::from_secs(8);
/// Signe de vie d'une passerelle sur sa connexion d'écoute.
pub(super) const BATTEMENT: Duration = Duration::from_secs(20);
/// Silence au-delà duquel la connexion d'écoute est vue comme morte.
pub(super) const SILENCE: Duration = Duration::from_secs(50);

const MAGIE: &[u8; 4] = b"RLR1";
/// Longueur d'un numéro (instance ou appel) : 32 caractères hexadécimaux.
pub(super) const NUMERO: usize = 32;
const PRESENTATION: usize = MAGIE.len() + 1 + 32 + NUMERO;

pub(super) const BAT: u8 = b'P';
pub(super) const APPEL: u8 = b'C';

const OK: u8 = 0;
const ABSENTE: u8 = 1;
const MUETTE: u8 = 2;

pub(super) type Numero = [u8; NUMERO];
pub(super) type Salon = [u8; 32];

/// Ce que vient faire une connexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Role {
    /// Passerelle qui attend des appels, sous son numéro d'instance.
    Ecoute = b'E',
    /// Appel d'une instance, par son numéro.
    Appel = b'A',
    /// Passerelle qui répond à un appel, par le numéro de l'appel.
    Reponse = b'R',
}

/// Numéro d'instance au format du relais.
pub(super) fn numero(uid: &str) -> Result<Numero> {
    uid.as_bytes()
        .try_into()
        .map_err(|_| Error::Lien("numéro d'instance invalide".into()))
}

/// Côté instance : se présente au relais et attend son accord.
pub(super) async fn se_presenter(
    s: &mut TcpStream,
    role: Role,
    salon: &Salon,
    numero: &Numero,
) -> Result<()> {
    s.write_all(&[MAGIE.as_slice(), &[role as u8], salon, numero].concat())
        .await?;
    let r = tokio::time::timeout(DELAI + DELAI_REPONSE, s.read_u8())
        .await
        .map_err(|_| Error::Lien("le relais ne répond pas".into()))?
        .map_err(|_| Error::Lien("pas de service relais sur ce serveur".into()))?;
    match r {
        OK => Ok(()),
        ABSENTE => Err(Error::Lien("instance pas connectée au relais".into())),
        MUETTE => Err(Error::Lien("l'instance ne répond pas au relais".into())),
        _ => Err(Error::Lien("réponse inattendue du relais".into())),
    }
}

struct Ecoutante {
    /// Distingue deux connexions successives de la même instance.
    ordre: u64,
    appels: mpsc::Sender<Numero>,
}

#[derive(Default)]
struct Registre {
    ordre: u64,
    ecoutes: HashMap<(Salon, Numero), Ecoutante>,
    attentes: HashMap<(Salon, Numero), oneshot::Sender<TcpStream>>,
}

/// Fait tourner le relais sur une socket déjà ouverte, sans fin.
pub async fn servir(ecoute: TcpListener) {
    let registre = Arc::new(Mutex::new(Registre::default()));
    let places = Arc::new(Semaphore::new(MAX));
    loop {
        let Ok(place) = places.clone().acquire_owned().await else {
            return;
        };
        match ecoute.accept().await {
            Ok((s, _)) => {
                let registre = registre.clone();
                tokio::spawn(async move {
                    let _place = place;
                    let _ = accueillir(s, &registre).await;
                });
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

/// Ouvre la socket du relais puis le fait tourner.
pub async fn lancer(adresse: SocketAddr) -> Result<()> {
    servir(TcpListener::bind(adresse).await?).await;
    Ok(())
}

async fn accueillir(mut s: TcpStream, registre: &Mutex<Registre>) -> Result<()> {
    regler(&s);
    let mut p = [0u8; PRESENTATION];
    tokio::time::timeout(DELAI, s.read_exact(&mut p))
        .await
        .map_err(|_| Error::Lien("présentation trop lente".into()))??;
    let Some(reste) = p.strip_prefix(MAGIE.as_slice()) else {
        return Ok(());
    };
    let salon: Salon = reste[1..33].try_into().expect("taille fixe");
    let numero: Numero = reste[33..].try_into().expect("taille fixe");
    let cle = (salon, numero);
    match reste[0] {
        r if r == Role::Ecoute as u8 => ecouter(s, registre, cle).await,
        r if r == Role::Appel as u8 => appeler(s, registre, cle).await,
        r if r == Role::Reponse as u8 => {
            let attente = registre.lock().unwrap().attentes.remove(&cle);
            match attente {
                Some(a) => {
                    s.write_u8(OK).await?;
                    let _ = a.send(s);
                }
                None => s.write_u8(ABSENTE).await?,
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Connexion d'écoute d'une passerelle : lui transmet les appels tant
/// qu'elle donne signe de vie.
async fn ecouter(mut s: TcpStream, registre: &Mutex<Registre>, cle: (Salon, Numero)) -> Result<()> {
    let (appels, mut recus) = mpsc::channel(32);
    let ordre = {
        let mut r = registre.lock().unwrap();
        r.ordre += 1;
        let ordre = r.ordre;
        // Une instance qui se reconnecte remplace sa connexion précédente.
        r.ecoutes.insert(cle, Ecoutante { ordre, appels });
        ordre
    };
    let fin = async {
        s.write_u8(OK).await?;
        let (mut lire, mut ecrire) = s.split();
        let mut limite = tokio::time::Instant::now() + SILENCE;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(limite) => break,
                b = lire.read_u8() => match b? {
                    BAT => {
                        limite = tokio::time::Instant::now() + SILENCE;
                        ecrire.write_u8(BAT).await?;
                    }
                    _ => break,
                },
                a = recus.recv() => match a {
                    Some(n) => ecrire.write_all(&[&[APPEL], n.as_slice()].concat()).await?,
                    None => break,
                },
            }
        }
        Ok(())
    }
    .await;
    let mut r = registre.lock().unwrap();
    if r.ecoutes.get(&cle).is_some_and(|e| e.ordre == ordre) {
        r.ecoutes.remove(&cle);
    }
    fin
}

/// Appel d'une instance : prévient la passerelle, attend sa réponse, puis
/// relie les deux connexions.
async fn appeler(
    mut s: TcpStream,
    registre: &Mutex<Registre>,
    (salon, cible): (Salon, Numero),
) -> Result<()> {
    let appel = numero(&hex::encode(random_bytes::<16>()?))?;
    let (pret, reponse) = oneshot::channel();
    let appels = {
        let mut r = registre.lock().unwrap();
        let a = r.ecoutes.get(&(salon, cible)).map(|e| e.appels.clone());
        if a.is_some() {
            r.attentes.insert((salon, appel), pret);
        }
        a
    };
    let Some(appels) = appels else {
        s.write_u8(ABSENTE).await?;
        return Ok(());
    };
    let recue = match appels.try_send(appel) {
        Ok(()) => tokio::time::timeout(DELAI_REPONSE, reponse).await.ok(),
        Err(_) => None,
    };
    registre.lock().unwrap().attentes.remove(&(salon, appel));
    let Some(Ok(mut autre)) = recue else {
        s.write_u8(MUETTE).await?;
        return Ok(());
    };
    s.write_u8(OK).await?;
    tokio::io::copy_bidirectional(&mut s, &mut autre).await?;
    Ok(())
}
