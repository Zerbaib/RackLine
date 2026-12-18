use super::*;
use crate::ssh::Auth;
use crate::testing::{self, SSH_PASSWORD, SSH_USER};

fn target(port: u16) -> Target {
    Target {
        address: "127.0.0.1".into(),
        port,
        user: SSH_USER.into(),
        auth: vec![Auth::Password(zeroize::Zeroizing::new(SSH_PASSWORD.into()))],
    }
}

#[test]
fn chemins() {
    assert_eq!(join("/home/hugo", "a.txt"), "/home/hugo/a.txt");
    assert_eq!(join("/", "etc"), "/etc");
    assert_eq!(parent("/home/hugo"), "/home");
    assert_eq!(parent("/home/hugo/"), "/home");
    assert_eq!(parent("/etc"), "/");
    assert_eq!(parent("/"), "/");
    assert_eq!(parent("relatif"), "/");
}

#[test]
fn droits() {
    let mut e = Entry {
        name: "x".into(),
        is_dir: false,
        is_link: false,
        size: 0,
        mtime: None,
        mode: Some(0o754),
    };
    assert_eq!(e.mode_text(), "rwxr-xr--");
    e.mode = None;
    assert_eq!(e.mode_text(), "—");
}

#[tokio::test]
async fn parcourir_envoyer_recuperer() {
    if testing::sftp_server_bin().is_none() {
        return;
    }
    let srv = testing::ssh_server().await;
    std::fs::create_dir(srv.sftp_root.join("etc")).unwrap();
    std::fs::write(srv.sftp_root.join("Notes.txt"), "bonjour").unwrap();
    std::fs::write(srv.sftp_root.join("a.log"), "x").unwrap();

    let (sftp, key) = open(&target(srv.port), &[]).await.unwrap();
    assert_eq!(key, srv.host_key);
    assert!(format!("{sftp:?}").contains("home"));
    let home = sftp.home.clone();
    assert_eq!(
        std::fs::canonicalize(&home).unwrap(),
        std::fs::canonicalize(&srv.sftp_root).unwrap()
    );
    let l = sftp.list(&home).await.unwrap();
    let names: Vec<_> = l.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["etc", "a.log", "Notes.txt"]);
    assert!(l[0].is_dir && !l[1].is_dir);
    assert_eq!(l[2].size, 7);
    assert!(l[2].mtime.is_some() && l[2].mode.is_some());
    assert!(sftp.is_dir(&join(&home, "etc")).await.unwrap());
    assert!(!sftp.is_dir(&join(&home, "a.log")).await.unwrap());

    // Aller-retour d'un fichier de 300 Ko.
    let local = testing::temp_dir("sftp-local");
    std::fs::create_dir_all(&local).unwrap();
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(local.join("gros.bin"), &data).unwrap();
    let remote = join(&home, "etc/gros.bin");
    assert_eq!(
        sftp.upload(&local.join("gros.bin"), &remote).await.unwrap(),
        300_000
    );
    assert!(std::fs::read(srv.sftp_root.join("etc/gros.bin")).unwrap() == data);
    assert_eq!(
        sftp.download(&remote, &local.join("retour.bin"))
            .await
            .unwrap(),
        300_000
    );
    assert!(std::fs::read(local.join("retour.bin")).unwrap() == data);

    // Écriture directe, dossier, renommage, suppression.
    sftp.write(&join(&home, "w.txt"), b"depuis la gui")
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(srv.sftp_root.join("w.txt")).unwrap(),
        "depuis la gui"
    );
    sftp.mkdir(&join(&home, "neuf")).await.unwrap();
    sftp.rename(&join(&home, "w.txt"), &join(&home, "neuf/w.txt"))
        .await
        .unwrap();
    assert!(srv.sftp_root.join("neuf/w.txt").exists());
    assert!(
        sftp.remove(&join(&home, "neuf"), true).await.is_err(),
        "non vide"
    );
    sftp.remove(&join(&home, "neuf/w.txt"), false)
        .await
        .unwrap();
    sftp.remove(&join(&home, "neuf"), true).await.unwrap();
    assert!(!srv.sftp_root.join("neuf").exists());

    // Erreurs : chemin absent, fichier local absent.
    assert!(sftp.list(&join(&home, "absent")).await.is_err());
    assert!(
        sftp.download(&join(&home, "absent"), &local.join("z"))
            .await
            .is_err()
    );
    assert!(sftp.upload(&local.join("absent"), &remote).await.is_err());
    sftp.close().await;
    std::fs::remove_dir_all(local).unwrap();
}

#[tokio::test]
async fn empreinte_changee() {
    let srv = testing::ssh_server().await;
    let autre = testing::ssh_server().await;
    assert!(matches!(
        open(&target(srv.port), &[autre.host_key]).await,
        Err(Error::HostKeyChanged(_))
    ));
}
