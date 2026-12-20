use super::*;
use crate::compte::ClesPoste;
use crate::testing::test_annuaire;

const T0: i64 = 1_800_000_000;

fn inscription(login: &str, mdp: &str) -> (Inscription, crate::vault::MasterKey) {
    Inscription::nouvelle(login, mdp, KdfParams::insecure_for_tests()).unwrap()
}

/// Ce que fait le poste : sel du serveur, dérivation, clé de connexion.
async fn cle_de(a: &Annuaire, login: &str, mdp: &str) -> ClesPoste {
    let kdf = a.kdf_de(login).await.unwrap();
    ClesPoste::deriver(mdp.as_bytes(), &kdf).unwrap()
}

#[tokio::test]
async fn premier_admin_puis_connexion() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    assert_eq!(a.nombre_de_comptes().await.unwrap(), 0);
    let (ins, cle) = inscription("Hugo", "mot-de-passe-long");
    let c = a.creer_premier_admin(&ins, T0).await.unwrap();
    assert!(c.admin);
    assert_eq!(c.login, "hugo");
    assert_eq!(c.base, format!("{}{}", a.prefixe, c.id));
    // Un second « premier admin » est refusé.
    let (ins2, _) = inscription("autre", "mot-de-passe-long");
    assert!(a.creer_premier_admin(&ins2, T0).await.is_err());

    // Le poste retrouve son sel, dérive, se connecte, ouvre l'enveloppe.
    let cles = cle_de(&a, "HUGO", "mot-de-passe-long").await;
    let cx = a
        .connecter("hugo", &cles.connexion, "  Portable   de Hugo ", T0)
        .await
        .unwrap();
    assert_eq!(cx.compte, c);
    assert!(cx.jeton.starts_with("rla_"));
    let ouverte = cles.ouvrir(&cx.enveloppe).unwrap();
    assert_eq!(ouverte.expose_for_tests(), cle.expose_for_tests());
    assert_eq!(a.enveloppe(c.id).await.unwrap(), cx.enveloppe);

    let appareils = a.appareils(c.id).await.unwrap();
    assert_eq!(appareils.len(), 1);
    assert_eq!(appareils[0].nom, "Portable de Hugo");
    assert_eq!(appareils[0].expire_le, T0 + VALIDITE_APPAREIL);

    // La base du compte existe et porte le schéma Rackline.
    let db = a.base_du_compte(c.id).await.unwrap();
    db.ping().await.unwrap();
    assert!(db.hosts().await.unwrap().is_empty());
    db.close().await;

    let j = a.journal(10).await.unwrap();
    assert_eq!(j[0].evenement, "connexion");
    assert_eq!(j[1].evenement, "compte_cree");
    a.fermer().await;
}

#[tokio::test]
async fn jeton_d_appareil() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    let (ins, _) = inscription("hugo", "mot-de-passe-long");
    let c = a.creer_premier_admin(&ins, T0).await.unwrap();
    let cles = cle_de(&a, "hugo", "mot-de-passe-long").await;
    let cx = a
        .connecter("hugo", &cles.connexion, "pc", T0)
        .await
        .unwrap();

    // Reconnu et prolongé.
    let (compte, app) = a.appareil_par_jeton(&cx.jeton, T0 + 100).await.unwrap();
    assert_eq!((compte.id, app), (c.id, cx.appareil));
    let l = a.appareils(c.id).await.unwrap();
    assert_eq!(l[0].vu_le, T0 + 100);
    assert_eq!(l[0].expire_le, T0 + 100 + VALIDITE_APPAREIL);

    // Expiré, inconnu.
    assert!(
        a.appareil_par_jeton(&cx.jeton, T0 + 101 + VALIDITE_APPAREIL)
            .await
            .is_err()
    );
    assert!(a.appareil_par_jeton("rla_faux", T0).await.is_err());

    // Révoqué : le jeton ne vaut plus rien.
    assert!(a.revoquer(c.id + 1, cx.appareil, T0).await.is_err());
    a.revoquer(c.id, cx.appareil, T0).await.unwrap();
    assert!(a.appareil_par_jeton(&cx.jeton, T0).await.is_err());
    assert!(a.revoquer(c.id, cx.appareil, T0).await.is_err());
}

