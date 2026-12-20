use std::sync::atomic::{AtomicI64, Ordering};

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request};
use rackline_core::compte::{ClesPoste, Kdf};
use rackline_core::model::{HostKind, NewHost};
use rackline_core::testing;
use rackline_core::vault::{KdfParams, MasterKey};
use tower::ServiceExt;

use super::*;

const T0: i64 = 1_800_000_000;

struct Banc {
    app: Router,
    etat: Arc<Etat>,
    temps: Arc<AtomicI64>,
}

impl Banc {
    async fn nouveau() -> Option<Self> {
        let annuaire = testing::test_annuaire().await?;
        let temps = Arc::new(AtomicI64::new(T0));
        let t = temps.clone();
        let etat = Etat::nouveau(
            Socle::avec_annuaire(annuaire),
            Arc::new(move || t.load(Ordering::SeqCst)),
        )
        .await
        .unwrap();
        Some(Self {
            app: router(etat.clone()),
            etat,
            temps,
        })
    }

    fn avancer(&self, s: i64) {
        self.temps.fetch_add(s, Ordering::SeqCst);
    }

    async fn appel(
        &self,
        methode: Method,
        uri: &str,
        acces: Option<&str>,
        ip: Option<&str>,
        corps: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut r = Request::builder().method(methode).uri(uri);
        if let Some(a) = acces {
            r = r.header(header::AUTHORIZATION, format!("Bearer {a}"));
        }
        if let Some(ip) = ip {
            r = r.header("x-forwarded-for", ip);
        }
        let body = corps.map(|c| Body::from(c.to_string())).unwrap_or_default();
        let rep = self
            .app
            .clone()
            .oneshot(r.body(body).unwrap())
            .await
            .unwrap();
        let status = rep.status();
        assert_eq!(rep.headers()[header::CACHE_CONTROL], "no-store");
        let b = to_bytes(rep.into_body(), usize::MAX).await.unwrap();
        let v =
            serde_json::from_slice(&b).unwrap_or(Value::String(String::from_utf8_lossy(&b).into()));
        (status, v)
    }

    async fn post(&self, uri: &str, acces: Option<&str>, corps: Value) -> (StatusCode, Value) {
        self.appel(Method::POST, uri, acces, None, Some(corps))
            .await
    }

    async fn get(&self, uri: &str, acces: Option<&str>) -> (StatusCode, Value) {
        self.appel(Method::GET, uri, acces, None, None).await
    }

    /// Ce que fait le poste pour se connecter.
    async fn connecter(
        &self,
        login: &str,
        mdp: &str,
        appareil: &str,
    ) -> (StatusCode, Value, ClesPoste) {
        let (s, kdf) = self
            .post("/api/v1/kdf", None, json!({ "login": login }))
            .await;
        assert_eq!(s, StatusCode::OK);
        let kdf: Kdf = serde_json::from_value(kdf).unwrap();
        let cles = ClesPoste::deriver(mdp.as_bytes(), &kdf).unwrap();
        let (s, v) = self
            .post(
                "/api/v1/connexion",
                None,
                json!({ "login": login, "connexion": cles.connexion, "appareil": appareil }),
            )
            .await;
        (s, v, cles)
    }

    async fn premier_admin(&self) -> (MasterKey, String) {
        let (ins, cle) =
            Inscription::nouvelle("hugo", "mot-de-passe-long", KdfParams::insecure_for_tests())
                .unwrap();
        let code = self.etat.code_installation().unwrap();
        let (s, v) = self
            .post(
                "/api/v1/premier-compte",
                None,
                json!({ "code": code, "inscription": ins }),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let (s, v, _) = self.connecter("hugo", "mot-de-passe-long", "pc").await;
        assert_eq!(s, StatusCode::OK, "{v}");
        (cle, v["acces"].as_str().unwrap().to_owned())
    }
}

fn inscription(login: &str) -> Inscription {
    Inscription::nouvelle(login, "mot-de-passe-ami", KdfParams::insecure_for_tests())
        .unwrap()
        .0
}

#[tokio::test]
async fn installation_et_connexion() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let (s, v) = b.get("/api/v1/sante", None).await;
    assert_eq!((s, v), (StatusCode::OK, Value::String("ok".into())));
    let (_, v) = b.get("/api/v1/etat", None).await;
    assert_eq!(v["pret"], false);
    assert_eq!(v["version"], rackline_core::VERSION);

    // Mauvais code d'installation.
    let (s, _) = b
        .post(
            "/api/v1/premier-compte",
            None,
            json!({ "code": "faux", "inscription": inscription("x-y") }),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Corps illisible.
    let (s, v) = b
        .post("/api/v1/premier-compte", None, json!({ "code": 1 }))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["erreur"].as_str().unwrap().contains("requête invalide"));

