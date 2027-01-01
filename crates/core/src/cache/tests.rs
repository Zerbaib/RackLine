use super::*;
use crate::model::HostKind;

fn host(id: Id, name: &str) -> Host {
    Host {
        id,
        category_id: None,
        name: name.into(),
        address: "10.0.0.1".into(),
        port: 22,
        kind: HostKind::default(),
        credential_id: None,
        ssh_key_id: None,
        wg_profile_id: None,
        notes: String::new(),
        site_id: None,
    }
}

#[test]
fn durees_lisibles() {
    assert_eq!(duration(-3), "0 s");
    assert_eq!(duration(45), "45 s");
    assert_eq!(duration(4 * 60 + 10), "4 min");
    assert_eq!(duration(3600 + 5 * 60), "1 h 05");
    assert_eq!(clock(now()).len(), 5);
    assert_eq!(clock(i64::MAX), "--:--");
}

#[test]
fn chute_cache_puis_retour() {
    let t0 = 1_000_000;
    let mut l = Link::online(t0);
    assert!(l.state(t0).is_online());
    assert!(!l.probe_due(t0 + 59) && l.probe_due(t0 + 60));
    assert_eq!(l.next_probe(t0), None);
    // La base tombe une minute après le dernier contact.
    let e = l.down(t0 + 60, "délai dépassé").unwrap();
    assert_eq!(e.kind, EventKind::Down);
    assert!(e.message.contains("29 min"), "{}", e.message);
    assert!(l.down(t0 + 61, "encore").is_none(), "une seule alerte");
    assert_eq!(
        l.state(t0 + 100),
        LinkState::Cached {
            since: t0 + 60,
            until: t0 + CACHE_TTL
        }
    );
    l.probed(t0 + 100);
    assert!(!l.probe_due(t0 + 129) && l.probe_due(t0 + 130));
    assert_eq!(l.next_probe(t0 + 100), Some(t0 + 130));
    assert!(l.check_expiry(t0 + 200).is_none());
    // Fin du cache : annoncée une fois, essais toutes les 5 min.
    let exp = t0 + CACHE_TTL;
    assert_eq!(l.state(exp), LinkState::Expired { since: t0 + 60 });
    assert_eq!(l.check_expiry(exp).unwrap().kind, EventKind::Expired);
    assert!(l.check_expiry(exp + 1).is_none());
    l.probed(exp);
    assert!(!l.probe_due(exp + 299) && l.probe_due(exp + 300));
    assert_eq!(l.next_probe(exp), Some(exp + 300));
    // Retour.
    let back = l.up(exp + 600).unwrap();
    assert_eq!(back.kind, EventKind::Back);
    assert!(back.message.contains("39 min"), "{}", back.message);
    assert!(l.up(exp + 700).is_none());
    assert!(l.state(exp + 700).is_online());
    assert_eq!(
        l.journal().iter().map(|e| e.kind).collect::<Vec<_>>(),
        [EventKind::Down, EventKind::Expired, EventKind::Back]
    );
}

#[test]
fn lancement_hors_ligne_et_cache_trop_vieux() {
    let now = 5_000_000;
    let l = Link::offline(now, now - 600, "refusée");
    assert_eq!(
        l.state(now),
        LinkState::Cached {
            since: now,
            until: now - 600 + CACHE_TTL
        }
    );
    assert!(l.journal()[0].message.contains("20 min"));
    // Panne détectée alors que le cache est déjà trop vieux : pas de
    // seconde alerte « expiré ».
    let mut l = Link::online(now);
    let e = l.down(now + CACHE_TTL + 5, "x").unwrap();
    assert!(e.message.contains("cache expiré"));
    assert!(l.check_expiry(now + CACHE_TTL + 10).is_none());
}

#[test]
fn journal_borne() {
    let mut l = Link::online(0);
    for i in 0..150 {
        l.down(i * 10, "x");
        l.up(i * 10 + 5);
    }
    assert_eq!(l.journal().len(), JOURNAL_MAX);
    assert_eq!(l.journal().last().unwrap().kind, EventKind::Back);
}

#[test]
fn cache_chiffre_sur_disque() {
    let dir = crate::testing::temp_dir("cache");
    std::fs::create_dir_all(&dir).unwrap();
    let path = Snapshot::path(&dir.join("config.toml"));
    assert_eq!(path.file_name().unwrap(), "cache.rlc");
    let key = MasterKey::derive(
        b"maitre",
        b"0123456789abcdef",
        crate::vault::KdfParams::insecure_for_tests(),
    )
    .unwrap();
    let mut s = Snapshot {
        taken: 42,
        hosts: vec![host(1, "web"), host(2, "db")],
        categories: vec![Category {
            id: 7,
            parent_id: None,
            name: "Prod".into(),
            position: 0,
        }],
        credentials: vec![Credential {
            id: 3,
            name: "admin".into(),
            username: "root".into(),
            secret_enc: vec![1, 2, 3],
            nonce: vec![4; 24],
        }],
        ssh_keys: vec![SshKey {
            id: 4,
            name: "k".into(),
            key_type: "ssh-ed25519".into(),
            public_key: "AAA".into(),
            private_key_enc: vec![9],
            nonce: vec![8; 24],
        }],
        ..Default::default()
    };
    s.trust(1, "ssh-ed25519", "SHA256:a");
    s.trust(1, "ssh-ed25519", "SHA256:b");
    s.trust(2, "ssh-rsa", "SHA256:c");
    s.save(&path, &key).unwrap();
    // Réécriture : le remplacement marche.
    s.save(&path, &key).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("web") && !text.contains("root"), "chiffré");
    let back = Snapshot::load(&path, &key).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.host(2).unwrap().name, "db");
    assert!(matches!(back.host(9), Err(Error::NotFound(_))));
    assert_eq!(back.category(7).unwrap().name, "Prod");
    assert!(back.category(1).is_err());
    assert_eq!(back.credential(3).unwrap().username, "root");
    assert!(back.credential(1).is_err());
    assert_eq!(back.ssh_key(4).unwrap().name, "k");
    assert!(back.ssh_key(1).is_err());
    let k1 = back.known_hosts(1);
    assert_eq!(k1.len(), 1);
    assert_eq!(k1[0].fingerprint, "SHA256:b");
    // Mauvaise clé, fichier abîmé ou absent.
    let other = MasterKey::derive(
        b"autre",
        b"0123456789abcdef",
        crate::vault::KdfParams::insecure_for_tests(),
    )
    .unwrap();
    assert!(Snapshot::load(&path, &other).is_err());
    std::fs::write(&path, "zz").unwrap();
    assert!(Snapshot::load(&path, &key).is_err());
    let sealed = key.seal(b"pas du json", AAD).unwrap();
    std::fs::write(&path, sealed.to_hex()).unwrap();
    assert!(matches!(
        Snapshot::load(&path, &key),
        Err(Error::Invalid(_))
    ));
    assert!(Snapshot::load(&dir.join("absent"), &key).is_err());
}
