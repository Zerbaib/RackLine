//! Relais vers les hôtes à travers le serveur RackLine, côté poste.
//!
//! Le poste ne joint pas les hôtes lui-même : pour chaque hôte, il ouvre
//! un port local (127.0.0.1) dont chaque connexion part en WebSocket vers
//! `/api/v1/relais/{id}` sur le serveur, qui ouvre la connexion TCP vers
//! l'hôte (en direct ou par son tunnel). SSH, SFTP, métriques et
//! commandes groupées s'y connectent comme à l'hôte : le chiffrement SSH
//! reste de bout en bout, le serveur ne recopie que des octets.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{self, Message};

use crate::model::Id;
use crate::{Error, Result};

/// Taille des morceaux lus côté TCP.
const MORCEAU: usize = 16 * 1024;

/// Jeton d'accès partagé : renouvelé par le poste, lu à chaque nouvelle
/// connexion relayée.
pub type JetonAcces = Arc<RwLock<String>>;

/// Ports locaux ouverts vers les hôtes d'un compte.
pub struct Relais {
    base: String,
    acces: JetonAcces,
    ports: tokio::sync::Mutex<HashMap<Id, u16>>,
}

impl std::fmt::Debug for Relais {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relais")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

/// Adresse WebSocket du serveur : `https://` devient `wss://`, `http://`
/// devient `ws://`. Le chemin éventuel est gardé, sans `/` final.
pub fn url_ws(url_serveur: &str) -> Result<String> {
    let u = url_serveur.trim().trim_end_matches('/');
    if let Some(r) = u.strip_prefix("https://") {
        Ok(format!("wss://{r}"))
    } else if let Some(r) = u.strip_prefix("http://") {
        Ok(format!("ws://{r}"))
    } else {
        Err(Error::Invalid(
            "adresse du serveur : https://… attendu".into(),
        ))
    }
}

impl Relais {
    /// Relais vers le serveur `url_serveur` (`https://…`).
    pub fn nouveau(url_serveur: &str, acces: JetonAcces) -> Result<Self> {
        Ok(Self {
            base: url_ws(url_serveur)?,
            acces,
            ports: tokio::sync::Mutex::new(HashMap::new()),
        })
    }

    /// Adresse du relais d'un hôte.
    pub fn url(&self, hote: Id) -> String {
        format!("{}/api/v1/relais/{hote}", self.base)
    }

    /// Port local relié à l'hôte, ouvert à la première demande.
    pub async fn port(self: &Arc<Self>, hote: Id) -> Result<u16> {
        let mut ports = self.ports.lock().await;
        if let Some(p) = ports.get(&hote) {
            return Ok(*p);
        }
        let l = TcpListener::bind("127.0.0.1:0").await?;
        let port = l.local_addr()?.port();
        let moi = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Ok((tcp, _)) = l.accept().await {
                // Le relais a été libéré : on ferme le port.
                let Some(r) = moi.upgrade() else { break };
                tokio::spawn(async move {
                    if let Ok(ws) = r.ouvrir(hote).await {
                        pont(ws, tcp).await;
                    }
                });
            }
        });
        ports.insert(hote, port);
        Ok(port)
    }

    /// Ouvre la WebSocket vers l'hôte.
    pub async fn ouvrir(
        &self,
        hote: Id,
    ) -> Result<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>>
    {
        let mut req = self
            .url(hote)
            .into_client_request()
            .map_err(|e| Error::Invalid(format!("adresse du relais : {e}")))?;
        let jeton = self.acces.read().unwrap_or_else(|e| e.into_inner()).clone();
        let valeur = HeaderValue::from_str(&format!("Bearer {jeton}"))
            .map_err(|_| Error::Invalid("jeton d'accès invalide".into()))?;
        req.headers_mut().insert("authorization", valeur);
        match tokio_tungstenite::connect_async(req).await {
            Ok((ws, _)) => Ok(ws),
            Err(tungstenite::Error::Http(r)) => Err(Error::Ssh(match r.status().as_u16() {
                401 => "relais refusé : session expirée".to_owned(),
                403 => "relais refusé par le serveur (hôte interdit ou qui ne parle pas SSH)"
                    .to_owned(),
                404 => "relais : hôte inconnu du serveur".to_owned(),
                502 => "relais : hôte injoignable depuis le serveur".to_owned(),
                s => format!("relais refusé (HTTP {s})"),
            })),
            Err(e) => Err(Error::Offline(format!(
                "serveur RackLine injoignable : {e}"
            ))),
        }
    }
}

