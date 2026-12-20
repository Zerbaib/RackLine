//! `rl serveur` : le serveur RackLine, à placer derrière un reverse proxy
//! HTTPS (Caddy, nginx…).
//!
//! Il n'écoute que sur l'adresse donnée (127.0.0.1:8485 par défaut). Les
//! postes s'y connectent avec un compte ; chaque compte a sa base. Les
//! secrets arrivent et repartent chiffrés : le serveur ne sait pas les
//! lire.
//!
//! Routes (`/api/v1/…`, corps et réponses en JSON) :
//!
//! | Route | Accès | Rôle |
//! |---|---|---|
//! | `GET sante` | libre | `ok` tant que le service tourne |
//! | `GET etat` | libre | version, serveur prêt (au moins un compte) |
//! | `POST kdf` | limité | sel et paramètres Argon2id d'un identifiant |
//! | `POST premier-compte` | limité | compte administrateur, avec le code d'installation |
//! | `POST inscription` | limité | compte avec une invitation |
//! | `POST connexion` | limité | connexion d'un appareil |
//! | `POST session` | limité | jeton d'accès : jeton de l'appareil et clé de connexion |
//! | `GET moi`, `GET donnees`, `POST operations` | compte | le compte, sa base, ses écritures |
//! | `GET appareils`, `DELETE appareils/{id}`, `POST deconnexion` | compte | appareils |
//! | `POST mot-de-passe` | compte | changement de mot de passe |
//! | `GET relais/{id}` (WebSocket) | compte | connexion TCP vers un hôte du compte |
//! | `POST invitations`, `GET comptes`, `DELETE comptes/{id}`, `GET journal` | administrateur | gestion |
//!
//! « limité » : 20 requêtes par minute et par adresse IP. L'adresse est
//! lue dans `X-Forwarded-For` seulement si la requête vient du poste
//! lui-même (le reverse proxy).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, FromRequestParts, Path as UrlPath, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rackline_core::Error;
use rackline_core::cache::Snapshot;
use rackline_core::compte::{CleConnexion, Inscription};
use rackline_core::db::Db;
use rackline_core::model::Id;
use rackline_core::serveur::{Compte, Operation, Socle};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;

/// Adresse d'écoute par défaut.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8485";
/// Durée de vie d'un jeton d'accès (secondes).
pub const VALIDITE_ACCES: i64 = 15 * 60;
/// Requêtes « limitées » permises par minute et par adresse.
pub const LIMITE_PAR_MINUTE: u32 = 20;
/// Délai pour joindre un hôte relayé.
pub const DELAI_RELAIS: std::time::Duration = std::time::Duration::from_secs(10);
/// Taille des morceaux lus côté TCP.
const MORCEAU: usize = 16 * 1024;
/// Préfixe des jetons d'accès.
const PREFIXE_ACCES: &str = "rls_";

/// Horloge (secondes Unix), remplaçable dans les tests.
pub type Horloge = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Jeton d'accès en mémoire : perdu au redémarrage, le poste en redemande
/// un avec le jeton de son appareil.
#[derive(Debug, Clone, Copy)]
struct Acces {
    compte: Id,
    appareil: Id,
    expire: i64,
}

/// État partagé du serveur.
pub struct Etat {
    pub socle: Socle,
    horloge: Horloge,
    acces: Mutex<HashMap<[u8; 32], Acces>>,
    /// Code à saisir pour créer le premier compte (tant qu'il n'y en a
    /// aucun). Affiché dans le journal du service.
    installation: Mutex<Option<String>>,
    limites: Mutex<HashMap<IpAddr, (i64, u32)>>,
    bases: AsyncMutex<HashMap<Id, Db>>,
    /// Le relais peut-il joindre le serveur lui-même (127.0.0.0/8, ::1) ?
    /// Non par défaut : un compte ne doit pas atteindre MariaDB ou un
    /// autre service local du serveur en se créant un hôte `127.0.0.1`.
    relais_local: std::sync::atomic::AtomicBool,
}

