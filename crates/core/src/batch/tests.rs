use super::*;
use crate::model::NewHost;
use crate::testing;
use crate::workspace::Workspace;

fn run(id: Id, state: RunState, output: &str) -> HostRun {
    HostRun {
        id,
        name: format!("h{id}"),
        state,
        output: output.into(),
        started: None,
        clean: Default::default(),
        duration: None,
    }
}

#[test]
fn confirmation() {
    for cmd in [
        "uptime",
        "df -h /",
        "cat /etc/os-release | grep PRETTY",
        "systemctl status nginx",
        "systemctl --failed",
        "free -m && uptime",
        "/system resource print",
    ] {
        assert!(!needs_confirmation(cmd), "{cmd}");
    }
    for cmd in [
        "apt update && apt -y upgrade",
        "reboot",
        "systemctl restart nginx",
        "systemctl",
        "echo x > /etc/motd",
        "sudo ls",
        "uptime; rm -rf /tmp/x",
    ] {
        assert!(needs_confirmation(cmd), "{cmd}");
    }
}

#[test]
fn formats() {
    assert_eq!(fmt_timeout(30), "30 s");
    assert_eq!(fmt_timeout(600), "10 min");
    assert_eq!(fmt_duration(Duration::from_millis(850)), "850 ms");
    assert_eq!(fmt_duration(Duration::from_secs(58)), "58 s");
    assert_eq!(fmt_duration(Duration::from_secs(134)), "2 min 14");
}

#[test]
fn etats_bilan_et_rapport() {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut b = Batch::new(
        "uptime".into(),
        2,
        Duration::from_secs(30),
        vec![
            run(1, RunState::Queued, ""),
            run(2, RunState::Queued, ""),
            run(3, RunState::Queued, ""),
            run(4, RunState::Queued, ""),
        ],
        rx,
        None,
    );
    assert!(!b.pump());
    tx.send(Event::Started(1, Instant::now())).unwrap();
    tx.send(Event::Output(1, "ligne 1\nligne 2\n\n".into()))
        .unwrap();
    tx.send(Event::Finished(1, Ok(Some(0)), Instant::now()))
        .unwrap();
    tx.send(Event::Started(2, Instant::now())).unwrap();
    tx.send(Event::Finished(2, Ok(Some(1)), Instant::now()))
        .unwrap();
    tx.send(Event::Finished(
        3,
        Err("injoignable".into()),
        Instant::now(),
    ))
    .unwrap();
    tx.send(Event::Started(4, Instant::now())).unwrap();
    tx.send(Event::Output(4, "en cours".into())).unwrap();
    // Hôte inconnu : ignoré.
    tx.send(Event::Started(99, Instant::now())).unwrap();
    assert!(b.pump());
    assert_eq!(b.hosts[0].last_line(), "ligne 2");
    assert!(b.hosts[0].duration.is_some());
    assert_eq!(b.hosts[2].last_line(), "injoignable");
    assert!(b.hosts[3].elapsed().is_some());
    assert_eq!(
        b.summary(),
        Summary {
            ok: 1,
            failed: 1,
            unreachable: 1,
            running: 1,
            queued: 0
        }
    );
    assert!(!b.finished());
    assert_eq!(b.failed_ids(), vec![2, 3]);
    let r = b.report();
    for txt in [
        "Commande : uptime",
        "4 machines : 1 réussies, 1 échecs, 1 injoignables",
        "===== h1 (code 0) =====\nligne 1",
        "===== h2 (code 1) =====",
        "===== h3 (injoignable : injoignable) =====",
        "===== h4 (en cours) =====\nen cours\n",
    ] {
        assert!(r.contains(txt), "{txt} absent :\n{r}");
    }
    tx.send(Event::Finished(4, Ok(None), Instant::now()))
        .unwrap();
    b.pump();
    assert!(b.finished());
    assert!(b.report().contains("terminé sans code"));
    b.hosts[0].state = RunState::Queued;
    assert!(b.report().contains("(en attente)"));

    // Sortie trop longue : on garde la fin, sans couper un caractère.
    let long = "é".repeat(MAX_OUTPUT);
    tx.send(Event::Output(1, long)).unwrap();
    b.pump();
    assert!(b.hosts[0].output.len() <= MAX_OUTPUT);
    assert!(b.hosts[0].output.ends_with('é'));
}