    let (cle, acces) = b.premier_admin().await;
    // Le code ne sert qu'une fois.
    assert!(b.etat.code_installation().is_none());
    let (s, _) = b
        .post(
            "/api/v1/premier-compte",
            None,
            json!({ "code": "x", "inscription": inscription("autre") }),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (_, v) = b.get("/api/v1/etat", None).await;
    assert_eq!(v["pret"], true);

    let (s, v) = b.get("/api/v1/moi", Some(&acces)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["compte"]["login"], "hugo");
    assert_eq!(v["compte"]["admin"], true);

    // Mauvais mot de passe.
    let (s, v, _) = b.connecter("hugo", "pas-le-bon-mot", "pc").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(v["erreur"], "identifiant ou mot de passe incorrect");

    // L'enveloppe s'ouvre avec le mot de passe : même clé de compte.
    let (s, v, cles) = b.connecter("hugo", "mot-de-passe-long", "portable").await;
    assert_eq!(s, StatusCode::OK);
    let env: rackline_core::vault::Sealed = serde_json::from_value(v["enveloppe"].clone()).unwrap();
    assert_eq!(
        cles.ouvrir(&env).unwrap().expose_for_tests(),
        cle.expose_for_tests()
    );
    assert_eq!(v["expire_dans"], VALIDITE_ACCES);
    let jeton = v["jeton"].as_str().unwrap().to_owned();

    // Jeton d'appareil -> nouveau jeton d'accès.
    let (s, v) = b
        .post(
            "/api/v1/session",
            None,
            json!({ "jeton": jeton, "connexion": cles.connexion }),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["compte"]["login"], "hugo");
    assert!(v["acces"].as_str().unwrap().starts_with("rls_"));
    let (s, _) = b
        .post(
            "/api/v1/session",
            None,
            json!({ "jeton": "rla_faux", "connexion": cles.connexion }),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // Jeton seul : la clé de connexion est exigée.
    let (s, _) = b
        .post("/api/v1/session", None, json!({ "jeton": jeton }))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn acces_refuses_et_expiration() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let (_, acces) = b.premier_admin().await;
    for a in [None, Some("rls_faux")] {
        let (s, v) = b.get("/api/v1/moi", a).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert_eq!(v["erreur"], "session absente ou expirée");
    }
    b.avancer(VALIDITE_ACCES);
    let (s, _) = b.get("/api/v1/moi", Some(&acces)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // Route inconnue.
    let (s, v) = b.get("/api/v1/rien", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(v["erreur"], "introuvable");
}

#[tokio::test]
async fn donnees_et_operations() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let (cle, acces) = b.premier_admin().await;
    let a = Some(acces.as_str());
    let hote = NewHost {
        name: "web1".into(),
        address: "10.0.0.5".into(),
        port: 22,
        kind: HostKind::Linux,
        ..Default::default()
    };
    let (s, v) = b
        .post(
            "/api/v1/operations",
            a,
            json!({ "op": "creer_hote", "hote": hote }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["resultat"]["name"], "web1");
    let secret = cle
        .seal_str("motdepasse", rackline_core::db::AAD_CREDENTIAL)
        .unwrap();
    let (s, v) = b
        .post(
            "/api/v1/operations",
            a,
            json!({ "op": "creer_identifiant", "nom": "root", "utilisateur": "root", "secret": secret }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let (s, v) = b.get("/api/v1/donnees", a).await;
    assert_eq!(s, StatusCode::OK);
    let snap: Snapshot = serde_json::from_value(v).unwrap();
    assert_eq!(snap.hosts.len(), 1);
    // Le secret repart chiffré ; seul le poste sait le lire.
    assert_eq!(&*snap.credentials[0].secret(&cle).unwrap(), "motdepasse");

    // Erreurs : opération inconnue, élément absent.
    let (s, _) = b
        .post("/api/v1/operations", a, json!({ "op": "rien" }))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = b
        .post(
            "/api/v1/operations",
            a,
            json!({ "op": "modifier_hote", "id": 999, "hote": hote }),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = b
        .post(
            "/api/v1/operations",
            None,
            json!({ "op": "supprimer_hote", "id": 1 }),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn comptes_separes() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let (_, admin) = b.premier_admin().await;
    let (s, v) = b
        .post("/api/v1/invitations", Some(&admin), json!({ "heures": 2 }))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["expire_le"], T0 + 7200);
    let code = v["code"].as_str().unwrap().to_owned();
    let (s, v) = b
        .post(
            "/api/v1/inscription",
            None,
            json!({ "code": code, "inscription": inscription("ami") }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = b
        .post(
            "/api/v1/inscription",
            None,
            json!({ "code": code, "inscription": inscription("ami2") }),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v, _) = b.connecter("ami", "mot-de-passe-ami", "pc").await;
    assert_eq!(s, StatusCode::OK);
    let ami = v["acces"].as_str().unwrap().to_owned();
    let ami_id = v["compte"]["id"].as_i64().unwrap();

    // L'hôte de l'administrateur n'apparaît pas chez l'ami.
    let hote = NewHost {
        name: "secret".into(),
        address: "10.0.0.9".into(),
        port: 22,
        ..Default::default()
    };
    b.post(
        "/api/v1/operations",
        Some(&admin),
        json!({ "op": "creer_hote", "hote": hote }),
    )
    .await;
    let (_, v) = b.get("/api/v1/donnees", Some(&ami)).await;
    assert_eq!(v["hosts"], json!([]));

    // Réservé aux administrateurs.
    for (m, uri) in [
        (Method::GET, "/api/v1/comptes"),
        (Method::GET, "/api/v1/journal"),
    ] {
        let (s, _) = b.appel(m, uri, Some(&ami), None, None).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
    }
    let (s, _) = b
        .post("/api/v1/invitations", Some(&ami), json!({ "heures": 2 }))
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = b
        .post("/api/v1/invitations", Some(&admin), json!({ "heures": 0 }))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, v) = b.get("/api/v1/comptes", Some(&admin)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 2);
    let (s, v) = b.get("/api/v1/journal", Some(&admin)).await;
    assert_eq!(s, StatusCode::OK);
    assert!(!v.as_array().unwrap().is_empty());

    // Suppression : la base et les sessions de l'ami disparaissent.
    let (s, _) = b
        .appel(
            Method::DELETE,
            &format!("/api/v1/comptes/{ami_id}"),
            Some(&admin),
            None,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = b.get("/api/v1/moi", Some(&ami)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = b
        .appel(
            Method::DELETE,
            &format!("/api/v1/comptes/{ami_id}"),
            Some(&admin),
            None,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn appareils_et_deconnexion() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let (_, pc) = b.premier_admin().await;
    let (_, v, cles) = b.connecter("hugo", "mot-de-passe-long", "portable").await;
    let portable = v["acces"].as_str().unwrap().to_owned();
    let portable_id = v["appareil"].as_i64().unwrap();
    let jeton_portable = v["jeton"].as_str().unwrap().to_owned();

    let (s, v) = b.get("/api/v1/appareils", Some(&pc)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["appareils"].as_array().unwrap().len(), 2);
    assert_ne!(v["courant"], portable_id);

    // Le PC révoque le portable : son accès et son jeton tombent.
    let (s, _) = b
        .appel(
            Method::DELETE,
            &format!("/api/v1/appareils/{portable_id}"),
            Some(&pc),
            None,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = b.get("/api/v1/moi", Some(&portable)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = b
        .post(
            "/api/v1/session",
            None,
            json!({ "jeton": jeton_portable, "connexion": cles.connexion }),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = b
        .appel(
            Method::DELETE,
            "/api/v1/appareils/9999",
            Some(&pc),
            None,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // Déconnexion du PC lui-même.
    let (s, _) = b.post("/api/v1/deconnexion", Some(&pc), json!(null)).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = b.get("/api/v1/moi", Some(&pc)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn changement_de_mot_de_passe() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let (cle, pc) = b.premier_admin().await;
    let (_, v, anc) = b.connecter("hugo", "mot-de-passe-long", "portable").await;
    let portable = v["acces"].as_str().unwrap().to_owned();
    let neuf = Inscription::avec_cle(
        "hugo",
        "nouveau-mot-de-passe",
        KdfParams::insecure_for_tests(),
        &cle,
    )
    .unwrap();
    let faux = ClesPoste::deriver(
        b"x",
        &Kdf::nouveau(KdfParams::insecure_for_tests()).unwrap(),
    )
    .unwrap();
    let (s, _) = b
        .post(
            "/api/v1/mot-de-passe",
            Some(&pc),
            json!({ "ancienne": faux.connexion, "inscription": neuf }),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = b
        .post(
            "/api/v1/mot-de-passe",
            Some(&pc),
            json!({ "ancienne": anc.connexion, "inscription": neuf }),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    // Le PC reste connecté, le portable est déconnecté.
    assert_eq!(b.get("/api/v1/moi", Some(&pc)).await.0, StatusCode::OK);
    assert_eq!(
        b.get("/api/v1/moi", Some(&portable)).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (s, _, _) = b
        .connecter("hugo", "nouveau-mot-de-passe", "portable")
        .await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn limite_par_adresse() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let corps = json!({ "login": "x" });
    for _ in 0..LIMITE_PAR_MINUTE {
        let (s, _) = b
            .appel(
                Method::POST,
                "/api/v1/kdf",
                None,
                Some("203.0.113.7"),
                Some(corps.clone()),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
    }
    let (s, v) = b
        .appel(
            Method::POST,
            "/api/v1/kdf",
            None,
            Some("10.9.9.9, 203.0.113.7"),
            Some(corps.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert!(v["erreur"].as_str().unwrap().contains("trop de requêtes"));
    // Une autre adresse passe ; la minute suivante aussi.
    let (s, _) = b
        .appel(
            Method::POST,
            "/api/v1/kdf",
            None,
            Some("203.0.113.8"),
            Some(corps.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    b.avancer(60);
    let (s, _) = b
        .appel(
            Method::POST,
            "/api/v1/kdf",
            None,
            Some("203.0.113.7"),
            Some(corps),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn blocage_apres_echecs() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    b.premier_admin().await;
    for _ in 0..rackline_core::serveur::annuaire::ECHECS_AVANT_BLOCAGE {
        b.connecter("hugo", "pas-le-bon-mot", "pc").await;
    }
    let (s, v, _) = b.connecter("hugo", "mot-de-passe-long", "pc").await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert!(v["erreur"].as_str().unwrap().contains("trop d'essais"));
}

#[test]
fn adresse_du_client() {
    let mut h = HeaderMap::new();
    let lo: IpAddr = "127.0.0.1".parse().unwrap();
    let ext: IpAddr = "198.51.100.1".parse().unwrap();
    assert_eq!(ip_client(lo, &h), lo);
    h.insert("x-forwarded-for", "1.1.1.1, 203.0.113.9".parse().unwrap());
    assert_eq!(ip_client(lo, &h), "203.0.113.9".parse::<IpAddr>().unwrap());
    // Un client direct ne peut pas choisir son adresse.
    assert_eq!(ip_client(ext, &h), ext);
    h.insert("x-forwarded-for", "nimporte".parse().unwrap());
    assert_eq!(ip_client(lo, &h), lo);
}

#[test]
fn erreurs_internes_masquees() {
    let r = depuis(Error::Db("mot de passe root dans le message".into()));
    assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn service_reel() {
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let tache = tokio::spawn(servir(b.etat.clone(), listener, async {
        let _ = rx.await;
    }));
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    s.write_all(b"GET /api/v1/sante HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut rep = String::new();
    s.read_to_string(&mut rep).await.unwrap();
    assert!(rep.starts_with("HTTP/1.1 200"), "{rep}");
    assert!(rep.ends_with("ok"));
    tx.send(()).unwrap();
    tache.await.unwrap().unwrap();
}

/// Serveur réel sur un port local, pour le relais (WebSocket).
async fn servir_local(b: &Banc) -> (u16, tokio::sync::oneshot::Sender<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(servir(b.etat.clone(), listener, async {
        let _ = rx.await;
    }));
    (port, tx)
}

#[tokio::test]
async fn relais_ssh_de_bout_en_bout() {
    use rackline_core::serveur::Relais;
    use rackline_core::ssh::{Auth, Target};
    let Some(b) = Banc::nouveau().await else {
        return;
    };
    let (_, acces) = b.premier_admin().await;
    let ssh = testing::ssh_server().await;
    let hote = NewHost {
        name: "srv".into(),
        address: "127.0.0.1".into(),
        port: ssh.port,
        kind: HostKind::Linux,
        ..Default::default()
    };
    let (_, v) = b
        .post(
            "/api/v1/operations",
            Some(&acces),
            json!({ "op": "creer_hote", "hote": hote }),
        )
        .await;
    let id = v["resultat"]["id"].as_i64().unwrap();
    let (port, stop) = servir_local(&b).await;
    let jeton_refus = Arc::new(std::sync::RwLock::new(acces.clone()));
    let refus = Relais::nouveau(&format!("http://127.0.0.1:{port}"), jeton_refus).unwrap();
    // Par défaut, le serveur ne relaie pas vers lui-même.
    let e = refus.ouvrir(id).await.unwrap_err();
    assert!(e.to_string().contains("refusé par le serveur"), "{e}");
    for (adresse, attendu) in [
        ("localhost", true),
        ("0.0.0.0", true),
        ("192.0.2.1", false),
        ("nom.invalide.", false),
    ] {
        assert_eq!(
            b.etat.verifier_cible(adresse, 22).await.is_err(),
            attendu,
            "{adresse}"
        );
    }
    b.etat.autoriser_relais_local();

    let jeton = Arc::new(std::sync::RwLock::new(acces.clone()));
    let r = Arc::new(Relais::nouveau(&format!("http://127.0.0.1:{port}"), jeton.clone()).unwrap());
    let local = r.port(id).await.unwrap();
    let cible = Target {
        address: "127.0.0.1".into(),
        port: local,
        user: testing::SSH_USER.into(),
        auth: vec![Auth::Password(zeroize::Zeroizing::new("secret".into()))],
    };
    let (sortie, cle) = rackline_core::ssh::exec(&cible, &[], "echo par le relais")
        .await
        .unwrap();
    assert_eq!(sortie.trim(), "par le relais");
    assert_eq!(cle, ssh.host_key);
    let (_, j) = b.get("/api/v1/journal", Some(&acces)).await;
    assert!(
        j.as_array()
            .unwrap()
            .iter()
            .any(|e| e["evenement"] == "relais" && e["detail"] == "srv")
    );

    // Hôte inconnu, hôte injoignable, session absente.
    let e = r.ouvrir(9999).await.unwrap_err();
    assert!(e.to_string().contains("hôte inconnu"), "{e}");
    let mort = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mort_port = mort.local_addr().unwrap().port();
    drop(mort);
    let injoignable = NewHost {
        name: "mort".into(),
        address: "127.0.0.1".into(),
        port: mort_port,
        ..Default::default()
    };
    let (_, v) = b
        .post(
            "/api/v1/operations",
            Some(&acces),
            json!({ "op": "creer_hote", "hote": injoignable }),
        )
        .await;
    let mort_id = v["resultat"]["id"].as_i64().unwrap();
    let e = r.ouvrir(mort_id).await.unwrap_err();
    assert!(
        e.to_string().contains("injoignable depuis le serveur"),
        "{e}"
    );
    // Un service qui ne parle pas SSH (ici un écho muet) : refusé.
    let echo = testing::echo_server().await;
    let pas_ssh = NewHost {
        name: "echo".into(),
        address: "127.0.0.1".into(),
        port: echo.port(),
        ..Default::default()
    };
    let (_, v) = b
        .post(
            "/api/v1/operations",
            Some(&acces),
            json!({ "op": "creer_hote", "hote": pas_ssh }),
        )
        .await;
    let echo_id = v["resultat"]["id"].as_i64().unwrap();
    let t0 = std::time::Instant::now();
    let e = r.ouvrir(echo_id).await.unwrap_err();
    assert!(e.to_string().contains("ne parle pas SSH"), "{e}");
    assert!(t0.elapsed() >= DELAI_RELAIS);
    *jeton.write().unwrap() = "rls_faux".into();
    let e = r.ouvrir(id).await.unwrap_err();
    assert!(e.to_string().contains("session expirée"), "{e}");
    stop.send(()).unwrap();
}

#[tokio::test]
async fn banniere() {
    use tokio::io::AsyncWriteExt;
    async fn essai(envoi: &'static [u8], fermer: bool) -> Option<Vec<u8>> {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let a = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            s.write_all(envoi).await.unwrap();
            if !fermer {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        });
        let tcp = tokio::net::TcpStream::connect(a).await.unwrap();
        banniere_ssh(tcp).await.map(|(_, b)| b)
    }
    assert_eq!(
        essai(b"SSH-2.0-ROSSSH\r\n", false).await.unwrap(),
        b"SSH-2.0-ROSSSH\r\n"
    );
    // MariaDB, HTTP, ligne trop longue, fermeture : refusés.
    assert!(essai(b"\x4a\x00\x00\x00\x0a11.4", true).await.is_none());
    assert!(essai(b"HTTP/1.1 400", true).await.is_none());
    assert!(essai(b"SSH-", true).await.is_none());
    let long: &'static [u8] = Box::leak(
        format!("SSH-{}", "x".repeat(300))
            .into_bytes()
            .into_boxed_slice(),
    );
    assert!(essai(long, false).await.is_none());
}

// ---------- le poste en mode serveur (cœur : Workspace, ClientServeur) ----------

mod poste {
    use super::*;
    use rackline_core::Error as E;
    use rackline_core::serveur::client;
    use rackline_core::workspace::Workspace;

    /// Serveur réel avec son compte administrateur ; rend l'URL.
    async fn serveur(b: &Banc) -> (String, tokio::sync::oneshot::Sender<()>) {
        let code = b.etat.code_installation().unwrap();
        let (port, stop) = servir_local(b).await;
        let url = format!("http://127.0.0.1:{port}");
        assert!(!client::etat(&url).await.unwrap().pret);
        client::creer_premier_compte(
            &url,
            &code,
            "hugo",
            "mot-de-passe-long",
            KdfParams::insecure_for_tests(),
        )
        .await
        .unwrap();
        assert!(client::etat(&url).await.unwrap().pret);
        b.etat.autoriser_relais_local();
        (url, stop)
    }

    #[tokio::test]
    async fn premier_lancement_puis_deverrouillage() {
        let Some(b) = Banc::nouveau().await else {
            return;
        };
        let (url, stop) = serveur(&b).await;
        let dir = testing::temp_dir("poste-serveur");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        // Mauvais mot de passe à la première connexion.
        assert!(matches!(
            Workspace::connecter_serveur(&path, &url, "hugo", "pas-le-bon-mot", "portable").await,
            Err(E::BadPassword)
        ));
        let ws = Workspace::connecter_serveur(&path, &url, "Hugo", "mot-de-passe-long", "portable")
            .await
            .unwrap();
        let c = ws.serveur().unwrap();
        assert_eq!(c.compte().login, "hugo");
        assert!(c.compte().admin);
        assert!(format!("{c:?}").contains("hugo"));
        // Le fichier local ne garde ni base ni mot de passe en clair.
        let texte = std::fs::read_to_string(&path).unwrap();
        assert!(texte.contains("[serveur]"));
        assert!(!texte.contains("mot-de-passe-long"));
        assert!(!texte.contains(c.jeton()));

        // Écritures et lectures passent par le serveur.
        let cat = ws.db.create_category(None, "Prod").await.unwrap();
        let cred = ws
            .db
            .create_credential(ws.key(), "admin", testing::SSH_USER, "secret")
            .await
            .unwrap();
        let ssh = testing::ssh_server().await;
        let h = ws
            .db
            .create_host(&NewHost {
                name: "srv".into(),
                address: "127.0.0.1".into(),
                port: ssh.port,
                kind: HostKind::Linux,
                category_id: Some(cat.id),
                credential_id: Some(cred),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(ws.hosts().await.unwrap().len(), 1);
        assert_eq!(ws.tree().await.unwrap().roots.len(), 1);
        // Le secret est chiffré par le poste : le serveur ne l'a jamais vu.
        let brut = b
            .etat
            .base(c.compte().id)
            .await
            .unwrap()
            .credential(cred)
            .await
            .unwrap();
        assert_ne!(brut.secret_enc, b"secret");
        assert_eq!(
            &*ws.credential(cred).await.unwrap().secret(ws.key()).unwrap(),
            "secret"
        );

        // SSH par le relais ; l'empreinte est retenue sur le serveur.
        let (out, _) =
            rackline_core::ssh::exec(&ws.ssh_target(&h).await.unwrap(), &[], "echo relais")
                .await
                .unwrap();
        assert_eq!(out.trim(), "relais");
        let (reach_addr, reach_port) = ws.reach(&h).await.unwrap();
        assert_eq!(reach_addr, "127.0.0.1");
        assert_ne!(reach_port, ssh.port);
        let (shell, cle) = ws.open_shell(&h, 80, 24).await.unwrap();
        assert!(cle.is_some());
        drop(shell);
        assert_eq!(ws.known_hosts(h.id).await.unwrap().len(), 1);
        // La page de statut reste réservée à la base directe.
        assert!(
            ws.db
                .probes()
                .await
                .unwrap_err()
                .to_string()
                .contains("base directe")
        );
        drop(ws);

        // Déverrouillage suivant : mot de passe seul.
        assert!(matches!(
            Workspace::open(&path, "pas-le-bon-mot").await,
            Err(E::BadPassword)
        ));
        let ws = Workspace::open(&path, "mot-de-passe-long").await.unwrap();
        assert!(ws.link_state().is_online());
        assert_eq!(ws.hosts().await.unwrap()[0].name, "srv");
        let appareils = ws.serveur().unwrap().appareils().await.unwrap();
        assert_eq!(
            appareils.len(),
            1,
            "pas de nouvel appareil au déverrouillage"
        );

        // Serveur arrêté : hors ligne sur le cache, écritures refusées.
        stop.send(()).unwrap();
        drop(ws);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let ws = Workspace::open(&path, "mot-de-passe-long").await.unwrap();
        assert!(!ws.link_state().is_online());
        assert_eq!(ws.hosts().await.unwrap()[0].name, "srv");
        assert!(ws.writable().is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn appareil_revoque_puis_reconnecte() {
        let Some(b) = Banc::nouveau().await else {
            return;
        };
        let (url, _stop) = serveur(&b).await;
        let dir = testing::temp_dir("poste-revoque");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let ws = Workspace::connecter_serveur(&path, &url, "hugo", "mot-de-passe-long", "pc")
            .await
            .unwrap();
        let ancien = ws.serveur().unwrap().appareil();
        // Révoqué depuis un autre appareil.
        let autre = rackline_core::serveur::ClientServeur::connecter(
            &url,
            "hugo",
            "mot-de-passe-long",
            "autre",
        )
        .await
        .unwrap();
        autre.client.revoquer(ancien).await.unwrap();
        drop(ws);
        // Au déverrouillage, l'appareil est réenregistré avec le même mot de passe.
        let ws = Workspace::open(&path, "mot-de-passe-long").await.unwrap();
        assert_ne!(ws.serveur().unwrap().appareil(), ancien);
        assert!(ws.link_state().is_online());

        // Déconnexion : l'appareil disparaît, le fichier repart à zéro.
        let courant = ws.serveur().unwrap().appareil();
        ws.deconnecter_serveur().await.unwrap();
        let l = autre.client.appareils().await.unwrap();
        assert!(l.iter().all(|a| a.id != courant));
        let cfg = rackline_core::config::Config::load(&path).unwrap();
        assert!(cfg.serveur.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn mot_de_passe_change_ailleurs() {
        let Some(b) = Banc::nouveau().await else {
            return;
        };
        let (url, _stop) = serveur(&b).await;
        let dir = testing::temp_dir("poste-mdp");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        drop(
            Workspace::connecter_serveur(&path, &url, "hugo", "mot-de-passe-long", "pc")
                .await
                .unwrap(),
        );
        // Changement depuis un autre appareil.
        let mut o = rackline_core::serveur::ClientServeur::connecter(
            &url,
            "hugo",
            "mot-de-passe-long",
            "autre",
        )
        .await
        .unwrap();
        o.client
            .changer_mot_de_passe(
                &o.cle,
                "nouveau-mot-de-passe",
                KdfParams::insecure_for_tests(),
            )
            .await
            .unwrap();
        // L'ancien mot de passe ouvre encore l'enveloppe locale, mais le
        // serveur le refuse.
        assert!(matches!(
            Workspace::open(&path, "mot-de-passe-long").await,
            Err(E::BadPassword)
        ));
        // Le nouveau : l'appareil se réenregistre et garde la même clé.
        let ws = Workspace::open(&path, "nouveau-mot-de-passe")
            .await
            .unwrap();
        assert_eq!(ws.key().expose_for_tests(), o.cle.expose_for_tests());
        // Et le fichier local suit : déverrouillage suivant direct.
        drop(ws);
        Workspace::open(&path, "nouveau-mot-de-passe")
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn client_complet() {
        let Some(b) = Banc::nouveau().await else {
            return;
        };
        let (url, _stop) = serveur(&b).await;
        let o = rackline_core::serveur::ClientServeur::connecter(
            &url,
            "hugo",
            "mot-de-passe-long",
            "pc",
        )
        .await
        .unwrap();
        let c = &o.client;
        assert!(format!("{o:?}").contains("ClientServeur"));
        let code = c.inviter(2).await.unwrap();
        client::inscrire(
            &url,
            &code,
            "ami",
            "mot-de-passe-ami",
            KdfParams::insecure_for_tests(),
        )
        .await
        .unwrap();
        assert!(
            client::inscrire(
                &url,
                &code,
                "ami2",
                "mot-de-passe-ami",
                KdfParams::insecure_for_tests()
            )
            .await
            .is_err()
        );
        let comptes = c.comptes().await.unwrap();
        assert_eq!(comptes.len(), 2);
        assert!(!c.journal().await.unwrap().is_empty());
        let ami = comptes.iter().find(|x| x.login == "ami").unwrap().id;
        c.supprimer_compte(ami).await.unwrap();
        assert!(matches!(c.supprimer_compte(ami).await, Err(E::NotFound(_))));

        // Accès expiré : renouvelé tout seul.
        c.forcer_acces("rls_perime");
        c.ping().await.unwrap();
        // Opération invalide refusée avant l'envoi.
        let long = "x".repeat(300);
        assert!(
            c.operation(&Operation::CreerCategorie {
                parent: None,
                nom: long
            })
            .await
            .is_err()
        );
        // Serveur injoignable.
        assert!(matches!(
            client::etat("http://127.0.0.1:9").await,
            Err(E::Offline(_))
        ));
        assert!(client::etat("http://8.8.8.8").await.is_err());
        // Déconnexion : la session ne se renouvelle plus.
        c.deconnecter().await.unwrap();
        c.forcer_acces("rls_perime");
        assert!(c.ping().await.is_err());
    }

    #[tokio::test]
    async fn base_en_mode_serveur() {
        use rackline_core::base::Base;
        let Some(b) = Banc::nouveau().await else {
            return;
        };
        let (url, _stop) = serveur(&b).await;
        let o = rackline_core::serveur::ClientServeur::connecter(
            &url,
            "hugo",
            "mot-de-passe-long",
            "pc",
        )
        .await
        .unwrap();
        let cle = o.cle;
        let base = Base::Serveur(Arc::new(o.client));
        assert!(base.directe().is_err());
        base.ping().await.unwrap();
        base.migrate().await.unwrap();
        assert!(base.vault_meta().await.unwrap().is_none());

        // Catégories.
        let a = base.create_category(None, "A").await.unwrap();
        let bb = base.create_category(None, "B").await.unwrap();
        base.rename_category(bb.id, "B2").await.unwrap();
        base.move_category(bb.id, Some(a.id)).await.unwrap();
        base.set_category_position(bb.id, 3).await.unwrap();
        base.shift_category(bb.id, -1).await.unwrap();
        let lue = base.category(bb.id).await.unwrap();
        assert_eq!((lue.name.as_str(), lue.parent_id), ("B2", Some(a.id)));
        assert_eq!(base.categories().await.unwrap().len(), 2);

        // Hôtes.
        let h = base
            .create_host(&NewHost {
                name: "web".into(),
                address: "10.0.0.1".into(),
                port: 22,
                ..Default::default()
            })
            .await
            .unwrap();
        let h = base
            .update_host(
                h.id,
                &NewHost {
                    name: "web2".into(),
                    address: "10.0.0.2".into(),
                    port: 22,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        base.move_host(h.id, Some(a.id)).await.unwrap();
        assert_eq!(base.host(h.id).await.unwrap().category_id, Some(a.id));
        assert_eq!(base.host_by_name("WEB2").await.unwrap().id, h.id);
        assert!(matches!(
            base.host_by_name("rien").await,
            Err(rackline_core::Error::NotFound(_))
        ));
        assert_eq!(base.hosts().await.unwrap().len(), 1);

        // Empreintes.
        base.trust_host_key(h.id, "ssh-ed25519", "SHA256:x")
            .await
            .unwrap();
        assert_eq!(base.known_hosts(h.id).await.unwrap().len(), 1);
        assert_eq!(base.all_known_hosts().await.unwrap().len(), 1);
        base.forget_host_keys(h.id).await.unwrap();
        assert!(base.all_known_hosts().await.unwrap().is_empty());

        // Identifiants et clés SSH, chiffrés ici.
        let id = base
            .create_credential(&cle, "root", "root", "pw1")
            .await
            .unwrap();
        base.update_credential_secret(&cle, id, "pw2")
            .await
            .unwrap();
        assert_eq!(
            &*base.credential(id).await.unwrap().secret(&cle).unwrap(),
            "pw2"
        );
        assert_eq!(base.credentials().await.unwrap().len(), 1);
        base.delete_credential(id).await.unwrap();
        let pem = testing::openssh_pem(&testing::ed25519_key());
        let k = base
            .create_ssh_key(&cle, "cle", "ssh-ed25519", "AAAA", &pem)
            .await
            .unwrap();
        assert_eq!(base.ssh_key(k).await.unwrap().name, "cle");
        assert_eq!(base.ssh_key_by_name("CLE").await.unwrap().id, k);
        assert!(base.ssh_key_by_name("rien").await.is_err());
        assert_eq!(base.ssh_keys().await.unwrap().len(), 1);
        base.delete_ssh_key(k).await.unwrap();

        // Réservé à la base directe.
        assert!(base.wg_profiles().await.unwrap().is_empty());
        assert!(base.public_hosts().await.unwrap().is_empty());
        assert!(base.status_settings().await.is_err());
        assert!(
            base.save_status_settings(&Default::default())
                .await
                .is_err()
        );
        assert!(base.set_public_host(h.id, None).await.is_err());
        assert!(base.probe(1).await.is_err());
        assert!(base.delete_probe(1).await.is_err());
        let p = rackline_core::statut::NewProbe::default();
        assert!(base.create_probe(&p).await.is_err());
        assert!(base.update_probe(1, &p).await.is_err());

        base.delete_host(h.id).await.unwrap();
        base.delete_category(bb.id).await.unwrap();
        base.delete_category(a.id).await.unwrap();
        assert!(base.categories().await.unwrap().is_empty());
        base.close().await;
    }
}
