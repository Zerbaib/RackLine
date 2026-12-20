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
