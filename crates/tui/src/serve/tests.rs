use std::path::{Path, PathBuf};

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use rackline_core::statut::moteur::{Live, Service, State, Transition};
use rackline_core::statut::sonde::Check;
use rackline_core::statut::{NewProbe, ProbeKind, Settings, rapport};
use rackline_core::testing;
use tower::ServiceExt;

use super::service::{self, Plan, System};
use super::*;

async fn get(app: &Router, uri: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    let r = app
        .clone()
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (status, headers) = (r.status(), r.headers().clone());
    let body = to_bytes(r.into_body(), usize::MAX).await.unwrap();
    (status, headers, String::from_utf8(body.to_vec()).unwrap())
}

fn sample_report() -> rapport::Report {
    let services = vec![Service {
        key: "h1".into(),
        name: "Proxmox 1".into(),
        group: "Infrastructure".into(),
        label: "proxmox".into(),
        check: Check::Tcp {
            host: "127.0.0.1".into(),
            port: 1,
            timeout: Duration::from_secs(1),
        },
    }];
    let mut live = std::collections::HashMap::new();
    live.insert(
        "h1".to_string(),
        Live {
            state: State::EnLigne,
            latency_ms: Some(2),
            ..Default::default()
        },
    );
    rapport::build(&Settings::default(), &services, &live, &[], &[], 1_000_000)
}

#[tokio::test]
async fn routes() {
    let shared: Shared = Arc::new(RwLock::new(None));
    let app = router(shared.clone());

    let (s, h, body) = get(&app, "/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(h["content-type"].to_str().unwrap().starts_with("text/html"));
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("script-src 'self'")
    );
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert!(body.contains("/statut.js"));
    let (s, h, _) = get(&app, "/statut.js").await;
    assert_eq!(s, StatusCode::OK);
    assert!(h["content-type"].to_str().unwrap().contains("javascript"));
    let (_, h, body) = get(&app, "/logo.svg").await;
    assert_eq!(h["content-type"], "image/svg+xml");
    assert!(body.starts_with("<svg"));
    assert_eq!(get(&app, "/sante").await.2, "ok");
    assert_eq!(get(&app, "/admin").await.0, StatusCode::NOT_FOUND);

    // Avant le premier relevé.
    for uri in [
        "/api/statut.json",
        "/api/services/h1",
        "/api/incidents.json",
    ] {
        let (s, _, body) = get(&app, uri).await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{uri}");
        assert!(body.contains("premier relevé"));
    }

    *shared.write().await = Some(sample_report());
    let (s, h, body) = get(&app, "/api/statut.json").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(h["access-control-allow-origin"], "*");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["global"]["etat"], "operationnel");
    assert_eq!(v["groupes"][0]["services"][0]["latence_ms"], 2);

    for uri in ["/api/services/h1", "/api/services/h1.json"] {
        let (s, _, body) = get(&app, uri).await;
        assert_eq!(s, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["nom"], "Proxmox 1");
    }
    let (s, _, body) = get(&app, "/api/services/h9").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(body.contains("service inconnu"));
    let (s, _, body) = get(&app, "/api/incidents.json").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body, "[]");
}

#[test]
fn passwords() {
    let dir = testing::temp_dir("serve-mdp");
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("mdp");
    std::fs::write(&f, "secret\n").unwrap();
    assert_eq!(&*password_from(Some(&f), None).unwrap().unwrap(), "secret");
    assert!(password_from(None, None).unwrap().is_none());
    assert!(
        password_from(None, Some(dir.join("vide")))
            .unwrap()
            .is_none()
    );
    std::fs::write(dir.join(CREDENTIAL), "cred\r\n").unwrap();
    assert_eq!(
        &*password_from(None, Some(dir.clone())).unwrap().unwrap(),
        "cred"
    );
    std::fs::write(&f, "\n").unwrap();
    assert!(password_from(Some(&f), None).is_err());
    assert!(password_from(Some(&dir.join("absent")), None).is_err());
}

#[test]
fn transitions_text() {
    assert_eq!(
        describe(
            "Proxmox 2",
            &Transition::Down {
                since: 0,
                reason: "délai dépassé".into()
            }
        ),
        "▼ Proxmox 2 hors ligne : délai dépassé"
    );
    assert_eq!(describe("Site", &Transition::Up), "▲ Site de retour");
}

/// Faux système : journalise les commandes, racine dans un dossier
/// temporaire.
struct Fake {
    root: PathBuf,
    calls: Vec<String>,
    uid: &'static str,
    fail: Option<&'static str>,
}

