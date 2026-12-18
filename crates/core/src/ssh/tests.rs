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