#[tokio::test]
async fn mauvais_mot_de_passe_et_blocage() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    let (ins, _) = inscription("hugo", "mot-de-passe-long");
    a.creer_premier_admin(&ins, T0).await.unwrap();
    let faux = cle_de(&a, "hugo", "pas-le-bon-mot").await;
    for _ in 0..ECHECS_AVANT_BLOCAGE {
        assert!(matches!(
            a.connecter("hugo", &faux.connexion, "pc", T0).await,
            Err(Error::BadPassword)
        ));
    }
    // Bloqué une minute, même avec le bon mot de passe.
    let bon = cle_de(&a, "hugo", "mot-de-passe-long").await;
    let e = a
        .connecter("hugo", &bon.connexion, "pc", T0 + 30)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("1 min"), "{e}");
    // Un nouvel échec après la minute double le blocage.
    assert!(
        a.connecter("hugo", &faux.connexion, "pc", T0 + 61)
            .await
            .is_err()
    );
    let e = a
        .connecter("hugo", &bon.connexion, "pc", T0 + 62)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("2 min"), "{e}");
    // Après le blocage, le bon mot de passe passe et remet à zéro.
    a.connecter("hugo", &bon.connexion, "pc", T0 + 61 + 120)
        .await
        .unwrap();
    assert!(matches!(
        a.connecter("hugo", &faux.connexion, "pc", T0 + 200).await,
        Err(Error::BadPassword)
    ));
}

#[tokio::test]
async fn identifiant_inconnu() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    // Sel factice, stable, et paramètres par défaut.
    let k1 = a.kdf_de("personne").await.unwrap();
    let k2 = a.kdf_de(" Personne ").await.unwrap();
    assert_eq!(k1, k2);
    assert_eq!(k1.sel.len(), SALT_LEN);
    assert_eq!(k1.params, a.kdf_par_defaut());
    assert_ne!(a.kdf_de("quelquun").await.unwrap().sel, k1.sel);
    let cles = ClesPoste::deriver(b"x", &k1).unwrap();
    assert!(matches!(
        a.connecter("personne", &cles.connexion, "pc", T0).await,
        Err(Error::BadPassword)
    ));
    assert_eq!(
        a.journal(1).await.unwrap()[0].evenement,
        "connexion_refusee"
    );
    // Nom d'appareil invalide.
    assert!(
        a.connecter("personne", &cles.connexion, "  ", T0)
            .await
            .is_err()
    );
    assert!(
        a.connecter("personne", &cles.connexion, &"x".repeat(129), T0)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn invitations() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    let (ins, _) = inscription("hugo", "mot-de-passe-long");
    let admin = a.creer_premier_admin(&ins, T0).await.unwrap();
    let code = a.creer_invitation(admin.id, 24, T0).await.unwrap();
    assert!(a.creer_invitation(admin.id, 0, T0).await.is_err());
    assert!(a.creer_invitation(admin.id + 99, 24, T0).await.is_err());

    let (ami, _) = inscription("ami", "mot-de-passe-ami");
    let c = a
        .inscrire(&format!(" {code} "), &ami, T0 + 10)
        .await
        .unwrap();
    assert!(!c.admin);
    // Usage unique.
    let (ami2, _) = inscription("ami2", "mot-de-passe-ami");
    assert!(a.inscrire(&code, &ami2, T0 + 10).await.is_err());
    // Un compte non administrateur n'invite pas.
    assert!(a.creer_invitation(c.id, 24, T0).await.is_err());

    // Invitation expirée.
    let vieux = a.creer_invitation(admin.id, 1, T0).await.unwrap();
    assert!(a.inscrire(&vieux, &ami2, T0 + 3601).await.is_err());

    // Identifiant pris.
    let code = a.creer_invitation(admin.id, 1, T0).await.unwrap();
    let (doublon, _) = inscription("AMI", "mot-de-passe-ami");
    let e = a.inscrire(&code, &doublon, T0).await.unwrap_err();
    assert!(e.to_string().contains("pris"), "{e}");
    // L'invitation n'a pas été gâchée.
    let (ami3, _) = inscription("ami3", "mot-de-passe-ami");
    a.inscrire(&code, &ami3, T0).await.unwrap();

    let tous = a.comptes().await.unwrap();
    assert_eq!(
        tous.iter().map(|c| c.login.as_str()).collect::<Vec<_>>(),
        ["ami", "ami3", "hugo"]
    );
    // Bases séparées.
    assert_ne!(tous[0].base, tous[1].base);
}

