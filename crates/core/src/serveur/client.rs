//! Client du serveur RackLine, côté poste.
//!
//! Le poste parle au serveur en HTTPS (JSON). Il ne lui confie jamais son
//! mot de passe : seule la clé de connexion dérivée part, et les secrets
//! sont chiffrés avec la clé de compte avant l'envoi. Le jeton d'accès
//! (15 min) est renouvelé tout seul avec le jeton de l'appareil.

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::annuaire::{Appareil, Compte, Evenement};
use super::operation::Operation;
use super::relais::{JetonAcces, Relais};
use crate::cache::Snapshot;
use crate::compte::{CleConnexion, ClesPoste, Inscription, Kdf};
use crate::model::Id;
use crate::vault::{KdfParams, MasterKey, Sealed};
use crate::{Error, Result};

/// Durée pendant laquelle la base lue reste valable sans la redemander.
const FRAICHEUR: Duration = Duration::from_secs(2);
/// Délai d'une requête.
const DELAI: Duration = Duration::from_secs(15);

/// État public du serveur.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EtatServeur {
    pub version: String,
    /// Faux tant qu'aucun compte n'existe (premier compte à créer).
    pub pret: bool,
}

/// Session ouverte : le client et la clé de compte.
pub struct Ouverture {
    pub client: ClientServeur,
    /// Clé de compte : chiffre et déchiffre les secrets.
    pub cle: MasterKey,
    /// Sel et paramètres du compte (gardés pour le mode hors ligne).
    pub kdf: Kdf,
    /// Enveloppe de la clé de compte (gardée pour le mode hors ligne).
    pub enveloppe: Sealed,
}

impl std::fmt::Debug for Ouverture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ouverture")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

/// Client connecté à un compte.
pub struct ClientServeur {
    url: String,
    http: reqwest::Client,
    connexion: CleConnexion,
    jeton: Zeroizing<String>,
    acces: JetonAcces,
    session: RwLock<(Compte, Id)>,
    base: std::sync::Mutex<Option<(Instant, Snapshot)>>,
    relais: Arc<Relais>,
}

impl std::fmt::Debug for ClientServeur {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientServeur")
            .field("url", &self.url)
            .field("compte", &self.compte().login)
            .finish_non_exhaustive()
    }
}

/// Vérifie l'adresse du serveur : HTTPS obligatoire, sauf vers le poste
/// lui-même ou une adresse privée du LAN (essais, réseau maison).
pub fn verifier_url(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches('/');
    let u = reqwest::Url::parse(url)
        .map_err(|_| Error::Invalid(format!("adresse du serveur invalide : {url}")))?;
    let hote = u.host_str().unwrap_or_default();
    match u.scheme() {
        "https" if !hote.is_empty() => Ok(url.to_owned()),
        "http" => {
            let local = hote == "localhost"
                || hote
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| match ip {
                        std::net::IpAddr::V4(v) => v.is_loopback() || v.is_private(),
                        std::net::IpAddr::V6(v) => v.is_loopback(),
                    });
            if local {
                Ok(url.to_owned())
            } else {
                Err(Error::Invalid(
                    "adresse du serveur : https:// obligatoire hors du réseau local".into(),
                ))
            }
        }
        _ => Err(Error::Invalid(format!(
            "adresse du serveur invalide : {url}"
        ))),
    }
}

