use super::*;
use crate::model::NewHost;
use crate::testing;

fn quick(b: &Backup, pw: &str) -> Vec<u8> {
    b.encrypt_with(pw, KdfParams::insecure_for_tests()).unwrap()
}

fn empty() -> Backup {
    Backup {
        format: FORMAT,
        created: 1_764_583_440,
        origin: "mgmt-pc".into(),
        contents: Contents::ALL,
        categories: Vec::new(),
        hosts: Vec::new(),
        credentials: Vec::new(),
        ssh_keys: Vec::new(),
        wg_profiles: Vec::new(),
    }
}

#[test]
fn compteurs_et_textes() {
    let c = Counts {
        hosts: 14,
        categories: 1,
        credentials: 3,
        ssh_keys: 2,
        known_hosts: 12,
        wg_profiles: 1,
    };
    assert_eq!(
        c.summary(),
        "14 hôtes · 1 catégorie · 3 identifiants · 2 clés SSH · 12 empreintes · 1 profil WireGuard"
    );
    assert_eq!(Counts::default().summary(), "vide");
    assert!(Counts::default().is_empty());

    let o = Outcome {
        added: Counts {
            hosts: 3,
            categories: 1,
            ..Default::default()
        },
        kept_hosts: 11,
        removed: Counts::default(),
    };
    assert_eq!(
        o.summary(),
        "+ 3 hôtes · + 1 catégorie · 11 hôtes déjà présents, laissés tels quels"
    );
    let one = Outcome {
        kept_hosts: 1,
        ..Default::default()
    };
    assert_eq!(one.summary(), "1 hôte déjà présent, laissé tel quel");
    assert_eq!(
        Outcome::default().summary(),
        "rien à ajouter : tout est déjà présent"
    );
    let r = Outcome {
        removed: Counts {
            hosts: 2,
            ..Default::default()
        },
        added: Counts {
            hosts: 5,
            ..Default::default()
        },
        kept_hosts: 0,
    };
    assert_eq!(r.summary(), "existant remplacé : 2 hôtes · + 5 hôtes");
    assert!(Mode::Merge.label().starts_with("fusionner"));
    assert!(Mode::Replace.label().starts_with("remplacer"));
    assert!(default_file_name().starts_with("rackline-sauvegarde-"));
    assert!(default_file_name().ends_with(".rlbak"));
    assert!(
        !Contents {
            hosts: false,
            credentials: false,
            ssh_keys: false,
            known_hosts: true,
            wg_profiles: false
        }
        .any()
    );
}

#[test]
fn chiffrement_et_fichiers_abimes() {
    let mut b = empty();
    b.credentials.push(BCredential {
        name: "admin".into(),
        username: "root".into(),
        secret: "s3cret-tres-visible".into(),
    });
    let bytes = quick(&b, "mot-de-passe");
    assert!(bytes.starts_with(MAGIC));
    // Le secret n'apparaît pas en clair dans le fichier.
    assert!(!bytes.windows(9).any(|w| w == b"s3cret-tr"));

    let back = Backup::decrypt(&bytes, "mot-de-passe").unwrap();
    assert_eq!(back.origin(), "mgmt-pc");
    assert_eq!(back.counts().credentials, 1);
    assert_eq!(back.contents(), Contents::ALL);
    assert!(back.created_at().contains(" à "));
    assert!(format!("{back:?}").contains("1 identifiant"));
    assert!(!format!("{back:?}").contains("s3cret"));

    // Mauvais mot de passe, en-tête modifié, chiffré abîmé.
    let err = Backup::decrypt(&bytes, "autre-chose")
        .unwrap_err()
        .to_string();
    assert!(err.contains("incorrect"), "{err}");
    let mut hdr = bytes.clone();
    hdr[10] ^= 1;
    assert!(Backup::decrypt(&hdr, "mot-de-passe").is_err());
    let mut body = bytes.clone();
    let last = body.len() - 1;
    body[last] ^= 1;
    assert!(Backup::decrypt(&body, "mot-de-passe").is_err());

    // Pas une sauvegarde.
    let err = Backup::decrypt(b"bonjour", "x").unwrap_err().to_string();
    assert!(err.contains("pas une sauvegarde"), "{err}");

    // Paramètres Argon2 démesurés : refusés sans calcul.
    let mut big = bytes.clone();
    big[8 + SALT_LEN..8 + SALT_LEN + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Backup::decrypt(&big, "mot-de-passe").is_err());
    // Paramètres invalides pour Argon2 (0 passe).
    let mut zero = bytes.clone();
    zero[8 + SALT_LEN + 4..8 + SALT_LEN + 8].copy_from_slice(&0u32.to_le_bytes());
    assert!(Backup::decrypt(&zero, "mot-de-passe").is_err());

    // Mot de passe trop court.
    let err = b.encrypt("court").unwrap_err().to_string();
    assert!(err.contains("trop court"), "{err}");

    // Version plus récente.
    let mut future = empty();
    future.format = FORMAT + 1;
    let err = Backup::decrypt(&quick(&future, "mot-de-passe"), "mot-de-passe")
        .unwrap_err()
        .to_string();
    assert!(err.contains("plus récente"), "{err}");

    // Contenu chiffré qui n'est pas du JSON de sauvegarde.
    let params = KdfParams::insecure_for_tests();
    let salt = [7u8; SALT_LEN];
    let key = MasterKey::derive(b"mot-de-passe", &salt, params).unwrap();
    let mut raw = MAGIC.to_vec();
    raw.extend_from_slice(&salt);
    for v in [params.m_cost, params.t_cost, params.p_cost] {
        raw.extend_from_slice(&v.to_le_bytes());
    }
    let sealed = key.seal(b"{}", &raw).unwrap();
    raw.extend_from_slice(&sealed.nonce);
    raw.extend_from_slice(&sealed.ciphertext);
    assert!(Backup::decrypt(&raw, "mot-de-passe").is_err());
}