impl Etat {
    /// Prépare l'état ; tire un code d'installation si aucun compte
    /// n'existe encore.
    pub async fn nouveau(socle: Socle, horloge: Horloge) -> Result<Arc<Self>> {
        let installation = if socle.annuaire.nombre_de_comptes().await? == 0 {
            Some(code_aleatoire()?)
        } else {
            None
        };
        Ok(Arc::new(Self {
            socle,
            horloge,
            acces: Mutex::new(HashMap::new()),
            installation: Mutex::new(installation),
            limites: Mutex::new(HashMap::new()),
            bases: AsyncMutex::new(HashMap::new()),
            relais_local: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    /// Autorise le relais vers le serveur lui-même (tests).
    #[cfg(test)]
    pub fn autoriser_relais_local(&self) {
        self.relais_local
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Refuse un hôte qui désigne le serveur lui-même.
    async fn verifier_cible(&self, adresse: &str, port: u16) -> Result<(), Response> {
        if self.relais_local.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        let ips: Vec<IpAddr> = match adresse.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) => tokio::net::lookup_host((adresse, port))
                .await
                .map(|a| a.map(|s| s.ip()).collect())
                .unwrap_or_default(),
        };
        if ips.iter().any(|ip| ip.is_loopback() || ip.is_unspecified()) {
            return Err(erreur(
                StatusCode::FORBIDDEN,
                "relais refusé vers le serveur lui-même",
            ));
        }
        Ok(())
    }

    /// Code d'installation en attente, s'il y en a un.
    pub fn code_installation(&self) -> Option<String> {
        self.installation.lock().unwrap().clone()
    }

    fn maintenant(&self) -> i64 {
        (self.horloge)()
    }

    /// Compte une requête limitée ; `false` si l'adresse a dépassé sa
    /// part de la minute.
    fn autoriser(&self, ip: IpAddr) -> bool {
        let minute = self.maintenant() / 60;
        let mut l = self.limites.lock().unwrap();
        if l.len() > 10_000 {
            l.retain(|_, (m, _)| *m == minute);
        }
        let e = l.entry(ip).or_insert((minute, 0));
        if e.0 != minute {
            *e = (minute, 0);
        }
        e.1 += 1;
        e.1 <= LIMITE_PAR_MINUTE
    }

    fn nouvel_acces(&self, compte: Id, appareil: Id) -> Result<String, Error> {
        let jeton = format!(
            "{PREFIXE_ACCES}{}",
            URL_SAFE_NO_PAD.encode(rackline_core::vault::random_bytes::<32>()?)
        );
        let maintenant = self.maintenant();
        let mut a = self.acces.lock().unwrap();
        a.retain(|_, v| v.expire > maintenant);
        a.insert(
            sha256(jeton.as_bytes()),
            Acces {
                compte,
                appareil,
                expire: maintenant + VALIDITE_ACCES,
            },
        );
        Ok(jeton)
    }

    fn oublier_appareil(&self, appareil: Id) {
        self.acces
            .lock()
            .unwrap()
            .retain(|_, v| v.appareil != appareil);
    }

    fn oublier_compte(&self, compte: Id, sauf: Option<Id>) {
        self.acces
            .lock()
            .unwrap()
            .retain(|_, v| v.compte != compte || Some(v.appareil) == sauf);
    }

    /// Base d'un compte (connexions gardées d'une requête à l'autre).
    async fn base(&self, compte: Id) -> Result<Db, Error> {
        let mut bases = self.bases.lock().await;
        if let Some(db) = bases.get(&compte) {
            return Ok(db.clone());
        }
        let db = self.socle.annuaire.base_du_compte(compte).await?;
        bases.insert(compte, db.clone());
        Ok(db)
    }

    async fn fermer_base(&self, compte: Id) {
        if let Some(db) = self.bases.lock().await.remove(&compte) {
            db.close().await;
        }
    }
}

/// Les routes du serveur.
pub fn router(etat: Arc<Etat>) -> Router {
    let api = Router::new()
        .route("/sante", get(|| async { "ok" }))
        .route("/etat", get(etat_serveur))
        .route("/kdf", post(kdf))
        .route("/premier-compte", post(premier_compte))
        .route("/inscription", post(inscription))
        .route("/connexion", post(connexion))
        .route("/session", post(session))
        .route("/moi", get(moi))
        .route("/donnees", get(donnees))
        .route("/operations", post(operations))
        .route("/appareils", get(appareils))
        .route("/appareils/{id}", delete(revoquer))
        .route("/deconnexion", post(deconnexion))
        .route("/mot-de-passe", post(mot_de_passe))
        .route("/relais/{id}", get(relais))
        .route("/invitations", post(invitations))
        .route("/comptes", get(comptes))
        .route("/comptes/{id}", delete(supprimer_compte))
        .route("/journal", get(journal));
    Router::new()
        .nest("/api/v1", api)
        .fallback(|| async { erreur(StatusCode::NOT_FOUND, "introuvable") })
        .layer(axum::middleware::map_response(entetes))
        .with_state(etat)
}

async fn entetes(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    r
}

// ---------- réponses ----------

fn reponse(status: StatusCode, v: &impl serde::Serialize) -> Response {
    let body = serde_json::to_string(v).unwrap_or_else(|_| "{}".into());
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

fn ok(v: impl serde::Serialize) -> Response {
    reponse(StatusCode::OK, &v)
}

fn erreur(status: StatusCode, message: &str) -> Response {
    reponse(status, &json!({ "erreur": message }))
}

/// Traduit une erreur du cœur ; les erreurs internes ne sortent pas
/// telles quelles (elles vont au journal du service).
fn depuis(e: Error) -> Response {
    match e {
        Error::BadPassword => erreur(
            StatusCode::UNAUTHORIZED,
            "identifiant ou mot de passe incorrect",
        ),
        Error::Invalid(m) if m.starts_with("trop d'essais") => {
            erreur(StatusCode::TOO_MANY_REQUESTS, &m)
        }
        Error::Invalid(m) => erreur(StatusCode::BAD_REQUEST, &m),
        Error::NotFound(m) => erreur(StatusCode::NOT_FOUND, &m),
        autre => {
            crate::serve::log(format!("erreur interne : {autre}"));
            erreur(
                StatusCode::INTERNAL_SERVER_ERROR,
                "erreur interne du serveur",
            )
        }
    }
}

fn corps<T: serde::de::DeserializeOwned>(b: &Bytes) -> Result<T, Response> {
    serde_json::from_slice(b)
        .map_err(|e| erreur(StatusCode::BAD_REQUEST, &format!("requête invalide : {e}")))
}

fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn code_aleatoire() -> Result<String, Error> {
    Ok(URL_SAFE_NO_PAD.encode(rackline_core::vault::random_bytes::<12>()?))
}

// ---------- extracteurs ----------

/// Adresse du client : celle de la connexion, ou `X-Forwarded-For` quand
/// la connexion vient du reverse proxy local.
struct IpClient(IpAddr);

impl<S: Send + Sync> FromRequestParts<S> for IpClient {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let pair = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip())
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
        Ok(Self(ip_client(pair, &parts.headers)))
    }
}

fn ip_client(pair: IpAddr, h: &HeaderMap) -> IpAddr {
    if !pair.is_loopback() {
        return pair;
    }
    h.get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(pair)
}

/// Compte authentifié par `Authorization: Bearer rls_…`.
struct Session {
    compte: Id,
    appareil: Id,
}

impl FromRequestParts<Arc<Etat>> for Session {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, etat: &Arc<Etat>) -> Result<Self, Response> {
        let refus = || erreur(StatusCode::UNAUTHORIZED, "session absente ou expirée");
        let jeton = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or_else(refus)?;
        let a = etat
            .acces
            .lock()
            .unwrap()
            .get(&sha256(jeton.trim().as_bytes()))
            .copied()
            .ok_or_else(refus)?;
        if a.expire <= etat.maintenant() {
            return Err(refus());
        }
        Ok(Self {
            compte: a.compte,
            appareil: a.appareil,
        })
    }
}

/// Session d'un administrateur.
struct Admin(Session);

impl FromRequestParts<Arc<Etat>> for Admin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, etat: &Arc<Etat>) -> Result<Self, Response> {
        let s = Session::from_request_parts(parts, etat).await?;
        match etat.socle.annuaire.compte(s.compte).await {
            Ok(c) if c.admin => Ok(Self(s)),
            Ok(_) => Err(erreur(StatusCode::FORBIDDEN, "réservé à un administrateur")),
            Err(e) => Err(depuis(e)),
        }
    }
}