fn http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(DELAI)
        .connect_timeout(Duration::from_secs(5))
        .user_agent(concat!("rackline/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| Error::Invalid(format!("client HTTP : {e}")))
}

/// Une requête ; les erreurs du serveur deviennent des erreurs du cœur.
async fn appel(
    http: &reqwest::Client,
    url: &str,
    methode: Method,
    chemin: &str,
    corps: Option<Value>,
    acces: Option<&str>,
) -> Result<Value> {
    let mut r = http.request(methode, format!("{url}/api/v1/{chemin}"));
    if let Some(a) = acces {
        r = r.bearer_auth(a);
    }
    if let Some(c) = corps {
        r = r
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(c.to_string());
    }
    let rep = r
        .send()
        .await
        .map_err(|e| Error::Offline(format!("serveur RackLine injoignable : {e}")))?;
    let status = rep.status();
    let texte = rep
        .text()
        .await
        .map_err(|e| Error::Offline(format!("réponse du serveur coupée : {e}")))?;
    let v: Value = serde_json::from_str(&texte).unwrap_or(Value::String(texte));
    if status.is_success() {
        return Ok(v);
    }
    let msg = v["erreur"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
    Err(match status {
        StatusCode::UNAUTHORIZED if msg.contains("mot de passe") => Error::BadPassword,
        StatusCode::NOT_FOUND => Error::NotFound(msg),
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT => {
            Error::Offline(format!("serveur RackLine indisponible ({msg})"))
        }
        s if s.is_server_error() => Error::Db(format!("serveur RackLine : {msg}")),
        _ => Error::Invalid(msg),
    })
}

fn lire<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| Error::Invalid(format!("réponse du serveur : {e}")))
}

/// État public du serveur (version, premier compte à créer ?).
pub async fn etat(url: &str) -> Result<EtatServeur> {
    let url = verifier_url(url)?;
    lire(appel(&http()?, &url, Method::GET, "etat", None, None).await?)
}

/// Crée le compte administrateur d'un serveur neuf, avec le code
/// d'installation affiché dans son journal.
pub async fn creer_premier_compte(
    url: &str,
    code: &str,
    login: &str,
    mot_de_passe: &str,
    params: KdfParams,
) -> Result<Compte> {
    creer(url, "premier-compte", code, login, mot_de_passe, params).await
}

/// Crée un compte avec une invitation.
pub async fn inscrire(
    url: &str,
    code: &str,
    login: &str,
    mot_de_passe: &str,
    params: KdfParams,
) -> Result<Compte> {
    creer(url, "inscription", code, login, mot_de_passe, params).await
}

async fn creer(
    url: &str,
    route: &str,
    code: &str,
    login: &str,
    mot_de_passe: &str,
    params: KdfParams,
) -> Result<Compte> {
    let url = verifier_url(url)?;
    let (ins, _) = Inscription::nouvelle(login, mot_de_passe, params)?;
    lire(
        appel(
            &http()?,
            &url,
            Method::POST,
            route,
            Some(json!({ "code": code.trim(), "inscription": ins })),
            None,
        )
        .await?,
    )
}

async fn kdf(http: &reqwest::Client, url: &str, login: &str) -> Result<Kdf> {
    lire(
        appel(
            http,
            url,
            Method::POST,
            "kdf",
            Some(json!({ "login": login })),
            None,
        )
        .await?,
    )
}

#[derive(Deserialize)]
struct RepSession {
    compte: Compte,
    appareil: Id,
    #[serde(default)]
    jeton: Option<String>,
    enveloppe: Sealed,
    acces: String,
}

impl ClientServeur {
    /// Première connexion d'un appareil : enregistre l'appareil et rend
    /// son jeton (à garder chiffré sur le poste, voir [`Self::jeton`]).
    pub async fn connecter(
        url: &str,
        login: &str,
        mot_de_passe: &str,
        appareil: &str,
    ) -> Result<Ouverture> {
        let url = verifier_url(url)?;
        let login = login.trim().to_lowercase();
        let http = http()?;
        let kdf = kdf(&http, &url, &login).await?;
        let cles = ClesPoste::deriver(mot_de_passe.as_bytes(), &kdf)?;
        let rep: RepSession = lire(
            appel(
                &http,
                &url,
                Method::POST,
                "connexion",
                Some(json!({ "login": login, "connexion": cles.connexion, "appareil": appareil })),
                None,
            )
            .await?,
        )?;
        Self::ouvrir(url, http, cles, rep, kdf)
    }