#[test]
fn ecriture_lecture_sans_ecraser() {
    let dir = testing::temp_dir("rlbak");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(default_file_name());
    let b = empty();
    b.write(&path, "mot-de-passe").unwrap();
    let back = Backup::read(&path, "mot-de-passe").unwrap();
    assert_eq!(back.counts(), Counts::default());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let err = b.write(&path, "mot-de-passe").unwrap_err().to_string();
    assert!(err.contains("existe déjà"), "{err}");
    // Dossier absent : erreur d'entrée/sortie.
    let err = write_new(&dir.join("absent").join("x.rlbak"), b"x").unwrap_err();
    assert!(matches!(err, Error::Io(_)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ordre_des_categories() {
    let c = |id, parent, name: &str| BCategory {
        id,
        parent_id: parent,
        name: name.into(),
        position: 0,
    };
    // Enfant avant parent, parent absent, cycle.
    let cats = vec![
        c(3, Some(2), "petit-enfant"),
        c(2, Some(1), "enfant"),
        c(1, None, "racine"),
        c(4, Some(99), "orpheline"),
        c(5, Some(6), "cycle-a"),
        c(6, Some(5), "cycle-b"),
    ];
    let names: Vec<&str> = ordered(&cats).iter().map(|c| c.name.as_str()).collect();
    let pos = |n| names.iter().position(|x| *x == n).unwrap();
    assert!(pos("racine") < pos("enfant"));
    assert!(pos("enfant") < pos("petit-enfant"));
    assert_eq!(names.len(), 6);
}

async fn workspace(tag: &str, master: &str) -> Option<Workspace> {
    let dir = testing::temp_dir(tag);
    let path = testing::test_config(&dir, master).await?;
    Some(Workspace::open(&path, master).await.unwrap())
}

#[tokio::test]
async fn sauvegarde_et_restauration() {
    let Some(src) = workspace("bak-src", "maitre-a").await else {
        return;
    };
    let dst = workspace("bak-dst", "maitre-b").await.unwrap();

    // Source : 2 catégories imbriquées, 3 hôtes, un de chaque secret.
    let db = &src.db;
    let homelab = db.create_category(None, "Homelab").await.unwrap();
    let pve = db
        .create_category(Some(homelab.id), "Proxmox")
        .await
        .unwrap();
    let cred = db
        .create_credential(src.key(), "admin-lan", "admin", "mdp-admin")
        .await
        .unwrap();
    let pem = testing::openssh_pem(&testing::ed25519_key());
    let key = db
        .create_ssh_key(src.key(), "cle-lab", "ssh-ed25519", "AAAA", &pem)
        .await
        .unwrap();
    let wg = db
        .create_wg_profile(
            src.key(),
            "site",
            "10.66.0.2/32",
            "cHJpdmVl",
            "cHVibGlx",
            "vpn.example:51820",
            "10.66.0.0/24",
        )
        .await
        .unwrap();
    let host = |name: &str, cat: Option<Id>| NewHost {
        category_id: cat,
        name: name.into(),
        address: "10.0.0.1".into(),
        port: 22,
        kind: HostKind::Proxmox,
        credential_id: Some(cred),
        ssh_key_id: Some(key),
        wg_profile_id: Some(wg),
        notes: "note".into(),
        site_id: None,
    };
    let pve1 = db.create_host(&host("pve1", Some(pve.id))).await.unwrap();
    db.create_host(&host("pve2", Some(pve.id))).await.unwrap();
    db.create_host(&host("libre", None)).await.unwrap();
    db.trust_host_key(pve1.id, "ssh-ed25519", "SHA256:abc")
        .await
        .unwrap();

    let counts = src.backup_counts().await.unwrap();
    assert_eq!(
        counts.summary(),
        "3 hôtes · 2 catégories · 1 identifiant · 1 clé SSH · 1 empreinte · 1 profil WireGuard"
    );

    // Export complet, chiffré, relu.
    let b = src.export_backup(Contents::ALL).await.unwrap();
    assert_eq!(b.counts(), counts);
    let b = Backup::decrypt(&quick(&b, "sauvegarde!"), "sauvegarde!").unwrap();

    // Destination : un hôte « pve1 » existe déjà, sous une autre catégorie.
    let other = dst.db.create_category(None, "Homelab").await.unwrap();
    dst.db
        .create_host(&NewHost {
            category_id: Some(other.id),
            ..NewHost {
                credential_id: None,
                ssh_key_id: None,
                wg_profile_id: None,
                ..host("pve1", None)
            }
        })
        .await
        .unwrap();

    let preview = dst.restore_preview(&b, Mode::Merge).await.unwrap();
    assert_eq!(
        preview.summary(),
        "+ 2 hôtes · + 1 catégorie · + 1 identifiant · + 1 clé SSH · + 1 profil WireGuard · 1 hôte déjà présent, laissé tel quel"
    );
    let done = dst.restore_backup(&b, Mode::Merge).await.unwrap();
    assert_eq!(done, preview);

    // Secrets rechiffrés avec la clé de la destination, liens par nom.
    let pve2 = dst.db.host_by_name("pve2").await.unwrap();
    let c = dst
        .db
        .credential(pve2.credential_id.unwrap())
        .await
        .unwrap();
    assert_eq!(c.secret(dst.key()).unwrap().as_str(), "mdp-admin");
    let k = dst.db.ssh_key(pve2.ssh_key_id.unwrap()).await.unwrap();
    assert_eq!(k.private_key(dst.key()).unwrap().as_str(), pem.as_str());
    assert!(pve2.wg_profile_id.is_some());
    assert_eq!(pve2.kind, HostKind::Proxmox);
    let cat = dst.db.category(pve2.category_id.unwrap()).await.unwrap();
    assert_eq!(cat.name, "Proxmox");
    assert_eq!(cat.parent_id, Some(other.id));
    // L'hôte déjà présent n'a pas été touché.
    let kept = dst.db.host_by_name("pve1").await.unwrap();
    assert_eq!(kept.category_id, Some(other.id));
    assert!(dst.db.known_hosts(kept.id).await.unwrap().is_empty());

    // Une deuxième fusion n'ajoute rien.
    let again = dst.restore_backup(&b, Mode::Merge).await.unwrap();
    assert_eq!(again.added, Counts::default());
    assert_eq!(again.kept_hosts, 3);

    // Remplacer tout : la destination devient la copie de la source.
    let before = dst.backup_counts().await.unwrap();
    let r = dst.restore_backup(&b, Mode::Replace).await.unwrap();
    assert_eq!(
        r.removed,
        Counts {
            known_hosts: 0,
            ..before
        }
    );
    assert_eq!(r.added, counts);
    assert_eq!(dst.backup_counts().await.unwrap(), counts);
    let pve1 = dst.db.host_by_name("pve1").await.unwrap();
    assert_eq!(dst.db.known_hosts(pve1.id).await.unwrap().len(), 1);

    // Export partiel : les identifiants seuls, sans hôtes ni empreintes.
    let only = src
        .export_backup(Contents {
            hosts: false,
            credentials: true,
            ssh_keys: false,
            known_hosts: true,
            wg_profiles: false,
        })
        .await
        .unwrap();
    assert_eq!(only.counts().summary(), "1 identifiant");
    assert!(!only.contents().known_hosts);
    let r = dst.restore_preview(&only, Mode::Replace).await.unwrap();
    assert_eq!(r.removed.summary(), "1 identifiant");
    // Hôtes sans empreintes.
    let no_fp = src
        .export_backup(Contents {
            known_hosts: false,
            ..Contents::ALL
        })
        .await
        .unwrap();
    assert_eq!(no_fp.counts().known_hosts, 0);

    // Rien de coché.
    let none = Contents {
        hosts: false,
        credentials: false,
        ssh_keys: false,
        known_hosts: false,
        wg_profiles: false,
    };
    assert!(src.export_backup(none).await.is_err());
}