impl System for Fake {
    fn run(
        &mut self,
        program: &str,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> anyhow::Result<String> {
        self.calls.push(format!(
            "{program} {}{}",
            args.join(" "),
            if input.is_some() { " <" } else { "" }
        ));
        if self.fail == Some(program) {
            anyhow::bail!("{program} absent");
        }
        Ok(match program {
            "id" => format!("{}\n", self.uid),
            "getent" => "hugo:x:1000:1000:Hugo:/home/hugo:/bin/bash\n".into(),
            _ => String::new(),
        })
    }

    fn root(&self) -> PathBuf {
        self.root.clone()
    }
}

fn fake(tag: &str) -> Fake {
    Fake {
        root: testing::temp_dir(tag),
        calls: Vec::new(),
        uid: "0",
        fail: None,
    }
}

// Chemins systemd : Linux seulement (l’installation refuse ailleurs).
#[cfg(unix)]
#[test]
fn systemd_unit() {
    let plan = Plan {
        kind: service::Kind::Statut,
        user: "hugo".into(),
        exe: "/usr/bin/rl".into(),
        config: "/home/hugo/.config/rackline/config.toml".into(),
        listen: "127.0.0.1:8484".into(),
        encrypted: true,
    };
    let u = plan.unit();
    assert!(u.contains("User=hugo\n"));
    assert!(u.contains(
        "ExecStart=/usr/bin/rl status --serve --ecoute 127.0.0.1:8484 --config /home/hugo/.config/rackline/config.toml\n"
    ));
    assert!(u.contains(
        "LoadCredentialEncrypted=rackline-maitre:/etc/credstore.encrypted/rackline-maitre\n"
    ));
    assert!(u.contains("ReadWritePaths=/home/hugo/.config/rackline\n"));
    let plain = Plan {
        encrypted: false,
        ..plan
    };
    assert!(
        plain
            .unit()
            .contains("LoadCredential=rackline-maitre:/etc/credstore/rackline-maitre\n")
    );
    assert_eq!(
        service::home_from_passwd("hugo:x:1000:1000::/home/hugo:/bin/bash"),
        Some(PathBuf::from("/home/hugo"))
    );
    assert_eq!(service::home_from_passwd("hugo:x:1000"), None);
    assert_eq!(service::home_from_passwd("a:x:1:1:::"), None);
}

// Chemins systemd : Linux seulement (l’installation refuse ailleurs).
#[cfg(unix)]
#[test]
fn target_user_checks() {
    let mut f = fake("svc-user");
    let (u, c) = service::target_user(&mut f, Some("hugo".into()), None).unwrap();
    assert_eq!(u, "hugo");
    assert_eq!(c, Path::new("/home/hugo/.config/rackline/config.toml"));
    let abs = Path::new("/srv/rl/config.toml");
    assert_eq!(
        service::target_user(&mut f, Some("hugo".into()), Some(abs))
            .unwrap()
            .1,
        abs
    );
    assert!(
        service::target_user(&mut f, Some("hugo".into()), Some(Path::new("rel.toml"))).is_err()
    );
    assert!(service::target_user(&mut f, Some("root".into()), None).is_err());
    assert!(service::target_user(&mut f, None, None).is_err());
    f.uid = "1000";
    let e = service::target_user(&mut f, Some("hugo".into()), None).unwrap_err();
    assert!(e.to_string().contains("sudo"));
}

#[test]
fn install_service() {
    let mut f = fake("svc-install");
    let plan = Plan {
        kind: service::Kind::Statut,
        user: "hugo".into(),
        exe: "/usr/bin/rl".into(),
        config: "/home/hugo/.config/rackline/config.toml".into(),
        listen: "127.0.0.1:8484".into(),
        encrypted: true,
    };
    assert!(service::has_systemd_creds(&mut f));
    let done = service::install(&mut f, &plan, "secret").unwrap();
    assert_eq!(done.len(), 3);
    assert!(f.calls.iter().any(
        |c| c.starts_with("systemd-creds encrypt --name=rackline-maitre - ") && c.ends_with(" <")
    ));
    assert!(f.calls.contains(&"systemctl daemon-reload".to_string()));
    assert!(
        f.calls
            .contains(&"systemctl enable --now rackline-status.service".to_string())
    );
    let unit = f.root.join("etc/systemd/system").join(service::UNIT);
    assert!(std::fs::read_to_string(unit).unwrap().contains("User=hugo"));

    // Sans systemd-creds : fichier lisible par root seul.
    let mut f = fake("svc-install-plain");
    f.fail = Some("systemd-creds");
    assert!(!service::has_systemd_creds(&mut f));
    let plain = Plan {
        encrypted: false,
        ..plan.clone()
    };
    service::install(&mut f, &plain, "secret").unwrap();
    let cred = plain.credential_path(&f.root);
    assert_eq!(std::fs::read_to_string(&cred).unwrap(), "secret");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&cred).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // systemctl en échec : erreur remontée.
    let mut f = fake("svc-install-fail");
    f.fail = Some("systemctl");
    assert!(service::install(&mut f, &plan, "secret").is_err());
}