#[tokio::test]
async fn changement_de_mot_de_passe() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    let (ins, cle) = inscription("hugo", "ancien-mot-de-passe");
    let c = a.creer_premier_admin(&ins, T0).await.unwrap();
    let anc = cle_de(&a, "hugo", "ancien-mot-de-passe").await;
    let pc1 = a
        .connecter("hugo", &anc.connexion, "pc1", T0)
        .await
        .unwrap();
    let pc2 = a
        .connecter("hugo", &anc.connexion, "pc2", T0)
        .await
        .unwrap();

    let nouvelle = Inscription::avec_cle(
        "hugo",
        "nouveau-mot-de-passe",
        KdfParams::insecure_for_tests(),
        &cle,
    )
    .unwrap();
    // Ancienne clé fausse, ou identifiant différent : refusé.
    let faux = cle_de(&a, "hugo", "pas-le-bon-mot").await;
    assert!(matches!(
        a.changer_mot_de_passe(c.id, &faux.connexion, &nouvelle, None, T0)
            .await,
        Err(Error::BadPassword)
    ));
    let autre = Inscription::avec_cle(
        "autre",
        "nouveau-mot-de-passe",
        KdfParams::insecure_for_tests(),
        &cle,
    )
    .unwrap();
    assert!(
        a.changer_mot_de_passe(c.id, &anc.connexion, &autre, None, T0)
            .await
            .is_err()
    );

    a.changer_mot_de_passe(c.id, &anc.connexion, &nouvelle, Some(pc1.appareil), T0)
        .await
        .unwrap();
    // pc1 garde sa session, pc2 est déconnecté.
    a.appareil_par_jeton(&pc1.jeton, T0).await.unwrap();
    assert!(a.appareil_par_jeton(&pc2.jeton, T0).await.is_err());
    // L'ancien mot de passe ne passe plus, le nouveau ouvre la même clé.
    let anc = cle_de(&a, "hugo", "ancien-mot-de-passe").await;
    assert!(a.connecter("hugo", &anc.connexion, "pc", T0).await.is_err());
    let neuf = cle_de(&a, "hugo", "nouveau-mot-de-passe").await;
    let cx = a
        .connecter("hugo", &neuf.connexion, "pc", T0)
        .await
        .unwrap();
    assert_eq!(
        neuf.ouvrir(&cx.enveloppe).unwrap().expose_for_tests(),
        cle.expose_for_tests()
    );
}

#[tokio::test]
async fn suppression_de_compte() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    let (ins, _) = inscription("hugo", "mot-de-passe-long");
    let admin = a.creer_premier_admin(&ins, T0).await.unwrap();
    let code = a.creer_invitation(admin.id, 1, T0).await.unwrap();
    let (ami, _) = inscription("ami", "mot-de-passe-ami");
    let c = a.inscrire(&code, &ami, T0).await.unwrap();

    // Seul un administrateur supprime ; pas le dernier administrateur.
    assert!(a.supprimer_compte(c.id, admin.id, T0).await.is_err());
    let e = a
        .supprimer_compte(admin.id, admin.id, T0)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("dernier"), "{e}");
    assert!(a.supprimer_compte(admin.id, 9999, T0).await.is_err());

    a.supprimer_compte(admin.id, c.id, T0).await.unwrap();
    assert!(a.compte(c.id).await.is_err());
    assert!(a.base_du_compte(c.id).await.is_err());
    let existe: Option<String> = sqlx::query_scalar(
        "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?",
    )
    .bind(&c.base)
    .fetch_optional(a.pool())
    .await
    .unwrap();
    assert!(existe.is_none());
    assert_eq!(a.journal(1).await.unwrap()[0].detail, "ami");
}