fn limite(etat: &Etat, ip: IpAddr) -> Result<(), Response> {
    if etat.autoriser(ip) {
        Ok(())
    } else {
        Err(erreur(
            StatusCode::TOO_MANY_REQUESTS,
            "trop de requêtes : réessayez dans une minute",
        ))
    }
}

macro_rules! essai {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}

macro_rules! coeur {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return depuis(e),
        }
    };
}

// ---------- routes libres ----------

async fn etat_serveur(State(etat): State<Arc<Etat>>) -> Response {
    let comptes = coeur!(etat.socle.annuaire.nombre_de_comptes().await);
    ok(json!({
        "version": rackline_core::VERSION,
        "pret": comptes > 0,
    }))
}

#[derive(Deserialize)]
struct DemandeKdf {
    login: String,
}

async fn kdf(State(etat): State<Arc<Etat>>, IpClient(ip): IpClient, b: Bytes) -> Response {
    essai!(limite(&etat, ip));
    let d: DemandeKdf = essai!(corps(&b));
    ok(coeur!(etat.socle.annuaire.kdf_de(&d.login).await))
}

#[derive(Deserialize)]
struct DemandeCompte {
    code: String,
    inscription: Inscription,
}

async fn premier_compte(
    State(etat): State<Arc<Etat>>,
    IpClient(ip): IpClient,
    b: Bytes,
) -> Response {
    essai!(limite(&etat, ip));
    let d: DemandeCompte = essai!(corps(&b));
    {
        let attendu = etat.installation.lock().unwrap();
        let bon = attendu.as_deref().is_some_and(|c| {
            use subtle::ConstantTimeEq;
            bool::from(c.as_bytes().ct_eq(d.code.trim().as_bytes()))
        });
        if !bon {
            return erreur(StatusCode::FORBIDDEN, "code d'installation incorrect");
        }
    }
    let c = coeur!(
        etat.socle
            .annuaire
            .creer_premier_admin(&d.inscription, etat.maintenant())
            .await
    );
    *etat.installation.lock().unwrap() = None;
    crate::serve::log(format!("compte administrateur « {} » créé", c.login));
    ok(c)
}

