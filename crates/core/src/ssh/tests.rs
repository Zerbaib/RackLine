//! Tests du client SSH contre le serveur de test en mémoire.

use super::*;
use crate::testing::{self, SSH_PASSWORD, SSH_USER};

fn target(port: u16, auth: Vec<Auth>) -> Target {
    Target {
        address: "127.0.0.1".into(),
        port,
        user: SSH_USER.into(),
        auth,
    }
}

fn pw(p: &str) -> Auth {
    Auth::Password(Zeroizing::new(p.into()))
}

/// Lit la sortie jusqu'à voir `needle` (ou échoue après 5 s).
pub(crate) async fn wait_for(shell: &mut Shell, needle: &str) -> String {
    let mut out = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !out.contains(needle) {
        match tokio::time::timeout_at(deadline, shell.events.recv()).await {
            Ok(Some(ShellEvent::Data(d))) => out.push_str(&String::from_utf8_lossy(&d)),
            other => panic!("« {needle} » attendu, reçu {other:?} après {out:?}"),
        }
    }
    out
}

async fn closed(shell: &mut Shell) -> Option<u32> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), shell.events.recv()).await {
            Ok(Some(ShellEvent::Closed(c))) => return c,
            Ok(Some(ShellEvent::Data(_))) => {}
            other => panic!("fermeture attendue, reçu {other:?}"),
        }
    }
}

#[tokio::test]
async fn mot_de_passe_echo_taille_et_sortie() {
    let srv = testing::ssh_server().await;
    // Un mauvais mot de passe d'abord : la méthode suivante est essayée.
    let t = target(srv.port, vec![pw("faux"), pw(SSH_PASSWORD)]);
    let (mut shell, key) = open_shell(&t, &[], 80, 24).await.unwrap();
    assert_eq!(key, srv.host_key);
    assert_eq!(key.key_type, "ssh-ed25519");
    assert!(key.fingerprint.starts_with("SHA256:"));
    wait_for(&mut shell, "bienvenue").await;
    shell.write(b"ls -la");
    wait_for(&mut shell, "ls -la").await;
    shell.resize(120, 40);
    wait_for(&mut shell, "taille 120x40").await;
    assert!(shell.drain().is_empty());
    shell.write(b"exit\r");
    assert_eq!(closed(&mut shell).await, Some(0));
    // Après fermeture, écrire ne fait rien.
    shell.write(b"x");
    shell.close();
}

#[tokio::test]
async fn cle_privee_et_empreinte_connue() {
    let srv = testing::ssh_server().await;
    let t = target(srv.port, vec![Auth::Key(srv.client_key.clone())]);
    let (mut shell, _) = open_shell(&t, std::slice::from_ref(&srv.host_key), 80, 24)
        .await
        .unwrap();
    wait_for(&mut shell, "bienvenue").await;
    let (writer, events) = shell.split();
    let mut shell = Shell {
        tx: writer.0.clone(),
        events,
    };
    writer.resize(90, 20);
    wait_for(&mut shell, "taille 90x20").await;
    writer.write(b"abc");
    wait_for(&mut shell, "abc").await;
    writer.close();
    assert_eq!(closed(&mut shell).await, None);
}

#[tokio::test]
async fn empreinte_changee_refusee() {
    let srv = testing::ssh_server().await;
    let other = HostKey {
        key_type: "ssh-ed25519".into(),
        fingerprint: "SHA256:autre".into(),
    };
    let t = target(srv.port, vec![pw(SSH_PASSWORD)]);
    let err = open_shell(&t, &[other], 80, 24).await.err().unwrap();
    assert!(
        matches!(&err, Error::HostKeyChanged(fp) if fp.contains(&srv.host_key.fingerprint)),
        "{err}"
    );
}

#[tokio::test]
async fn authentification_refusee_et_cle_illisible() {
    let srv = testing::ssh_server().await;
    let err = open_shell(&target(srv.port, vec![pw("faux")]), &[], 80, 24)
        .await
        .err()
        .unwrap();
    assert!(
        err.to_string().contains("authentification refusée"),
        "{err}"
    );
    let autre = testing::openssh_pem(&testing::ed25519_key());
    let err = open_shell(&target(srv.port, vec![Auth::Key(autre)]), &[], 80, 24)
        .await
        .err()
        .unwrap();
    assert!(
        err.to_string().contains("authentification refusée"),
        "{err}"
    );
    let bad = Auth::Key(Zeroizing::new("pas une clé".into()));
    let err = open_shell(&target(srv.port, vec![bad]), &[], 80, 24)
        .await
        .err()
        .unwrap();
    assert!(err.to_string().contains("clé privée illisible"), "{err}");
}

