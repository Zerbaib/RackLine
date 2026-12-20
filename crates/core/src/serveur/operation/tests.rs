use super::*;
use crate::model::HostKind;
use crate::testing::test_db;
use crate::vault::{KdfParams, MasterKey};

fn hote(nom: &str, cat: Option<Id>) -> NewHost {
    NewHost {
        category_id: cat,
        name: nom.into(),
        address: "10.0.0.1".into(),
        port: 22,
        kind: HostKind::Linux,
        ..Default::default()
    }
}

async fn op(db: &Db, o: Operation) -> Value {
    // Passe par JSON, comme sur le réseau.
    let texte = serde_json::to_string(&o).unwrap();
    let o: Operation = serde_json::from_str(&texte).unwrap();
    o.appliquer(db).await.unwrap()
}

#[tokio::test]
async fn categories_et_hotes() {
    let Some(db) = test_db().await else { return };
    let cat = op(
        &db,
        Operation::CreerCategorie {
            parent: None,
            nom: "Prod".into(),
        },
    )
    .await;
    let cat_id = cat["id"].as_i64().unwrap();
    let sous = op(
        &db,
        Operation::CreerCategorie {
            parent: Some(cat_id),
            nom: "Web".into(),
        },
    )
    .await;
    let sous_id = sous["id"].as_i64().unwrap();
    assert_eq!(
        op(
            &db,
            Operation::RenommerCategorie {
                id: sous_id,
                nom: "Sites".into()
            }
        )
        .await,
        Value::Null
    );
    op(
        &db,
        Operation::DeplacerCategorie {
            id: sous_id,
            parent: None,
        },
    )
    .await;
    op(
        &db,
        Operation::PositionCategorie {
            id: sous_id,
            position: 5,
        },
    )
    .await;
    op(
        &db,
        Operation::DecalerCategorie {
            id: sous_id,
            delta: -1,
        },
    )
    .await;
    let c = db.category(sous_id).await.unwrap();
    assert_eq!((c.name.as_str(), c.parent_id), ("Sites", None));

    let h = op(
        &db,
        Operation::CreerHote {
            hote: hote("web1", Some(cat_id)),
        },
    )
    .await;
    let h_id = h["id"].as_i64().unwrap();
    assert_eq!(h["name"], "web1");
    let h = op(
        &db,
        Operation::ModifierHote {
            id: h_id,
            hote: hote("web2", Some(cat_id)),
        },
    )
    .await;
    assert_eq!(h["name"], "web2");
    op(
        &db,
        Operation::DeplacerHote {
            id: h_id,
            categorie: Some(sous_id),
        },
    )
    .await;
    assert_eq!(db.host(h_id).await.unwrap().category_id, Some(sous_id));

    op(
        &db,
        Operation::FaireConfiance {
            hote: h_id,
            type_cle: "ssh-ed25519".into(),
            empreinte: "SHA256:abc".into(),
        },
    )
    .await;
    assert_eq!(db.known_hosts(h_id).await.unwrap().len(), 1);
    op(&db, Operation::OublierEmpreintes { hote: h_id }).await;
    assert!(db.known_hosts(h_id).await.unwrap().is_empty());
    // Empreinte d'un hôte qui n'existe pas : refusé.
    assert!(
        Operation::FaireConfiance {
            hote: 9999,
            type_cle: "x".into(),
            empreinte: "y".into()
        }
        .appliquer(&db)
        .await
        .is_err()
    );

    op(&db, Operation::SupprimerHote { id: h_id }).await;
    op(&db, Operation::SupprimerCategorie { id: sous_id }).await;
    op(&db, Operation::SupprimerCategorie { id: cat_id }).await;
    assert!(db.hosts().await.unwrap().is_empty());
    assert!(db.categories().await.unwrap().is_empty());
}