async fn inscription(State(etat): State<Arc<Etat>>, IpClient(ip): IpClient, b: Bytes) -> Response {
    essai!(limite(&etat, ip));
    let d: DemandeCompte = essai!(corps(&b));
    let c = coeur!(
        etat.socle
            .annuaire
            .inscrire(&d.code, &d.inscription, etat.maintenant())
            .await
    );
    crate::serve::log(format!("compte « {} » créé", c.login));
    ok(c)
}

#[derive(Deserialize)]
struct DemandeConnexion {
    login: String,
    connexion: CleConnexion,
    appareil: String,
}

async fn connexion(State(etat): State<Arc<Etat>>, IpClient(ip): IpClient, b: Bytes) -> Response {
    essai!(limite(&etat, ip));
    let d: DemandeConnexion = essai!(corps(&b));
    let cx = coeur!(
        etat.socle
            .annuaire
            .connecter(&d.login, &d.connexion, &d.appareil, etat.maintenant())
            .await
    );
    let acces = coeur!(etat.nouvel_acces(cx.compte.id, cx.appareil));
    ok(json!({
        "compte": cx.compte,
        "appareil": cx.appareil,
        "jeton": cx.jeton,
        "enveloppe": cx.enveloppe,
        "acces": acces,
        "expire_dans": VALIDITE_ACCES,
    }))
}

#[derive(Deserialize)]
struct DemandeSession {
    jeton: String,
    connexion: CleConnexion,
}

