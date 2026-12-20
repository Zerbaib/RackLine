use std::collections::HashMap;
use std::time::Duration;

use super::moteur::{Engine, Live, Service, State, Transition};
use super::rapport::{self, percent};
use super::sonde::{Check, Outcome};
use super::*;
use crate::model::NewHost;
use crate::testing;
use crate::workspace::Workspace;

#[test]
fn settings_bounds() {
    let s = Settings::default();
    assert!(s.validate().is_ok());
    for bad in [
        Settings {
            title: " ".into(),
            ..s.clone()
        },
        Settings {
            interval_s: 5,
            ..s.clone()
        },
        Settings {
            history_days: 0,
            ..s.clone()
        },
        Settings {
            history_days: 400,
            ..s.clone()
        },
        Settings {
            incidents: 101,
            ..s.clone()
        },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
}

#[test]
fn probe_validation_and_labels() {
    let ok = NewProbe {
        name: "Site".into(),
        target: "https://zerbaib.fr".into(),
        ..Default::default()
    };
    assert!(ok.validate().is_ok());
    assert_eq!(ok.label(), "https");
    let cases = [
        NewProbe {
            name: "".into(),
            ..ok.clone()
        },
        NewProbe {
            timeout_s: 0,
            ..ok.clone()
        },
        NewProbe {
            target: "http://zerbaib.fr".into(),
            ..ok.clone()
        },
        NewProbe {
            target: "https://".into(),
            ..ok.clone()
        },
        NewProbe {
            target: "https:///x".into(),
            ..ok.clone()
        },
        NewProbe {
            expect_code: Some(42),
            ..ok.clone()
        },
        NewProbe {
            kind: ProbeKind::Tcp,
            target: "mail.zerbaib.fr".into(),
            ..ok.clone()
        },
        NewProbe {
            kind: ProbeKind::Ping,
            target: "-f host".into(),
            ..ok.clone()
        },
        NewProbe {
            kind: ProbeKind::Ping,
            target: "".into(),
            ..ok.clone()
        },
    ];
    for c in cases {
        assert!(c.validate().is_err(), "{c:?}");
    }
    let tcp = NewProbe {
        kind: ProbeKind::Tcp,
        target: "mail.zerbaib.fr:587".into(),
        ..ok.clone()
    };
    assert!(tcp.validate().is_ok());
    assert_eq!(tcp.label(), "tcp 587");
    let ping = NewProbe {
        kind: ProbeKind::Ping,
        target: "1.1.1.1".into(),
        ..ok.clone()
    };
    assert!(ping.validate().is_ok());
    assert_eq!(ping.label(), "ping");
    let p = Probe {
        id: 7,
        name: "x".into(),
        public_group: String::new(),
        kind: ProbeKind::Tcp,
        target: "bad".into(),
        expect_code: None,
        keyword: String::new(),
        timeout_s: 5,
        position: 0,
    };
    assert_eq!(p.label(), "tcp");
    assert_eq!(p.service(), "s7");
    assert_eq!(host_service(3), "h3");
}

#[test]
fn kinds_and_host_port() {
    for k in ProbeKind::ALL {
        assert_eq!(k.to_string().parse::<ProbeKind>().unwrap(), k);
    }
    assert_eq!(" HTTPS".parse::<ProbeKind>().unwrap(), ProbeKind::Https);
    assert!("ftp".parse::<ProbeKind>().is_err());
    assert_eq!(
        split_host_port("mail.zerbaib.fr:587").unwrap(),
        ("mail.zerbaib.fr".into(), 587)
    );
    assert_eq!(split_host_port("[::1]:22").unwrap(), ("::1".into(), 22));
    for bad in ["x", ":22", "x:0", "x:abc", "[::1]22", "a b:22"] {
        assert!(split_host_port(bad).is_err(), "{bad}");
    }
}

#[test]
fn days() {
    assert_eq!(day_of(0), 0);
    assert_eq!(day_of(DAY - 1), 0);
    assert_eq!(day_of(-1), -1);
    assert_eq!(day_date(0), "1970-01-01");
    assert_eq!(day_date(day_of(1_797_638_400 - 1)), "2026-12-18");
}

fn service(key: &str, name: &str, group: &str) -> Service {
    Service {
        key: key.into(),
        name: name.into(),
        group: group.into(),
        label: "linux".into(),
        check: Check::Tcp {
            host: "127.0.0.1".into(),
            port: 1,
            timeout: Duration::from_millis(100),
        },
    }
}

#[test]
fn engine_transitions() {
    let mut e = Engine::default();
    e.set_services(Settings::default(), vec![service("h1", "A", "G")]);
    assert_eq!(e.apply("absent", &Outcome::up(1), 0), None);
    // Un échec seul ne suffit pas.
    assert_eq!(e.apply("h1", &Outcome::down("délai dépassé"), 100), None);
    assert_eq!(e.live["h1"].state, State::EnAttente);
    assert_eq!(
        e.apply("h1", &Outcome::down("connexion refusée"), 160),
        Some(Transition::Down {
            since: 100,
            reason: "connexion refusée".into()
        })
    );
    assert_eq!(e.live["h1"].since, Some(100));
    assert_eq!(
        e.apply("h1", &Outcome::down("x"), 220),
        None,
        "déjà hors ligne"
    );
    let no_reason = Outcome {
        ok: false,
        latency_ms: None,
        reason: None,
    };
    assert_eq!(e.apply("h1", &no_reason, 230), None);
    assert_eq!(e.apply("h1", &Outcome::up(4), 280), Some(Transition::Up));
    assert_eq!(e.live["h1"].latency_ms, Some(4));
    assert_eq!(e.apply("h1", &Outcome::up(5), 340), None);
    assert_eq!(e.live["h1"].since, Some(280));

    let mut e2 = Engine::new();
    e2.set_services(Settings::default(), vec![service("h2", "B", "")]);
    e2.apply("h2", &no_reason, 0);
    match e2.apply("h2", &no_reason, 1) {
        Some(Transition::Down { reason, .. }) => assert_eq!(reason, "injoignable"),
        other => panic!("{other:?}"),
    }

    // Les services retirés sont oubliés.
    e.set_services(Settings::default(), vec![service("s1", "C", "G")]);
    assert!(!e.live.contains_key("h1"));
    assert!(e.live.contains_key("s1"));
}

#[test]
fn report_building() {
    let now = 100 * DAY + 3600;
    let settings = Settings {
        history_days: 10,
        ..Settings::default()
    };
    let services = vec![
        service("h1", "Proxmox 1", "Infrastructure"),
        service("h2", "Proxmox 2", "Infrastructure"),
        service("s1", "Site", ""),
    ];
    let mut live = HashMap::new();
    live.insert(
        "h1".to_string(),
        Live {
            state: State::EnLigne,
            since: Some(10),
            checked_at: Some(now),
            latency_ms: Some(3),
            ..Default::default()
        },
    );
    live.insert(
        "h2".to_string(),
        Live {
            state: State::HorsLigne,
            reason: Some("délai dépassé".into()),
            latency_ms: Some(9),
            ..Default::default()
        },
    );
    let days = vec![
        DayStat {
            service: "h1".into(),
            day: 100,
            checks: 4,
            ok: 3,
            latency_ms: 30,
        },
        DayStat {
            service: "h1".into(),
            day: 95,
            checks: 10,
            ok: 10,
            latency_ms: 10,
        },
        DayStat {
            service: "h1".into(),
            day: 80,
            checks: 10,
            ok: 0,
            latency_ms: 0,
        },
    ];
    let incidents = vec![
        Incident {
            id: 2,
            service: "h2".into(),
            name: "Proxmox 2".into(),
            started_at: now - 600,
            ended_at: None,
            reason: "délai dépassé".into(),
        },
        Incident {
            id: 1,
            service: "h1".into(),
            name: "Proxmox 1".into(),
            started_at: 95 * DAY,
            ended_at: Some(95 * DAY + 1200),
            reason: "HTTP 502".into(),
        },
    ];
    let r = rapport::build(&settings, &services, &live, &days, &incidents, now);
    assert_eq!(r.global.etat, "degrade");
    assert_eq!(
        (r.global.en_ligne, r.global.hors_ligne, r.global.en_attente),
        (1, 1, 1)
    );
    assert_eq!(r.groupes.len(), 2);
    assert_eq!(r.groupes[1].nom, rapport::DEFAULT_GROUP);
    let h1 = r.service("h1").unwrap();
    assert_eq!(h1.jours.len(), 10);
    assert_eq!(h1.jours[9].date, day_date(100));
    assert_eq!(h1.jours[9].latence_moy_ms, Some(10));
    assert_eq!(h1.jours[4].incidents, 1);
    assert_eq!(h1.jours[0].disponibilite, None);
    assert_eq!(h1.disponibilite.jour, Some(75.0));
    assert_eq!(h1.disponibilite.sept_jours, Some(92.86));
    assert_eq!(h1.disponibilite.periode, Some(92.86));
    assert_eq!(h1.disponibilite.trente_jours, Some(54.17));
    assert_eq!(h1.latence_ms, Some(3));
    let h2 = r.service("h2").unwrap();
    assert_eq!(h2.latence_ms, None, "hors ligne : pas de latence");
    assert_eq!(h2.raison.as_deref(), Some("délai dépassé"));
    assert!(r.service("absent").is_none());
    assert_eq!(r.incidents.len(), 2);
    assert!(r.incidents[0].en_cours);
    assert_eq!(r.incidents[0].duree_s, 600);
    assert_eq!(r.incidents[1].duree_s, 1200);

    // JSON stable : clés françaises, `type`, `7j`.
    let j = serde_json::to_value(&r).unwrap();
    assert_eq!(j["groupes"][0]["services"][0]["type"], "linux");
    assert_eq!(j["groupes"][0]["services"][0]["etat"], "en_ligne");
    assert_eq!(j["groupes"][0]["services"][0]["disponibilite"]["7j"], 92.86);

    // Latence masquée.
    let hidden = Settings {
        show_latency: false,
        ..settings.clone()
    };
    let r = rapport::build(&hidden, &services, &live, &days, &incidents, now);
    assert_eq!(r.service("h1").unwrap().latence_ms, None);
    assert_eq!(r.service("h1").unwrap().jours[9].latence_moy_ms, None);

    // États d'ensemble.
    let only = |state| {
        let mut l = HashMap::new();
        l.insert(
            "h1".to_string(),
            Live {
                state,
                ..Default::default()
            },
        );
        rapport::build(&settings, &services[..1], &l, &[], &[], now)
            .global
            .etat
    };
    assert_eq!(only(State::EnLigne), "operationnel");
    assert_eq!(only(State::HorsLigne), "panne");
    assert_eq!(only(State::EnAttente), "inconnu");
    assert_eq!(
        rapport::build(&settings, &[], &live, &[], &[], now)
            .global
            .etat,
        "inconnu"
    );
    assert_eq!(percent(0, 0), None);
    assert_eq!(percent(1, 3), Some(33.33));
}

#[tokio::test]
async fn engine_with_database() {
    let dir = testing::temp_dir("statut-moteur");
    let Some(path) = testing::test_config(&dir, "maitre").await else {
        return;
    };
    let ws = Workspace::open(&path, "maitre").await.unwrap();
    let db = ws.db.directe().unwrap().clone();

    // Un faux serveur SSH (bannière) et un port fermé.
    let up = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_port = up.local_addr().unwrap().port();
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        while let Ok((mut s, _)) = up.accept().await {
            let _ = s.write_all(b"SSH-2.0-test\r\n").await;
        }
    });
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    drop(closed);

    let mk = |name: &str, port| NewHost {
        name: name.into(),
        address: "127.0.0.1".into(),
        port,
        ..Default::default()
    };
    let a = db.create_host(&mk("pve1", up_port)).await.unwrap();
    let b = db.create_host(&mk("pve2", closed_port)).await.unwrap();
    let c = db.create_host(&mk("privé", up_port)).await.unwrap();
    db.set_public_host(a.id, Some(("Proxmox 1", "Infrastructure")))
        .await
        .unwrap();
    db.set_public_host(b.id, Some(("Proxmox 2", "Infrastructure")))
        .await
        .unwrap();
    let _ = c;
    let base = NewProbe {
        name: "SMTP".into(),
        public_group: "Sites web".into(),
        kind: ProbeKind::Tcp,
        target: format!("127.0.0.1:{up_port}"),
        timeout_s: 2,
        ..Default::default()
    };
    let tcp = db.create_probe(&base).await.unwrap();
    db.create_probe(&NewProbe {
        name: "Site".into(),
        kind: ProbeKind::Http,
        target: format!("http://127.0.0.1:{closed_port}/"),
        ..base.clone()
    })
    .await
    .unwrap();
    db.create_probe(&NewProbe {
        name: "Ping".into(),
        kind: ProbeKind::Ping,
        target: "127.0.0.1".into(),
        ..base.clone()
    })
    .await
    .unwrap();
    // Cible devenue invalide en base : la sonde est ignorée.
    let broken = db
        .create_probe(&NewProbe {
            name: "Cassée".into(),
            ..base.clone()
        })
        .await
        .unwrap();
    sqlx::query("UPDATE status_probes SET target = 'invalide' WHERE id = ?")
        .bind(broken.id)
        .execute(db.pool())
        .await
        .unwrap();

    // Un incident resté ouvert pour pve2 et un pour un service disparu.
    let kept = db
        .open_incident(&host_service(b.id), "Proxmox 2", 50, "délai dépassé")
        .await
        .unwrap();
    let gone = db.open_incident("s999", "Ancien", 50, "x").await.unwrap();

    let mut e = Engine::new();
    e.load(&ws).await.unwrap();
    assert_eq!(e.services.len(), 5, "2 hôtes publics + 3 sondes valides");
    let now = 200 * DAY;
    e.resume(&db, now).await.unwrap();
    let open = db.open_incidents().await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id, kept);
    assert_ne!(open[0].id, gone);

    e.round(&db, now).await.unwrap();
    e.round(&db, now + 60).await.unwrap();
    let r = e.report(&db, now + 60).await.unwrap();
    let pve1 = r.service(&host_service(a.id)).unwrap();
    assert_eq!(pve1.etat, State::EnLigne);
    assert_eq!(pve1.disponibilite.jour, Some(100.0));
    let pve2 = r.service(&host_service(b.id)).unwrap();
    assert_eq!(pve2.etat, State::HorsLigne);
    assert_eq!(pve2.depuis, Some(50), "incident repris");
    assert_eq!(r.service(&tcp.service()).unwrap().etat, State::EnLigne);
    assert_eq!(r.global.etat, "degrade");
    // Le site (port fermé) vient d'échouer deux fois : nouvel incident.
    // (Le ping peut aussi échouer dans un conteneur sans ICMP.)
    let open = db.open_incidents().await.unwrap();
    assert!(
        open.iter()
            .any(|i| i.name == "Site" && i.reason == "connexion impossible")
    );

    // pve2 revient : son incident est refermé.
    db.update_host(b.id, &mk("pve2", up_port)).await.unwrap();
    e.load(&ws).await.unwrap();
    let changes = e.round(&db, now + 120).await.unwrap();
    assert!(changes.contains(&("Proxmox 2".to_string(), Transition::Up)));
    let incidents = db.incidents(0, 10).await.unwrap();
    let k = incidents.iter().find(|i| i.id == kept).unwrap();
    assert_eq!(k.ended_at, Some(now + 120));

    // Hôte retiré de la page.
    db.set_public_host(a.id, None).await.unwrap();
    e.load(&ws).await.unwrap();
    assert_eq!(e.services.len(), 4);

    // Purge : une heure plus tard, l'historique trop ancien disparaît.
    db.record_check("h1", 1, true, Some(1)).await.unwrap();
    e.record(&db, &[], now + 7200).await.unwrap();
    assert!(db.status_days(0).await.unwrap().iter().all(|d| d.day > 1));
}
