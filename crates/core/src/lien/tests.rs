use super::*;
use crate::model::NewHost;
use crate::testing;
use crate::workspace::Workspace;

const MDP: &str = "maitre";

/// Deux postes sur la même base, chacun sur son site, passerelles lancées
/// et annoncées.
struct Duo {
    a: Workspace,
    b: Workspace,
    pa: Passerelle,
    pb: Passerelle,
    _hub: testing::WgHub,
}

async fn annoncee(p: &Passerelle) -> Id {
    for _ in 0..100 {
        if let Some(s) = p.etat().site {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("pas d'annonce : {:?}", p.etat());
}

async fn duo() -> Option<Duo> {
    let pa = testing::test_config(&testing::temp_dir("lien-a"), MDP).await?;
    let pb = testing::autre_poste(&pa, "lien-b");
    let hub = testing::wg_hub(2).await;
    testing::regler_poste(&pa, MDP, "Principale", Some(&hub.clients[0]));
    testing::regler_poste(&pb, MDP, "Secondaire", Some(&hub.clients[1]));
    let mut a = Workspace::open(&pa, MDP).await.unwrap();
    let mut b = Workspace::open(&pb, MDP).await.unwrap();
    let pa = a.passerelle().await.unwrap().unwrap();
    let pb = b.passerelle().await.unwrap().unwrap();
    annoncee(&pa).await;
    annoncee(&pb).await;
    Some(Duo {
        a,
        b,
        pa,
        pb,
        _hub: hub,
    })
}

async fn hote(ws: &Workspace, nom: &str, port: u16, site: Option<Id>) -> Host {
    let cred = match ws
        .credentials()
        .await
        .unwrap()
        .iter()
        .find(|c| c.name == "c")
    {
        Some(c) => c.id,
        None => ws
            .db
            .create_credential(ws.key(), "c", testing::SSH_USER, testing::SSH_PASSWORD)
            .await
            .unwrap(),
    };
    ws.db
        .create_host(&NewHost {
            name: nom.into(),
            address: "127.0.0.1".into(),
            port,
            credential_id: Some(cred),
            site_id: site,
            ..Default::default()
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn chaque_site_joint_les_hotes_de_l_autre_par_wireguard() {
    let Some(d) = duo().await else { return };
    let (sa, sb) = (d.pa.etat().site.unwrap(), d.pb.etat().site.unwrap());
    assert_ne!(sa, sb);
    let srv = testing::ssh_server().await;

    // Ajouté depuis A pour le site de B : A y va par la passerelle de B.
    let chez_b = hote(&d.a, "pve2", srv.port, Some(sb)).await;
    let (adresse, port) = d.a.reach(&chez_b).await.unwrap();
    assert_eq!(adresse, "127.0.0.1");
    assert_ne!(port, srv.port, "passe par un port relié, pas en direct");
    let (mut shell, cle) = d.a.open_shell(&chez_b, 80, 24).await.unwrap();
    assert_eq!(cle.unwrap(), srv.host_key, "empreinte de l'hôte lui-même");
    assert_eq!(d.pb.etat().relais, 1);
    assert_eq!(d.pa.etat().relais, 0);

    // B, sur place, le joint en direct et connaît déjà son empreinte.
    assert_eq!(
        d.b.reach(&chez_b).await.unwrap(),
        ("127.0.0.1".to_owned(), srv.port)
    );
    let (_s, cle) = d.b.open_shell(&chez_b, 80, 24).await.unwrap();
    assert!(cle.is_none());

    // Et dans l'autre sens.
    let chez_a = hote(&d.b, "rb5009", srv.port, Some(sa)).await;
    let m = d.b.metrics_job(&chez_a).await.unwrap().await;
    assert!(m.is_ok(), "{m:?}");
    // Plusieurs connexions en même temps, comme une commande groupée.
    let jobs: Vec<_> = (0..6).map(|_| d.b.metrics_job(&chez_a)).collect();
    for j in jobs {
        j.await.unwrap().await.unwrap();
    }

    // La passerelle arrêtée ne coupe pas la session ouverte.
    d.pb.arreter().await;
    shell.write(b"coucou");
    let fin = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut vu = String::new();
    while !vu.contains("coucou") && tokio::time::Instant::now() < fin {
        if let Ok(Some(crate::ssh::ShellEvent::Data(x))) =
            tokio::time::timeout(Duration::from_secs(1), shell.events.recv()).await
        {
            vu.push_str(&String::from_utf8_lossy(&x));
        }
    }
    assert!(vu.contains("coucou"), "{vu}");
}

#[tokio::test]
async fn erreurs_expliquees() {
    let Some(d) = duo().await else { return };
    let (sa, sb) = (d.pa.etat().site.unwrap(), d.pb.etat().site.unwrap());
    // Hôte éteint sur l'autre site.
    let ferme = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let h = hote(&d.a, "eteint", ferme, Some(sb)).await;
    let e = d.a.reach(&h).await.unwrap_err().to_string();
    assert!(
        e.contains("injoignable depuis « Secondaire » : connexion refusée"),
        "{e}"
    );
    // Hôte sans site qui ne répond pas ici : essayé par l'autre site.
    let h =
        d.a.db
            .create_host(&NewHost {
                name: "nulle-part".into(),
                address: "nulle-part.invalid".into(),
                port: 22,
                ..Default::default()
            })
            .await
            .unwrap();
    let e = d.a.reach(&h).await.unwrap_err().to_string();
    assert!(e.contains("ni par les autres instances"), "{e}");

    // La passerelle refuse un hôte rattaché à un autre site que le sien.
    let h = hote(&d.a, "chez-a", ferme, Some(sa)).await;
    let ib = instance(&d.a, "Secondaire").await;
    let e = joindre(&d.a.chemin(&h).await.unwrap().relais.acces, &ib, h.id)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("autre site"), "{e}");
    assert!(d.a.essayer_instance(&ib).await.unwrap() < DELAI_LIEN);

    // Plus de signe de vie.
    d.a.db.vieillir_instance(&ib.uid, 3600).await.unwrap();
    let h = hote(&d.a, "h3", ferme, Some(sb)).await;
    let e = d.a.reach(&h).await.unwrap_err().to_string();
    assert!(
        e.contains("aucune instance RackLine en ligne sur « Secondaire »"),
        "{e}"
    );
}

async fn instance(ws: &Workspace, site: &str) -> Instance {
    let s = ws.sites().await.unwrap();
    let id = s.iter().find(|s| s.name == site).unwrap().id;
    let i = ws.instances().await.unwrap();
    i.into_iter().find(|i| i.site_id == id).unwrap()
}

#[tokio::test]
async fn sans_tunnel_et_reprise_apres_verrouillage() {
    let Some(pa) = testing::test_config(&testing::temp_dir("lien-lan"), MDP).await else {
        return;
    };
    let pb = testing::autre_poste(&pa, "lien-lan-b");
    testing::regler_poste(&pb, MDP, "Atelier", None);
    let a = Workspace::open(&pa, MDP).await.unwrap();
    let mut b = Workspace::open(&pb, MDP).await.unwrap();
    assert!(b.monture().is_none());
    let p = b.passerelle().await.unwrap().unwrap();
    annoncee(&p).await;
    // A n'a pas de site : pas de passerelle, mais il passe par les autres.
    let mut a = a;
    assert!(a.passerelle().await.unwrap().is_none());
    // L'espace de travail de B libéré (verrouillé), la passerelle continue.
    drop(b);
    let i = instance(&a, "Atelier").await;
    assert!(!i.addresses[0].starts_with(WG), "{:?}", i.addresses);
    let srv = testing::ssh_server().await;
    let h = hote(&a, "imprimante", srv.port, Some(i.site_id)).await;
    a.open_shell(&h, 80, 24).await.unwrap();

    // Port déjà pris : message clair.
    let mut c = crate::config::Config::load(&pa).unwrap();
    c.site.name = "Autre".into();
    c.site.port = p.port;
    c.save(&pa).unwrap();
    let mut a = Workspace::open(&pa, MDP).await.unwrap();
    let e = a.passerelle().await.unwrap_err().to_string();
    assert!(e.contains("indisponible"), "{e}");

    // Réglages.
    assert!(a.regler_site("x", 0).await.is_err());
    assert!(a.regler_site(&"x".repeat(101), 1).await.is_err());
    p.arreter().await;
    let mut b = Workspace::open(&pb, MDP).await.unwrap();
    b.regler_site("", 8487).await.unwrap();
    assert!(b.instances().await.unwrap().is_empty());
}

#[tokio::test]
async fn tunnel_repris_et_adresse_en_double() {
    let Some(pa) = testing::test_config(&testing::temp_dir("lien-dbl"), MDP).await else {
        return;
    };
    let pb = testing::autre_poste(&pa, "lien-dbl-b");
    let hub = testing::wg_hub(1).await;
    // Le même .conf sur les deux postes : l'erreur à expliquer.
    testing::regler_poste(&pa, MDP, "Un", Some(&hub.clients[0]));
    testing::regler_poste(&pb, MDP, "Deux", Some(&hub.clients[0]));
    let mut a = Workspace::open(&pa, MDP).await.unwrap();
    let m = a.monture().unwrap();
    let encore = Workspace::open_avec(&pa, MDP, Some(m.clone()))
        .await
        .unwrap();
    assert_eq!(
        format!("{:?}", encore.monture().unwrap()),
        format!("{m:?}"),
        "même tunnel"
    );
    let p1 = a.passerelle().await.unwrap().unwrap();
    annoncee(&p1).await;
    let mut c = crate::config::Config::load(&pb).unwrap();
    c.site.port = p1.port;
    c.save(&pb).unwrap();
    // Même adresse et même port annoncés : détecté à l'annonce.
    a.db.announce_instance(
        "autre",
        "Deux",
        "pi",
        &[format!("wg:10.77.0.2:{}", p1.port)],
    )
    .await
    .unwrap();
    p1.arreter().await;
    a.config.site.port = c.site.port;
    let p2 = a.passerelle().await.unwrap().unwrap();
    annoncee(&p2).await;
    assert!(p2.etat().erreur.unwrap().contains("même adresse WireGuard"));
    let i = instance(&a, "Deux").await;
    let e = a.essayer_instance(&i).await.unwrap_err().to_string();
    assert!(e.contains("même adresse WireGuard"), "{e}");
}

#[tokio::test]
async fn refuse_les_inconnus() {
    let Some(d) = duo().await else { return };
    let port = d.pb.port;
    let ouvrir = || async { TcpStream::connect(("127.0.0.1", port)).await.unwrap() };
    // Mauvaise clé : ni l'un ni l'autre ne s'accepte.
    let (_, autre) =
        crate::vault::VaultMeta::create(b"x", crate::vault::KdfParams::insecure_for_tests())
            .unwrap();
    let mut s = ouvrir().await;
    let e = demander(&mut s, &autre, 1).await.unwrap_err().to_string();
    assert!(e.contains("même base"), "{e}");
    // Demandeur sans la clé, qui continue quand même : connexion fermée.
    let mut s = ouvrir().await;
    envoyer(&mut s, &[MAGIE.as_slice(), &[7; DEFI]].concat())
        .await
        .unwrap();
    let r = recevoir(&mut s, 512).await.unwrap();
    envoyer(
        &mut s,
        &sceller(
            &autre,
            &[&r[..DEFI], &[7; DEFI], &1i64.to_be_bytes()],
            AAD_DEMANDE,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert!(recevoir(&mut s, 512).await.is_err());
    // Autre protocole, trame trop longue.
    for data in [b"\x00\x04ABCD".as_slice(), b"GET / HTTP/1.1\r\n\r\n"] {
        let mut s = ouvrir().await;
        s.write_all(data).await.unwrap();
        assert!(recevoir(&mut s, 512).await.is_err());
    }
    // Hôte absent de la base.
    let mut s = ouvrir().await;
    let e = demander(&mut s, d.a.key(), 9999)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("hôte 9999"), "{e}");
}

#[tokio::test]
async fn en_direct_d_abord_et_base_en_panne() {
    let Some(d) = duo().await else { return };
    let (sa, sb) = (d.pa.etat().site.unwrap(), d.pb.etat().site.unwrap());
    let Some(ip) = adresse_locale(&("127.0.0.1".into(), 1)).await else {
        return;
    };
    let l = TcpListener::bind((ip, 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    let creer = async |nom: &str, site| {
        d.a.db
            .create_host(&NewHost {
                name: nom.into(),
                address: ip.to_string(),
                port,
                site_id: site,
                ..Default::default()
            })
            .await
            .unwrap()
    };
    // Sans site ou du site de ce poste, et il répond : en direct. La
    // réponse est retenue (second appel).
    for h in [creer("libre", None).await, creer("ici", Some(sa)).await] {
        for _ in 0..2 {
            assert_eq!(d.a.reach(&h).await.unwrap(), (ip.to_string(), port));
        }
    }
    assert!(!format!("{:?}", d.a).contains("maitre"));

    // Port relié : plusieurs clients d'affilée, puis une nouvelle demande
    // garde le même port.
    let srv = testing::ssh_server().await;
    let h = hote(&d.a, "pve2", srv.port, Some(sb)).await;
    let (_, relie) = d.a.reach(&h).await.unwrap();
    for _ in 0..3 {
        let mut s = TcpStream::connect(("127.0.0.1", relie)).await.unwrap();
        let mut b = [0u8; 4];
        s.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"SSH-");
    }
    assert_eq!(d.a.reach(&h).await.unwrap().1, relie);

    // La base tombe côté B : la passerelle relaie avec les hôtes qu'elle
    // connaît, et le dit dans son état à la prochaine annonce.
    let service = |db: Db, hotes: Vec<Host>| Service {
        etat: Arc::new(Mutex::new(EtatPasserelle {
            site: Some(sb),
            ..Default::default()
        })),
        hotes: RwLock::new(hotes.clone()),
        annoncer: Notify::new(),
        places: Arc::new(Semaphore::new(1)),
        d: Depart {
            site: d.b.config.site.clone(),
            cle: d.b.key().clone(),
            db,
            tunnel: None,
            base: ("127.0.0.1".into(), 1),
            relais: ("127.0.0.1".into(), 1),
            hotes,
        },
    };
    d.b.db.close().await;
    let s = service(d.b.db.clone(), vec![h.clone()]);
    assert!(s.ouvrir(h.id).await.is_ok());
    assert!(s.ouvrir(9999).await.is_err());
    assert!(s.annoncer(1).await.is_err());
}

/// Postes qui ne peuvent parler qu'au serveur de la base : tout passe par
/// le service relais installé dessus.
#[tokio::test]
async fn par_le_service_relais() {
    let Some(pa) = testing::test_config(&testing::temp_dir("relais-a"), MDP).await else {
        return;
    };
    let pb = testing::autre_poste(&pa, "relais-b");
    let (adresse, tache) = testing::relayeur(0).await;
    // Deux serveurs WireGuard : aucun paquet ne passe d'un poste à l'autre.
    let (h1, h2) = (testing::wg_hub(1).await, testing::wg_hub(2).await);
    for (p, site, client) in [(&pa, "Un", &h1.clients[0]), (&pb, "Deux", &h2.clients[1])] {
        testing::regler_poste(p, MDP, site, Some(client));
        let mut c = crate::config::Config::load(p).unwrap();
        c.site.relais = adresse.clone();
        c.save(p).unwrap();
    }
    let mut a = Workspace::open(&pa, MDP).await.unwrap();
    let mut b = Workspace::open(&pb, MDP).await.unwrap();
    let ga = a.passerelle().await.unwrap().unwrap();
    let gb = b.passerelle().await.unwrap().unwrap();
    annoncee(&ga).await;
    annoncee(&gb).await;
    let par_relais = async |ws: &Workspace, site: &str| {
        for _ in 0..300 {
            let i = instance(ws, site).await;
            if i.addresses[0] == PAR_RELAIS {
                return i;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("relais pas annoncé")
    };
    let deux = par_relais(&a, "Deux").await;
    let un = par_relais(&b, "Un").await;
    assert!(ga.etat().par_relais && gb.etat().par_relais);

    let srv = testing::ssh_server().await;
    let chez_b = hote(&a, "pve2", srv.port, Some(deux.site_id)).await;
    let chez_a = hote(&a, "rb5009", srv.port, Some(un.site_id)).await;
    let (_sa, cle) = a.open_shell(&chez_b, 80, 24).await.unwrap();
    assert_eq!(cle.unwrap(), srv.host_key);
    let (_sb, _) = b.open_shell(&chez_a, 80, 24).await.unwrap();
    assert_eq!((ga.etat().relais, gb.etat().relais), (1, 1));
    // Plusieurs appels en même temps.
    let essais = (0..8).map(|_| a.essayer_instance(&deux));
    for r in futures_ensemble(essais).await {
        r.unwrap();
    }

    // Instance inconnue du relais, puis relais arrêté.
    let mut absente = deux.clone();
    absente.uid = "0".repeat(32);
    absente.addresses.truncate(1);
    let e = a.essayer_instance(&absente).await.unwrap_err().to_string();
    assert!(e.contains("pas connectée au relais"), "{e}");
    absente.uid = "court".into();
    assert!(a.essayer_instance(&absente).await.is_err());
    tache.abort();
    let _ = tache.await;
    let mut i = deux.clone();
    i.addresses.truncate(1);
    let e = a.essayer_instance(&i).await.unwrap_err().to_string();
    assert!(e.contains("relais"), "{e}");
}

async fn futures_ensemble<T>(f: impl Iterator<Item = impl Future<Output = T>>) -> Vec<T> {
    let mut v: Vec<_> = f.map(Box::pin).collect();
    let mut r: Vec<Option<T>> = v.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut fini = true;
        for (f, r) in v.iter_mut().zip(&mut r) {
            if r.is_none() {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(x) => *r = Some(x),
                    std::task::Poll::Pending => fini = false,
                }
            }
        }
        if fini {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    r.into_iter().flatten().collect()
}

#[tokio::test]
async fn relais_sans_confiance() {
    let (adresse, _t) = testing::relayeur(0).await;
    let ouvrir = || async { TcpStream::connect(&adresse).await.unwrap() };
    let uid = relayeur::numero(&"a".repeat(32)).unwrap();
    let (s1, s2): (Salon, Salon) = ([1; 32], [2; 32]);
    let mut e = ouvrir().await;
    relayeur::se_presenter(&mut e, Role::Ecoute, &s1, &uid)
        .await
        .unwrap();
    // Battement rendu.
    e.write_u8(relayeur::BAT).await.unwrap();
    assert_eq!(e.read_u8().await.unwrap(), relayeur::BAT);
    // Un autre salon (autre base) ne voit pas cette instance.
    let mut s = ouvrir().await;
    assert!(
        relayeur::se_presenter(&mut s, Role::Appel, &s2, &uid)
            .await
            .is_err()
    );
    // Réponse à un appel qui n'existe pas.
    let mut s = ouvrir().await;
    assert!(
        relayeur::se_presenter(&mut s, Role::Reponse, &s1, &uid)
            .await
            .is_err()
    );
    // Protocole inconnu : fermé.
    for debut in *b"XR" {
        let mut s = ouvrir().await;
        let mut p = [b'?'; 69];
        p[..4].copy_from_slice(&[debut, b'L', b'R', b'1']);
        s.write_all(&p).await.unwrap();
        assert!(s.read_u8().await.is_err());
    }
    // La même instance se reconnecte : l'ancienne écoute est fermée.
    let mut e2 = ouvrir().await;
    relayeur::se_presenter(&mut e2, Role::Ecoute, &s1, &uid)
        .await
        .unwrap();
    assert!(e.read_u8().await.is_err());
    // Passerelle qui ne répond pas à l'appel.
    let mut s = ouvrir().await;
    let err = relayeur::se_presenter(&mut s, Role::Appel, &s1, &uid)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("ne répond pas au relais"), "{err}");
}