async fn session(State(etat): State<Arc<Etat>>, IpClient(ip): IpClient, b: Bytes) -> Response {
    essai!(limite(&etat, ip));
    let d: DemandeSession = essai!(corps(&b));
    let (compte, appareil, enveloppe) = match etat
        .socle
        .annuaire
        .reprendre(&d.jeton, &d.connexion, etat.maintenant())
        .await
    {
        Ok(v) => v,
        Err(Error::Invalid(m)) if !m.starts_with("trop d'essais") => {
            return erreur(StatusCode::UNAUTHORIZED, &m);
        }
        Err(e) => return depuis(e),
    };
    let acces = coeur!(etat.nouvel_acces(compte.id, appareil));
    ok(json!({
        "compte": compte,
        "appareil": appareil,
        "enveloppe": enveloppe,
        "acces": acces,
        "expire_dans": VALIDITE_ACCES,
    }))
}

// ---------- routes d'un compte ----------

async fn moi(State(etat): State<Arc<Etat>>, s: Session) -> Response {
    let c: Compte = coeur!(etat.socle.annuaire.compte(s.compte).await);
    ok(json!({ "compte": c, "appareil": s.appareil }))
}

async fn donnees(State(etat): State<Arc<Etat>>, s: Session) -> Response {
    let db = coeur!(etat.base(s.compte).await);
    ok(coeur!(Snapshot::take(&db).await))
}

async fn operations(State(etat): State<Arc<Etat>>, s: Session, b: Bytes) -> Response {
    let op: Operation = essai!(corps(&b));
    let db = coeur!(etat.base(s.compte).await);
    ok(json!({ "resultat": coeur!(op.appliquer(&db).await) }))
}

async fn appareils(State(etat): State<Arc<Etat>>, s: Session) -> Response {
    ok(json!({
        "courant": s.appareil,
        "appareils": coeur!(etat.socle.annuaire.appareils(s.compte).await),
    }))
}

async fn revoquer(State(etat): State<Arc<Etat>>, s: Session, UrlPath(id): UrlPath<Id>) -> Response {
    coeur!(
        etat.socle
            .annuaire
            .revoquer(s.compte, id, etat.maintenant())
            .await
    );
    etat.oublier_appareil(id);
    ok(Value::Null)
}

async fn deconnexion(State(etat): State<Arc<Etat>>, s: Session) -> Response {
    coeur!(
        etat.socle
            .annuaire
            .revoquer(s.compte, s.appareil, etat.maintenant())
            .await
    );
    etat.oublier_appareil(s.appareil);
    ok(Value::Null)
}

#[derive(Deserialize)]
struct DemandeMotDePasse {
    ancienne: CleConnexion,
    inscription: Inscription,
}

async fn mot_de_passe(State(etat): State<Arc<Etat>>, s: Session, b: Bytes) -> Response {
    let d: DemandeMotDePasse = essai!(corps(&b));
    coeur!(
        etat.socle
            .annuaire
            .changer_mot_de_passe(
                s.compte,
                &d.ancienne,
                &d.inscription,
                Some(s.appareil),
                etat.maintenant(),
            )
            .await
    );
    etat.oublier_compte(s.compte, Some(s.appareil));
    ok(Value::Null)
}

// ---------- relais ----------

/// Ouvre la connexion TCP vers l'hôte (par le tunnel s'il y mène), puis
/// passe en WebSocket. Seuls les hôtes du compte sont joignables, par leur
/// identifiant : jamais une adresse choisie par le poste. Et seulement
/// s'ils parlent SSH : la bannière `SSH-…` de l'hôte est lue avant tout,
/// ce qui ferme le relais à MariaDB, à un site web ou à tout autre service
/// du réseau.
async fn relais(
    State(etat): State<Arc<Etat>>,
    s: Session,
    UrlPath(id): UrlPath<Id>,
    ws: WebSocketUpgrade,
) -> Response {
    let db = coeur!(etat.base(s.compte).await);
    let hote = coeur!(db.host(id).await);
    essai!(etat.verifier_cible(&hote.address, hote.port).await);
    let (adresse, port) = coeur!(etat.socle.joindre(&hote.address, hote.port).await);
    let tcp = match tokio::time::timeout(
        DELAI_RELAIS,
        tokio::net::TcpStream::connect((adresse.as_str(), port)),
    )
    .await
    {
        Ok(Ok(t)) => t,
        _ => {
            return erreur(
                StatusCode::BAD_GATEWAY,
                "hôte injoignable depuis le serveur",
            );
        }
    };
    let (tcp, banniere) = match tokio::time::timeout(DELAI_RELAIS, banniere_ssh(tcp)).await {
        Ok(Some(v)) => v,
        _ => {
            return erreur(
                StatusCode::FORBIDDEN,
                "relais refusé : l'hôte ne parle pas SSH",
            );
        }
    };
    let _ = etat
        .socle
        .annuaire
        .noter(Some(s.compte), "relais", &hote.name, etat.maintenant())
        .await;
    ws.on_upgrade(move |socket| pont(socket, tcp, banniere))
}