#[tokio::test]
async fn secrets_deja_chiffres() {
    let Some(db) = test_db().await else { return };
    let cle =
        MasterKey::derive(b"x", b"0123456789abcdef", KdfParams::insecure_for_tests()).unwrap();
    let secret = cle
        .seal_str("motdepasse", crate::db::AAD_CREDENTIAL)
        .unwrap();
    let id = op(
        &db,
        Operation::CreerIdentifiant {
            nom: "root".into(),
            utilisateur: "root".into(),
            secret,
        },
    )
    .await;
    let id = id.as_i64().unwrap();
    // Le poste relit le secret avec sa clé : le serveur n'a rien déchiffré.
    assert_eq!(
        &*db.credential(id).await.unwrap().secret(&cle).unwrap(),
        "motdepasse"
    );
    let neuf = cle.seal_str("nouveau", crate::db::AAD_CREDENTIAL).unwrap();
    op(
        &db,
        Operation::ModifierSecretIdentifiant {
            id,
            secret: neuf.clone(),
        },
    )
    .await;
    assert_eq!(
        &*db.credential(id).await.unwrap().secret(&cle).unwrap(),
        "nouveau"
    );
    assert!(
        Operation::ModifierSecretIdentifiant {
            id: 9999,
            secret: neuf
        }
        .appliquer(&db)
        .await
        .is_err()
    );
    op(&db, Operation::SupprimerIdentifiant { id }).await;
    assert!(db.credentials().await.unwrap().is_empty());

    let privee = cle
        .seal_str("-----BEGIN-----", crate::db::AAD_SSH_KEY)
        .unwrap();
    let k = op(
        &db,
        Operation::CreerCleSsh {
            nom: "cle".into(),
            type_cle: "ssh-ed25519".into(),
            publique: "AAAA".into(),
            privee,
        },
    )
    .await;
    let k = k.as_i64().unwrap();
    assert_eq!(db.ssh_key(k).await.unwrap().public_key, "AAAA");
    op(&db, Operation::SupprimerCleSsh { id: k }).await;
    assert!(db.ssh_keys().await.unwrap().is_empty());
}

#[test]
fn tailles_verifiees() {
    let long = "x".repeat(256);
    let bon = Sealed {
        nonce: vec![0; 24],
        ciphertext: vec![1; 32],
    };
    let mauvais_nonce = Sealed {
        nonce: vec![0; 3],
        ciphertext: vec![1; 32],
    };
    let enorme = Sealed {
        nonce: vec![0; 24],
        ciphertext: vec![1; CHIFFRE_MAX + 1],
    };
    let refus = [
        Operation::CreerCategorie {
            parent: None,
            nom: long.clone(),
        },
        Operation::RenommerCategorie {
            id: 1,
            nom: long.clone(),
        },
        Operation::CreerHote {
            hote: hote(&long, None),
        },
        Operation::ModifierHote {
            id: 1,
            hote: NewHost {
                notes: "n".repeat(CHIFFRE_MAX + 1),
                ..hote("a", None)
            },
        },
        Operation::CreerIdentifiant {
            nom: "a".into(),
            utilisateur: long.clone(),
            secret: bon.clone(),
        },
        Operation::CreerIdentifiant {
            nom: "a".into(),
            utilisateur: "b".into(),
            secret: mauvais_nonce,
        },
        Operation::ModifierSecretIdentifiant {
            id: 1,
            secret: enorme,
        },
        Operation::CreerCleSsh {
            nom: "a".into(),
            type_cle: "t".into(),
            publique: "p".repeat(CHIFFRE_MAX + 1),
            privee: bon.clone(),
        },
        Operation::CreerCleSsh {
            nom: long.clone(),
            type_cle: "t".into(),
            publique: "p".into(),
            privee: bon.clone(),
        },
        Operation::FaireConfiance {
            hote: 1,
            type_cle: "t".into(),
            empreinte: long.clone(),
        },
    ];
    for o in refus {
        assert!(o.verifier().is_err(), "{o:?}");
    }
    assert!(Operation::SupprimerHote { id: 1 }.verifier().is_ok());
    assert!(
        Operation::CreerCleSsh {
            nom: "a".into(),
            type_cle: "t".into(),
            publique: "p".into(),
            privee: bon
        }
        .verifier()
        .is_ok()
    );
    // Forme JSON stable : c'est l'API.
    let j = serde_json::to_value(Operation::SupprimerHote { id: 3 }).unwrap();
    assert_eq!(j, serde_json::json!({"op": "supprimer_hote", "id": 3}));
}