#[cfg(unix)]
#[test]
fn real_system() {
    let mut s = service::RealSystem;
    assert_eq!(s.root(), PathBuf::from("/"));
    assert_eq!(s.run("cat", &[], Some(b"abc")).unwrap(), "abc");
    assert!(s.run("false", &[], None).is_err());
    assert!(s.run("rackline-commande-absente", &[], None).is_err());
}

#[test]
fn password_check() {
    let dir = testing::temp_dir("svc-check");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    assert!(service::check_password(&path, "x").is_err(), "absente");
    let mut c = rackline_core::config::Config::default();
    c.save(&path).unwrap();
    assert!(
        service::check_password(&path, "x").is_err(),
        "pas de coffre"
    );
    c.unlock_local_with(
        b"maitre",
        rackline_core::vault::KdfParams::insecure_for_tests(),
    )
    .unwrap();
    c.save(&path).unwrap();
    assert!(service::check_password(&path, "maitre").is_ok());
    assert!(service::check_password(&path, "faux").is_err());
}

/// GET brut sur le vrai serveur.
async fn http_get(port: u16, path: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    s.write_all(
        format!("GET {path} HTTP/1.1\r\nHost: status.zerbaib.fr\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
    .await
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    out
}

#[tokio::test]
async fn serve_end_to_end() {
    let dir = testing::temp_dir("serve-e2e");
    let Some(path) = testing::test_config(&dir, "maitre").await else {
        return;
    };
    let ws = Workspace::open(&path, "maitre").await.unwrap();
    let up = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_port = up.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = up.accept().await {
            drop(s);
        }
    });
    ws.db
        .save_status_settings(&Settings {
            title: "Statut zerbaib.fr".into(),
            interval_s: 10,
            ..Settings::default()
        })
        .await
        .unwrap();
    ws.db
        .create_probe(&NewProbe {
            name: "SMTP".into(),
            public_group: "Sites web".into(),
            kind: ProbeKind::Tcp,
            target: format!("127.0.0.1:{up_port}"),
            timeout_s: 2,
            ..Default::default()
        })
        .await
        .unwrap();
    let db = ws.db.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(serve(ws, listener, async move {
        let _ = rx.await;
    }));
    let mut body = String::new();
    for _ in 0..50 {
        body = http_get(port, "/api/statut.json").await;
        if body.starts_with("HTTP/1.1 200") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(body.starts_with("HTTP/1.1 200"), "{body}");
    assert!(body.contains("\"titre\":\"Statut zerbaib.fr\""));
    assert!(body.contains("\"nom\":\"SMTP\""));
    assert!(body.contains("\"etat\":\"en_ligne\""));
    tx.send(()).unwrap();
    task.await.unwrap().unwrap();
    db.close().await;
}

#[tokio::test]
async fn tick_survives_database_loss() {
    let dir = testing::temp_dir("serve-tick");
    let Some(path) = testing::test_config(&dir, "maitre").await else {
        return;
    };
    let ws = Workspace::open(&path, "maitre").await.unwrap();
    let shared: Shared = Arc::new(RwLock::new(None));
    let mut engine = Engine::new();
    let mut first = true;
    tick(&mut engine, &ws, &shared, &mut first).await;
    assert!(!first);
    assert!(shared.read().await.is_some());
    // Base fermée : chaque étape journalise l'erreur, le rapport reste.
    ws.db.close().await;
    let mut first = true;
    tick(&mut engine, &ws, &shared, &mut first).await;
    assert!(first, "reprise retentée au tour suivant");
    assert!(shared.read().await.is_some());

    // Le serveur démarre même sans base.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    serve(ws, listener, async {}).await.unwrap();
}

#[test]
fn unite_du_serveur() {
    let plan = Plan {
        kind: service::Kind::Serveur,
        user: "hugo".into(),
        exe: "/usr/bin/rl".into(),
        config: "/home/hugo/.config/rackline/config.toml".into(),
        listen: "127.0.0.1:8485".into(),
        encrypted: true,
    };
    let u = plan.unit();
    assert!(u.contains("Description=RackLine : serveur avec comptes\n"));
    assert!(u.contains("ExecStart=/usr/bin/rl serveur --ecoute 127.0.0.1:8485 --config"));
    assert!(u.starts_with("# Créé par « rl serveur --installer-service »."));
    assert_eq!(service::Kind::Serveur.unit(), "rackline-serveur.service");
    assert_eq!(service::Kind::Statut.unit(), "rackline-status.service");
}