/// Recopie les octets entre la WebSocket et la connexion TCP locale,
/// jusqu'à ce qu'un des deux côtés ferme.
async fn pont<S>(ws: tokio_tungstenite::WebSocketStream<S>, tcp: TcpStream)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut ws_tx, mut ws_rx) = ws.split();
    let (mut lire, mut ecrire) = tcp.into_split();
    let montant = async {
        let mut buf = vec![0u8; MORCEAU];
        while let Ok(n) = lire.read(&mut buf).await {
            if n == 0
                || ws_tx
                    .send(Message::binary(buf[..n].to_vec()))
                    .await
                    .is_err()
            {
                break;
            }
        }
        let _ = ws_tx.send(Message::Close(None)).await;
    };
    let descendant = async {
        while let Some(Ok(m)) = ws_rx.next().await {
            match m {
                Message::Binary(b) => {
                    if ecrire.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = ecrire.shutdown().await;
    };
    tokio::select! {
        _ = montant => {}
        _ = descendant => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresses() {
        assert_eq!(
            url_ws("https://rackline.zerbaib.fr/").unwrap(),
            "wss://rackline.zerbaib.fr"
        );
        assert_eq!(
            url_ws(" http://127.0.0.1:8485 ").unwrap(),
            "ws://127.0.0.1:8485"
        );
        assert!(url_ws("rackline.zerbaib.fr").is_err());
        let r = Relais::nouveau("https://x.fr/rl", Arc::new(RwLock::new(String::new()))).unwrap();
        assert_eq!(r.url(7), "wss://x.fr/rl/api/v1/relais/7");
        assert!(format!("{r:?}").contains("wss://x.fr/rl"));
    }

    /// Faux serveur de relais : vérifie le jeton, puis relie la
    /// WebSocket à `cible` (ou répond par un code HTTP).
    async fn faux_serveur(cible: std::net::SocketAddr) -> u16 {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let verif = |req: &Request, rep: Response| {
                        let auth = req
                            .headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok());
                        let code = match (auth, req.uri().path()) {
                            (Some("Bearer bon"), "/api/v1/relais/1") => return Ok(rep),
                            (Some("Bearer bon"), "/api/v1/relais/2") => 502,
                            (Some("Bearer bon"), "/api/v1/relais/3") => 418,
                            (Some("Bearer bon"), "/api/v1/relais/4") => 403,
                            (Some("Bearer bon"), _) => 404,
                            _ => 401,
                        };
                        let mut r = tokio_tungstenite::tungstenite::http::Response::new(None);
                        *r.status_mut() =
                            tokio_tungstenite::tungstenite::http::StatusCode::from_u16(code)
                                .unwrap();
                        Err(r)
                    };
                    if let Ok(ws) = tokio_tungstenite::accept_hdr_async(s, verif).await {
                        let tcp = TcpStream::connect(cible).await.unwrap();
                        pont(ws, tcp).await;
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn port_local_relie_a_l_hote() {
        let echo = crate::testing::echo_server().await;
        let port = faux_serveur(echo).await;
        let jeton = Arc::new(RwLock::new("bon".to_owned()));
        let r = Arc::new(Relais::nouveau(&format!("http://127.0.0.1:{port}"), jeton).unwrap());
        let local = r.port(1).await.unwrap();
        // Même port pour le même hôte.
        assert_eq!(r.port(1).await.unwrap(), local);
        for _ in 0..2 {
            let mut s = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
            let gros = vec![7u8; 100_000];
            s.write_all(b"bonjour").await.unwrap();
            let mut buf = [0u8; 7];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"bonjour");
            s.write_all(&gros).await.unwrap();
            let mut retour = vec![0u8; gros.len()];
            s.read_exact(&mut retour).await.unwrap();
            assert_eq!(retour, gros);
        }
    }

    #[tokio::test]
    async fn refus_du_serveur() {
        let echo = crate::testing::echo_server().await;
        let port = faux_serveur(echo).await;
        let jeton = Arc::new(RwLock::new("bon".to_owned()));
        let r = Relais::nouveau(&format!("http://127.0.0.1:{port}"), jeton.clone()).unwrap();
        let msg = |e: Error| e.to_string();
        assert!(msg(r.ouvrir(2).await.unwrap_err()).contains("injoignable depuis le serveur"));
        assert!(msg(r.ouvrir(3).await.unwrap_err()).contains("HTTP 418"));
        assert!(msg(r.ouvrir(4).await.unwrap_err()).contains("refusé par le serveur"));
        assert!(msg(r.ouvrir(9).await.unwrap_err()).contains("hôte inconnu"));
        *jeton.write().unwrap() = "mauvais".into();
        assert!(msg(r.ouvrir(1).await.unwrap_err()).contains("session expirée"));
        *jeton.write().unwrap() = "a\nb".into();
        assert!(matches!(r.ouvrir(1).await, Err(Error::Invalid(_))));
        // Serveur absent.
        *jeton.write().unwrap() = "bon".into();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mort = l.local_addr().unwrap().port();
        drop(l);
        let r = Relais::nouveau(&format!("http://127.0.0.1:{mort}"), jeton).unwrap();
        assert!(matches!(r.ouvrir(1).await, Err(Error::Offline(_))));
    }

    #[tokio::test]
    async fn port_ferme_quand_le_relais_est_libere() {
        let echo = crate::testing::echo_server().await;
        let port = faux_serveur(echo).await;
        let r = Arc::new(
            Relais::nouveau(
                &format!("http://127.0.0.1:{port}"),
                Arc::new(RwLock::new("bon".into())),
            )
            .unwrap(),
        );
        let local = r.port(1).await.unwrap();
        drop(r);
        // La connexion suivante est acceptée puis la boucle s'arrête.
        let s = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
        drop(s);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(TcpStream::connect(("127.0.0.1", local)).await.is_err());
    }
}