/// Lit ce que l'hôte envoie en premier, jusqu'à la fin de la bannière SSH
/// (`SSH-2.0-…\r\n`, 255 octets au plus). Rien si ce n'est pas du SSH.
async fn banniere_ssh(mut tcp: tokio::net::TcpStream) -> Option<(tokio::net::TcpStream, Vec<u8>)> {
    use tokio::io::AsyncReadExt;
    let mut lu = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        let n = tcp.read(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        lu.extend_from_slice(&buf[..n]);
        // RFC 4253 : des lignes peuvent précéder la bannière ; on s'en
        // tient à la première ligne, qui doit être la bannière.
        if !b"SSH-".starts_with(&lu[..lu.len().min(4)]) {
            return None;
        }
        if lu.contains(&b'\n') {
            return Some((tcp, lu));
        }
        if lu.len() > 255 {
            return None;
        }
    }
}

/// Recopie les octets entre la WebSocket du poste et l'hôte ; `debut`
/// (la bannière déjà lue) part en premier.
async fn pont(ws: WebSocket, tcp: tokio::net::TcpStream, debut: Vec<u8>) {
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut ws_tx, mut ws_rx) = ws.split();
    let (mut lire, mut ecrire) = tcp.into_split();
    let montant = async {
        if ws_tx.send(Message::Binary(debut.into())).await.is_err() {
            return;
        }
        let mut buf = vec![0u8; MORCEAU];
        while let Ok(n) = lire.read(&mut buf).await {
            if n == 0
                || ws_tx
                    .send(Message::Binary(buf[..n].to_vec().into()))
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

// ---------- administration ----------

#[derive(Deserialize)]
struct DemandeInvitation {
    heures: i64,
}

async fn invitations(State(etat): State<Arc<Etat>>, Admin(s): Admin, b: Bytes) -> Response {
    let d: DemandeInvitation = essai!(corps(&b));
    let code = coeur!(
        etat.socle
            .annuaire
            .creer_invitation(s.compte, d.heures, etat.maintenant())
            .await
    );
    ok(json!({ "code": code, "expire_le": etat.maintenant() + d.heures * 3600 }))
}

async fn comptes(State(etat): State<Arc<Etat>>, _: Admin) -> Response {
    ok(coeur!(etat.socle.annuaire.comptes().await))
}

async fn supprimer_compte(
    State(etat): State<Arc<Etat>>,
    Admin(s): Admin,
    UrlPath(id): UrlPath<Id>,
) -> Response {
    etat.fermer_base(id).await;
    coeur!(
        etat.socle
            .annuaire
            .supprimer_compte(s.compte, id, etat.maintenant())
            .await
    );
    etat.oublier_compte(id, None);
    ok(Value::Null)
}

async fn journal(State(etat): State<Arc<Etat>>, _: Admin) -> Response {
    ok(coeur!(etat.socle.annuaire.journal(200).await))
}

// ---------- lancement ----------

/// Sert l'API jusqu'à `stop`.
pub async fn servir(
    etat: Arc<Etat>,
    listener: tokio::net::TcpListener,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let local = listener.local_addr()?;
    crate::serve::log(format!(
        "serveur RackLine : http://{local}/api/v1 (tunnel {})",
        if etat.socle.tunnel_actif() {
            "monté"
        } else {
            "désactivé"
        }
    ));
    if let Some(code) = etat.code_installation() {
        crate::serve::log(format!(
            "aucun compte : code d'installation {code} (à saisir dans RackLine pour créer le compte administrateur)"
        ));
    }
    axum::serve(
        listener,
        router(etat).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(stop)
    .await?;
    crate::serve::log("arrêt du serveur RackLine");
    Ok(())
}

#[cfg(test)]
mod tests;