    /// Reprise d'un appareil déjà enregistré : son jeton et le mot de
    /// passe (ressaisi au déverrouillage).
    pub async fn reprendre(
        url: &str,
        login: &str,
        jeton: &str,
        mot_de_passe: &str,
    ) -> Result<Ouverture> {
        let url = verifier_url(url)?;
        let http = http()?;
        let kdf = kdf(&http, &url, &login.trim().to_lowercase()).await?;
        let cles = ClesPoste::deriver(mot_de_passe.as_bytes(), &kdf)?;
        let mut rep: RepSession = lire(
            appel(
                &http,
                &url,
                Method::POST,
                "session",
                Some(json!({ "jeton": jeton, "connexion": cles.connexion })),
                None,
            )
            .await?,
        )?;
        rep.jeton = Some(jeton.to_owned());
        Self::ouvrir(url, http, cles, rep, kdf)
    }

    fn ouvrir(
        url: String,
        http: reqwest::Client,
        cles: ClesPoste,
        rep: RepSession,
        kdf: Kdf,
    ) -> Result<Ouverture> {
        let cle = cles.ouvrir(&rep.enveloppe)?;
        let acces: JetonAcces = Arc::new(RwLock::new(rep.acces));
        let relais = Arc::new(Relais::nouveau(&url, acces.clone())?);
        let client = Self {
            url,
            http,
            connexion: cles.connexion.clone(),
            jeton: Zeroizing::new(rep.jeton.unwrap_or_default()),
            acces,
            session: RwLock::new((rep.compte, rep.appareil)),
            base: std::sync::Mutex::new(None),
            relais,
        };
        Ok(Ouverture {
            client,
            cle,
            kdf,
            enveloppe: rep.enveloppe,
        })
    }

    /// Client prêt sans avoir joint le serveur (déverrouillage hors
    /// ligne) : la première requête ouvrira la session avec
    /// [`Self::renouveler`].
    pub fn hors_ligne(
        url: &str,
        login: &str,
        jeton: &str,
        connexion: CleConnexion,
    ) -> Result<Self> {
        let url = verifier_url(url)?;
        let acces: JetonAcces = Arc::new(RwLock::new(String::new()));
        let relais = Arc::new(Relais::nouveau(&url, acces.clone())?);
        let compte = Compte {
            id: 0,
            login: login.trim().to_lowercase(),
            admin: false,
            base: String::new(),
            cree_le: 0,
        };
        Ok(Self {
            url,
            http: http()?,
            connexion,
            jeton: Zeroizing::new(jeton.to_owned()),
            acces,
            session: RwLock::new((compte, 0)),
            base: std::sync::Mutex::new(None),
            relais,
        })
    }

    /// Le compte connecté.
    pub fn compte(&self) -> Compte {
        self.session
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .clone()
    }

    /// Cet appareil sur le serveur.
    pub fn appareil(&self) -> Id {
        self.session.read().unwrap_or_else(|e| e.into_inner()).1
    }

    /// Adresse du serveur.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Jeton de l'appareil, à garder (chiffré) sur le poste.
    pub fn jeton(&self) -> &str {
        &self.jeton
    }

    /// Ouvre ou rouvre la session (jeton d'accès expiré, retour du
    /// réseau). Rend l'enveloppe de la clé de compte.
    pub async fn renouveler(&self) -> Result<Sealed> {
        let rep: RepSession = lire(
            appel(
                &self.http,
                &self.url,
                Method::POST,
                "session",
                Some(json!({ "jeton": &*self.jeton, "connexion": self.connexion })),
                None,
            )
            .await?,
        )?;
        *self.acces.write().unwrap_or_else(|e| e.into_inner()) = rep.acces;
        *self.session.write().unwrap_or_else(|e| e.into_inner()) = (rep.compte, rep.appareil);
        Ok(rep.enveloppe)
    }

    /// Requête authentifiée ; un accès expiré est renouvelé une fois.
    async fn requete(&self, methode: Method, chemin: &str, corps: Option<Value>) -> Result<Value> {
        for essai in 0..2 {
            let acces = self.acces.read().unwrap_or_else(|e| e.into_inner()).clone();
            match appel(
                &self.http,
                &self.url,
                methode.clone(),
                chemin,
                corps.clone(),
                Some(&acces),
            )
            .await
            {
                Err(Error::Invalid(m))
                    if essai == 0 && m.contains("session absente ou expirée") =>
                {
                    self.renouveler().await?;
                }
                r => return r,
            }
        }
        unreachable!("deux essais au plus")
    }