#[tokio::test]
async fn hote_injoignable() {
    // Port fermé : refus immédiat.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let err = open_shell(&target(port, vec![]), &[], 80, 24)
        .await
        .err()
        .unwrap();
    assert!(matches!(err, Error::Ssh(_)), "{err}");
}

#[test]
fn acceptation_des_cles() {
    let k = |fp: &str| HostKey {
        key_type: "ssh-ed25519".into(),
        fingerprint: fp.into(),
    };
    assert!(key_accepted(&[], &k("a")));
    assert!(key_accepted(&[k("b"), k("a")], &k("a")));
    assert!(!key_accepted(&[k("b")], &k("a")));
}

/// Équipements qui ne proposent pas chacha20-poly1305 ni curve25519 :
/// AES-CTR, AES-GCM, AES-CBC, HMAC-SHA1, Diffie-Hellman et ECDH.
#[tokio::test]
async fn chiffrements_des_equipements_anciens() {
    use russh::{Preferred, cipher, kex, mac};
    use std::borrow::Cow;
    let cases = [
        (cipher::AES_256_CTR, mac::HMAC_SHA256, kex::DH_G14_SHA256),
        (cipher::AES_128_CTR, mac::HMAC_SHA1, kex::DH_G14_SHA1),
        (
            cipher::AES_256_GCM,
            mac::HMAC_SHA256,
            kex::ECDH_SHA2_NISTP256,
        ),
        (cipher::AES_128_GCM, mac::HMAC_SHA512, kex::DH_GEX_SHA256),
        (cipher::AES_256_CBC, mac::HMAC_SHA1, kex::DH_G1_SHA1),
        (
            cipher::AES_192_CTR,
            mac::HMAC_SHA1_ETM,
            kex::ECDH_SHA2_NISTP384,
        ),
    ];
    for (c, m, k) in cases {
        let srv = testing::ssh_server_with(Preferred {
            kex: Cow::Owned(vec![k, kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER]),
            cipher: Cow::Owned(vec![c]),
            mac: Cow::Owned(vec![m]),
            ..Preferred::default()
        })
        .await;
        let t = target(srv.port, vec![pw(SSH_PASSWORD)]);
        let mut out = String::new();
        let (code, key) = run(&t, &[], "echo ok", Duration::from_secs(10), |s| {
            out.push_str(&s)
        })
        .await
        .unwrap_or_else(|e| panic!("{c:?} {m:?} {k:?} : {e}"));
        assert_eq!((code, out.as_str()), (Some(0), "ok\n"), "{c:?} {m:?} {k:?}");
        assert_eq!(key, srv.host_key);
    }
    // Les algorithmes modernes restent en tête.
    let p = preferred();
    assert_eq!(p.cipher[0], russh::cipher::CHACHA20_POLY1305);
    assert_eq!(p.kex[0], russh::kex::CURVE25519);
}

/// La méthode qui a marché passe en tête aux connexions suivantes : pas
/// d'échec journalisé à chaque relevé (anti-bruteforce des hôtes).
#[tokio::test]
async fn methode_qui_marche_essayee_d_abord() {
    let srv = testing::ssh_server().await;
    let other = testing::openssh_pem(&testing::ed25519_key());
    let t = target(srv.port, vec![Auth::Key(other), pw(SSH_PASSWORD)]);
    let memo = format!("{}@{}:{}", t.user, t.address, t.port);
    // Rien de connu : l'ordre de la fiche.
    assert!(is_key(ordered_auth(&memo, &t.auth)[0]));
    run(&t, &[], "echo ok", Duration::from_secs(10), |_| {})
        .await
        .unwrap();
    // Le mot de passe a marché : il passe devant la clé refusée.
    let order = ordered_auth(&memo, &t.auth);
    assert!(!is_key(order[0]) && is_key(order[1]));
    // Une clé qui marche reprend la tête.
    let k = target(
        srv.port,
        vec![pw("faux"), Auth::Key(srv.client_key.clone())],
    );
    run(&k, &[], "echo ok", Duration::from_secs(10), |_| {})
        .await
        .unwrap();
    assert!(is_key(ordered_auth(&memo, &k.auth)[0]));
}