#[tokio::test]
async fn deuxieme_administrateur_supprimable() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    let (ins, _) = inscription("hugo", "mot-de-passe-long");
    let admin = a.creer_premier_admin(&ins, T0).await.unwrap();
    let code = a.creer_invitation(admin.id, 1, T0).await.unwrap();
    let (ami, _) = inscription("ami", "mot-de-passe-ami");
    let c = a.inscrire(&code, &ami, T0).await.unwrap();
    sqlx::query("UPDATE comptes SET admin = TRUE WHERE id = ?")
        .bind(c.id)
        .execute(a.pool())
        .await
        .unwrap();
    a.supprimer_compte(c.id, admin.id, T0).await.unwrap();
    assert_eq!(a.comptes().await.unwrap().len(), 1);
}

#[tokio::test]
async fn reouverture_garde_le_secret() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    let base: String = sqlx::query_scalar("SELECT DATABASE()")
        .fetch_one(a.pool())
        .await
        .unwrap();
    let k1 = a.kdf_de("personne").await.unwrap();
    let opts: MySqlConnectOptions = crate::testing::server_url().unwrap().parse().unwrap();
    let b = Annuaire::ouvrir(opts, &base, &a.prefixe).await.unwrap();
    // Le secret du serveur est le même : le sel factice ne change pas.
    assert_eq!(b.kdf_de("personne").await.unwrap().sel, k1.sel);
}

#[tokio::test]
async fn noms_de_base_refuses() {
    let Some(url) = crate::testing::server_url() else {
        return;
    };
    let opts: MySqlConnectOptions = url.parse().unwrap();
    assert!(
        Annuaire::ouvrir(opts.clone(), "x`; DROP", "p_")
            .await
            .is_err()
    );
    assert!(Annuaire::ouvrir(opts, "ok", "").await.is_err());
}

#[test]
fn noms() {
    assert_eq!(nom_appareil(" a  b ").unwrap(), "a b");
    assert!(nom_appareil("").is_err());
    assert!(verifier_nom_base("rackline_c_1").is_ok());
    assert!(verifier_nom_base("Rackline").is_err());
    assert!(verifier_nom_base(&"a".repeat(49)).is_err());
    assert_eq!(hachage_par_defaut().m_cost, 19 * 1024);
}

#[tokio::test]
async fn reprise_avec_jeton_et_mot_de_passe() {
    let Some(a) = test_annuaire().await else {
        return;
    };
    let (ins, _) = inscription("hugo", "mot-de-passe-long");
    a.creer_premier_admin(&ins, T0).await.unwrap();
    let bon = cle_de(&a, "hugo", "mot-de-passe-long").await;
    let cx = a.connecter("hugo", &bon.connexion, "pc", T0).await.unwrap();
    let (c, app, env) = a
        .reprendre(&cx.jeton, &bon.connexion, T0 + 5)
        .await
        .unwrap();
    assert_eq!((c.login.as_str(), app), ("hugo", cx.appareil));
    assert_eq!(env, cx.enveloppe);
    // Jeton seul, sans le bon mot de passe : refusé et compté.
    let faux = cle_de(&a, "hugo", "pas-le-bon-mot").await;
    assert!(matches!(
        a.reprendre(&cx.jeton, &faux.connexion, T0).await,
        Err(Error::BadPassword)
    ));
    assert!(a.reprendre("rla_x", &bon.connexion, T0).await.is_err());
}