#[tokio::test]
async fn execution_sur_plusieurs_machines() {
    let dir = testing::temp_dir("batch");
    let Some(path) = testing::test_config(&dir, "maitre").await else {
        return;
    };
    let ws = Workspace::open(&path, "maitre").await.unwrap();
    let srv = testing::ssh_server().await;
    let key = ws.key().clone();
    let cred = ws
        .db
        .create_credential(&key, "c", testing::SSH_USER, testing::SSH_PASSWORD)
        .await
        .unwrap();
    let mut hosts = Vec::new();
    for (name, port, cred) in [
        ("a", srv.port, Some(cred)),
        ("b", srv.port, Some(cred)),
        ("ferme", 1, Some(cred)),
        ("nu", srv.port, None),
    ] {
        hosts.push(
            ws.db
                .create_host(&NewHost {
                    name: name.into(),
                    address: "127.0.0.1".into(),
                    port,
                    credential_id: cred,
                    ..Default::default()
                })
                .await
                .unwrap(),
        );
    }
    let wait = |mut b: Batch| async move {
        for _ in 0..250 {
            b.pump();
            if b.finished() {
                return b;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("commande groupée pas finie");
    };
    let b = wait(
        ws.run_batch(&hosts, "echo bonjour", 1, Duration::from_secs(10))
            .await,
    )
    .await;
    assert_eq!(b.hosts[0].state, RunState::Done(Some(0)));
    assert_eq!(b.hosts[0].output, "bonjour\n");
    assert_eq!(b.hosts[1].state, RunState::Done(Some(0)));
    assert!(matches!(&b.hosts[2].state, RunState::Failed(e) if e.contains("SSH")));
    assert!(matches!(&b.hosts[3].state, RunState::Failed(e) if e.contains("aucun identifiant")));
    // Première connexion : empreinte enregistrée.
    assert_eq!(ws.db.known_hosts(hosts[0].id).await.unwrap().len(), 1);

    // Erreur côté machine : code et sortie d'erreur.
    let b = wait(
        ws.run_batch(&hosts[..1], "fail", 4, Duration::from_secs(10))
            .await,
    )
    .await;
    assert_eq!(b.hosts[0].state, RunState::Done(Some(3)));
    assert_eq!(b.hosts[0].output, "erreur simulee\n");
    assert_eq!(b.failed_ids(), vec![hosts[0].id]);

    // Délai dépassé.
    let b = wait(
        ws.run_batch(&hosts[..1], "sleep 60", 2, Duration::from_millis(500))
            .await,
    )
    .await;
    assert!(matches!(&b.hosts[0].state, RunState::Failed(e) if e.contains("délai dépassé")));

    // Fermer (drop) arrête tout.
    let b = ws
        .run_batch(&hosts[..2], "sleep 60", 2, Duration::from_secs(60))
        .await;
    drop(b);
}

#[test]
fn sortie_de_terminal_nettoyee() {
    let clean = |chunks: &[&str]| {
        let mut c = Cleaner::default();
        let mut out = String::new();
        for ch in chunks {
            c.push(&mut out, ch);
        }
        out
    };
    // Progression d'apt : la ligne est réécrite.
    assert_eq!(
        clean(&[
            "(Reading database ... 5%\r(Reading database ... 10%\r",
            "(Reading database ... 100%\nfin\n"
        ]),
        "(Reading database ... 100%\nfin\n"
    );
    // \r\n coupé entre deux morceaux : la ligne reste.
    assert_eq!(clean(&["ligne\r", "\nsuite"]), "ligne\nsuite");
    // Couleurs, curseur, titre de fenêtre (BEL ou ESC \), séquence coupée.
    assert_eq!(
        clean(&[
            "\x1b[1;31mrouge\x1b[0m \x1b]0;titre\x07ok \x1b]2;t\x1b\\fin \x1b[",
            "2Kx \x1b(B"
        ]),
        "rouge ok fin x "
    );
    // Retour arrière, tabulation, autres contrôles ignorés.
    assert_eq!(
        clean(&["abc\x08d\x08\x08", "\n\x08z\tq\x00\x07"]),
        "a\nz    q"
    );
}