    /// Toute la base du compte (secrets chiffrés), relue au plus toutes
    /// les deux secondes.
    pub async fn donnees(&self) -> Result<Snapshot> {
        if let Some((quand, s)) = &*self.base.lock().unwrap_or_else(|e| e.into_inner())
            && quand.elapsed() < FRAICHEUR
        {
            return Ok(s.clone());
        }
        let s: Snapshot = lire(self.requete(Method::GET, "donnees", None).await?)?;
        *self.base.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), s.clone()));
        Ok(s)
    }

    /// Une écriture sur la base du compte.
    pub async fn operation(&self, op: &Operation) -> Result<Value> {
        op.verifier()?;
        let corps = serde_json::to_value(op).map_err(|e| Error::Invalid(e.to_string()))?;
        let r = self.requete(Method::POST, "operations", Some(corps)).await;
        // Relire la base à la prochaine lecture, même après un échec.
        *self.base.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(r?["resultat"].take())
    }

    /// Port local relié à un hôte par le serveur.
    pub async fn port_relais(&self, hote: Id) -> Result<u16> {
        self.relais.port(hote).await
    }

    /// Vérifie que le serveur répond et que la session tient.
    pub async fn ping(&self) -> Result<()> {
        self.requete(Method::GET, "moi", None).await.map(|_| ())
    }

    /// Appareils du compte, et celui-ci.
    pub async fn appareils(&self) -> Result<Vec<Appareil>> {
        lire(self.requete(Method::GET, "appareils", None).await?["appareils"].take())
    }

    /// Révoque un appareil du compte.
    pub async fn revoquer(&self, appareil: Id) -> Result<()> {
        self.requete(Method::DELETE, &format!("appareils/{appareil}"), None)
            .await
            .map(|_| ())
    }

    /// Déconnecte cet appareil (son jeton ne vaut plus rien).
    pub async fn deconnecter(&self) -> Result<()> {
        self.requete(Method::POST, "deconnexion", None)
            .await
            .map(|_| ())
    }

    /// Change le mot de passe ; les autres appareils sont déconnectés.
    /// Rend le nouveau sel et la nouvelle enveloppe.
    pub async fn changer_mot_de_passe(
        &mut self,
        cle: &MasterKey,
        nouveau: &str,
        params: KdfParams,
    ) -> Result<(Kdf, Sealed)> {
        let ins = Inscription::avec_cle(&self.compte().login, nouveau, params, cle)?;
        self.requete(
            Method::POST,
            "mot-de-passe",
            Some(json!({ "ancienne": self.connexion, "inscription": ins })),
        )
        .await?;
        self.connexion = ins.connexion.clone();
        Ok((ins.kdf, ins.enveloppe))
    }

    /// Invitation à usage unique (administrateur).
    pub async fn inviter(&self, heures: i64) -> Result<String> {
        let mut v = self
            .requete(
                Method::POST,
                "invitations",
                Some(json!({ "heures": heures })),
            )
            .await?;
        lire(v["code"].take())
    }

    /// Comptes du serveur (administrateur).
    pub async fn comptes(&self) -> Result<Vec<Compte>> {
        lire(self.requete(Method::GET, "comptes", None).await?)
    }

    /// Supprime un compte et sa base (administrateur).
    pub async fn supprimer_compte(&self, compte: Id) -> Result<()> {
        self.requete(Method::DELETE, &format!("comptes/{compte}"), None)
            .await
            .map(|_| ())
    }

    /// Journal du serveur (administrateur).
    pub async fn journal(&self) -> Result<Vec<Evenement>> {
        lire(self.requete(Method::GET, "journal", None).await?)
    }

    /// Remplace le jeton d'accès (tests de l'expiration).
    #[cfg(any(test, feature = "testing"))]
    pub fn forcer_acces(&self, acces: &str) {
        *self.acces.write().unwrap() = acces.to_owned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresses() {
        assert_eq!(
            verifier_url(" https://rl.zerbaib.fr/ ").unwrap(),
            "https://rl.zerbaib.fr"
        );
        assert!(verifier_url("http://rl.zerbaib.fr").is_err());
        for ok in [
            "http://127.0.0.1:8485",
            "http://localhost:8485",
            "http://192.168.1.10",
            "http://10.0.0.2:80",
            "http://[::1]:8485",
        ] {
            assert!(verifier_url(ok).is_ok(), "{ok}");
        }
        for ko in [
            "http://8.8.8.8",
            "ftp://x",
            "rl.zerbaib.fr",
            "https://",
            "http://[2001:db8::1]",
        ] {
            assert!(verifier_url(ko).is_err(), "{ko}");
        }
    }

    /// Faux serveur HTTP : répond `status` et `corps` à toute requête.
    async fn faux(status: u16, corps: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let rep = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{corps}",
                    corps.len()
                );
                let _ = s.write_all(rep.as_bytes()).await;
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    #[tokio::test]
    async fn erreurs_du_serveur() {
        type Attendu = fn(&Error) -> bool;
        let cas: [(u16, &'static str, Attendu); 7] = [
            (502, "", |e| matches!(e, Error::Offline(_))),
            (503, "", |e| matches!(e, Error::Offline(_))),
            (500, r#"{"erreur":"erreur interne du serveur"}"#, |e| {
                matches!(e, Error::Db(_))
            }),
            (404, r#"{"erreur":"hôte 3"}"#, |e| {
                matches!(e, Error::NotFound(_))
            }),
            (
                401,
                r#"{"erreur":"identifiant ou mot de passe incorrect"}"#,
                |e| matches!(e, Error::BadPassword),
            ),
            (429, r#"{"erreur":"trop d'essais"}"#, |e| {
                e.to_string().contains("trop d'essais")
            }),
            (418, "pas du json", |e| e.to_string().contains("HTTP 418")),
        ];
        for (status, corps, attendu) in cas {
            let url = faux(status, corps).await;
            let e = etat(&url).await.unwrap_err();
            assert!(attendu(&e), "{status} : {e:?}");
        }
        // Réponse 200 illisible.
        let url = faux(200, "pas du json").await;
        assert!(
            etat(&url)
                .await
                .unwrap_err()
                .to_string()
                .contains("réponse du serveur")
        );
        // Session impossible : pas de client.
        let url = faux(401, r#"{"erreur":"identifiant ou mot de passe incorrect"}"#).await;
        assert!(matches!(
            ClientServeur::connecter(&url, "hugo", "x", "pc").await,
            Err(Error::Invalid(_)) | Err(Error::BadPassword)
        ));
        assert!(
            ClientServeur::reprendre(&url, "hugo", "rla_x", "x")
                .await
                .is_err()
        );
        assert!(
            creer_premier_compte(
                "ftp://x",
                "c",
                "hugo",
                "mot-de-passe-long",
                KdfParams::insecure_for_tests()
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn client_hors_ligne() {
        let cle = ClesPoste::deriver(
            b"x",
            &Kdf::nouveau(KdfParams::insecure_for_tests()).unwrap(),
        )
        .unwrap();
        let c = ClientServeur::hors_ligne(
            "http://127.0.0.1:9",
            " Hugo ",
            "rla_x",
            cle.connexion.clone(),
        )
        .unwrap();
        assert_eq!(c.compte().login, "hugo");
        assert_eq!(c.appareil(), 0);
        assert_eq!(c.url(), "http://127.0.0.1:9");
        assert_eq!(c.jeton(), "rla_x");
        assert!(matches!(c.renouveler().await, Err(Error::Offline(_))));
        assert!(matches!(c.donnees().await, Err(Error::Offline(_))));
        assert!(
            ClientServeur::hors_ligne("http://8.8.8.8", "h", "j", cle.connexion.clone()).is_err()
        );
    }
}
