//! Tests de la logique GUI (sans fenêtre Tauri).

use super::*;
use rackline_core::testing;

const MASTER: &str = "maitre-gui";

/// État déverrouillé sur une base jetable ; `None` sans MariaDB de test.
async fn state() -> Option<GuiState> {
    let path = testing::test_config(&testing::temp_dir("gui"), MASTER).await?;
    let s = GuiState::new(path);
    s.unlock(MASTER).await.unwrap();
    Some(s)
}

fn host_form(name: &str, category_id: Option<Id>) -> HostForm {
    HostForm {
        id: None,
        category_id,
        name: name.into(),
        address: "10.0.0.1".into(),
        port: 22,
        kind: "linux".into(),
        credential_id: None,
        ssh_key_id: None,
        notes: String::new(),
        public: None,
        public_name: String::new(),
        public_group: String::new(),
    }
}

const PRIV: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----\n";
const PUB: &str = "ssh-ed25519 AAAAC3Nza test@poste";

#[tokio::test]
async fn statut_sans_configuration() {
    let dir = testing::temp_dir("gui-vide");
    let s = GuiState::new(dir.join("config.toml"));
    let st = s.status().await;
    assert!(!st.configured);
    assert!(!st.unlocked);
    assert_eq!(st.hosts, 0);
    assert!(matches!(s.tree().await, Err(Error::Locked)));
    assert!(s.unlock("x").await.is_err());
}

#[tokio::test]
async fn premier_lancement() {
    let Some(url) = testing::server_url() else {
        return;
    };
    let parts = testing::parse_server_url(&url).unwrap();
    let name = testing::create_database().await.unwrap();
    let dir = testing::temp_dir("gui-setup");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    let s = GuiState::new(path.clone());
    let form = |master: &str, db: &str| SetupForm {
        host: parts.host.clone(),
        port: parts.port,
        user: parts.user.clone(),
        name: db.into(),
        db_password: parts.password.clone(),
        master: master.into(),
        tunnel: None,
    };
    assert!(matches!(
        s.setup(form("", &name)).await,
        Err(Error::Invalid(_))
    ));
    // Base inexistante : la configuration n'est pas conservée.
    assert!(s.setup(form("m", "rackline_absente_x")).await.is_err());
    assert!(!path.exists());
    s.setup(form("m", &name)).await.unwrap();
    let st = s.status().await;
    assert!(st.configured && st.unlocked);
    assert!(st.database.starts_with(&name));
    s.lock().await;
    let st = s.status().await;
    assert!(!st.unlocked);
    assert!(st.database.starts_with(&name));
}

#[tokio::test]
async fn hotes_et_categories() {
    let Some(s) = state().await else { return };
    let prod = s.create_category(None, "Prod").await.unwrap();
    let lab = s.create_category(None, "Lab").await.unwrap();
    let sub = s.create_category(Some(prod), "PVE").await.unwrap();

    let h = s.save_host(host_form("pve1", Some(sub))).await.unwrap();
    let mut f = host_form("pve1-bis", Some(sub));
    f.id = Some(h.id);
    f.kind = "proxmox".into();
    f.port = 2222;
    let h2 = s.save_host(f).await.unwrap();
    assert_eq!(h2.id, h.id);
    assert_eq!(h2.port, 2222);
    let mut bad = host_form("x", None);
    bad.kind = "amiga".into();
    assert!(s.save_host(bad).await.is_err());

    let d = s.host_detail(h.id).await.unwrap();
    assert_eq!(d.category_path.as_deref(), Some("Prod/PVE"));
    assert!(d.credential.is_none() && d.ssh_key.is_none() && d.fingerprints.is_empty());

    s.move_host(h.id, None).await.unwrap();
    assert_eq!(s.tree().await.unwrap().uncategorized.len(), 1);
    assert_eq!(s.status().await.hosts, 1);

    s.update_category(sub, "Proxmox", Some(lab)).await.unwrap();
    s.update_category(sub, "Proxmox 2", Some(lab))
        .await
        .unwrap();
    assert!(s.update_category(lab, "Lab", Some(sub)).await.is_err());
    s.shift_category(lab, -1).await.unwrap();
    let t = s.tree().await.unwrap();
    assert_eq!(t.roots[0].category.name, "Lab");
    assert_eq!(t.roots[0].children[0].category.name, "Proxmox 2");

    s.delete_category(prod).await.unwrap();
    s.delete_host(h.id).await.unwrap();
    assert!(s.host_detail(h.id).await.is_err());
}

#[tokio::test]
async fn coffre_et_fiche_complete() {
    let Some(s) = state().await else { return };
    assert!(matches!(
        s.add_credential(" ", "u", "p").await,
        Err(Error::Invalid(_))
    ));
    let c = s
        .add_credential("admin-lan", "root", "secret")
        .await
        .unwrap();
    let k = s.import_key("cle", PRIV, PUB).await.unwrap();

    let dir = testing::temp_dir("gui-cle");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("id_test");
    std::fs::write(&file, PRIV).unwrap();
    std::fs::write(dir.join("id_test.pub"), PUB).unwrap();
    let k2 = s
        .import_key("fichier", file.to_str().unwrap(), "")
        .await
        .unwrap();
    let other = dir.join("autre.pub");
    std::fs::write(&other, "ssh-rsa AAAAB autre").unwrap();
    let k3 = s
        .import_key("fichier2", file.to_str().unwrap(), other.to_str().unwrap())
        .await
        .unwrap();

    let v = s.vault().await.unwrap();
    assert_eq!(v.credentials.len(), 1);
    assert_eq!(v.credentials[0].username, "root");
    assert_eq!(v.keys.len(), 3);
    assert_eq!(v.keys[0].key_type, "ssh-ed25519");
    assert_eq!(v.keys[2].key_type, "ssh-rsa");

    let mut f = host_form("srv", None);
    f.credential_id = Some(c);
    f.ssh_key_id = Some(k);
    let h = s.save_host(f).await.unwrap();
    s.with_ws(async |ws| {
        ws.db
            .trust_host_key(h.id, "ssh-ed25519", "SHA256:abc")
            .await
    })
    .await
    .unwrap();
    let d = s.host_detail(h.id).await.unwrap();
    assert_eq!(d.credential.as_deref(), Some("admin-lan (root)"));
    assert_eq!(d.ssh_key.as_deref(), Some("cle"));
    assert_eq!(d.fingerprints, vec!["ssh-ed25519 SHA256:abc".to_owned()]);

    s.delete_host(h.id).await.unwrap();
    s.delete_credential(c).await.unwrap();
    for id in [k, k2, k3] {
        s.delete_key(id).await.unwrap();
    }
    let v = s.vault().await.unwrap();
    assert!(v.credentials.is_empty() && v.keys.is_empty());
}

#[test]
fn materiel_de_cle_invalide() {
    assert!(matches!(
        read_key_material(PRIV, ""),
        Err(Error::Invalid(_))
    ));
    assert!(read_key_material("/chemin/absent", "").is_err());
    let dir = testing::temp_dir("gui-pascle");
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("pas-une-cle");
    std::fs::write(&f, "bonjour").unwrap();
    assert!(matches!(
        read_key_material(f.to_str().unwrap(), PUB),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn chemin_personnel() {
    let home = std::env::var_os("HOME").unwrap();
    assert_eq!(expand_home("~/x"), Path::new(&home).join("x"));
    assert_eq!(expand_home("/etc/x"), PathBuf::from("/etc/x"));
}

#[tokio::test]
async fn reglages() {
    let Some(s) = state().await else { return };
    let mut r = s.settings().await.unwrap();
    assert!(!r.tunnel_enabled && !r.has_private_key);
    r.tunnel_enabled = true;
    assert!(matches!(
        s.save_settings(r.clone()).await,
        Err(Error::Invalid(_))
    ));
    r.private_key = "pas-une-cle".into();
    assert!(matches!(
        s.save_settings(r.clone()).await,
        Err(Error::Config(_))
    ));
    // Clé générée, mais le reste manque encore.
    r.private_key = "générer".into();
    assert!(matches!(
        s.save_settings(r.clone()).await,
        Err(Error::Config(_))
    ));
    let (_, pair) = rackline_core::tunnel::generate_keypair().unwrap();
    r.private_key = String::new();
    r.tunnel_address = " 10.8.0.2/32 ".into();
    r.peer_public_key = pair;
    r.endpoint = "vpn.example.net:51820".into();
    r.lock_after_minutes = 5;
    s.save_settings(r).await.unwrap();
    let mut r = s.settings().await.unwrap();
    assert!(r.tunnel_enabled && r.has_private_key && !r.has_preshared_key);
    assert_eq!(r.tunnel_address, "10.8.0.2/32");
    // Clé pré-partagée : mal formée refusée, puis enregistrée chiffrée.
    r.preshared_key = "courte".into();
    assert!(matches!(
        s.save_settings(r.clone()).await,
        Err(Error::Config(_))
    ));
    let (psk, _) = rackline_core::tunnel::generate_keypair().unwrap();
    r.preshared_key = psk.to_string();
    s.save_settings(r.clone()).await.unwrap();
    let r = s.settings().await.unwrap();
    assert!(r.has_preshared_key && r.preshared_key.is_empty());
    assert!(r.private_key.is_empty());
    assert_eq!(r.public_key.len(), 44);
    let st = s.status().await;
    assert_eq!(st.lock_after_minutes, 5);
    // Activé mais pas encore monté (au prochain déverrouillage).
    assert!(st.tunnel_enabled && !st.tunnel_mounted && !st.tunnel_up);
    // Le réglage est bien écrit sur disque.
    let cfg = Config::load(&s.config_path).unwrap();
    assert!(cfg.tunnel.enabled);
}

#[tokio::test]
async fn metriques_du_poste() {
    let dir = testing::temp_dir("gui-poste");
    let locked = GuiState::new(dir.join("config.toml"));
    assert!(matches!(locked.poste().await, Err(Error::Locked)));
    // Rien n'est relevé au démarrage (COM/OLE sous Windows).
    assert!(locked.monitor.lock().await.is_none());
    let Some(s) = state().await else { return };
    assert!(s.monitor.lock().await.is_none());
    let p = s.poste().await.unwrap();
    assert!(s.monitor.lock().await.is_some());
    s.poste().await.unwrap();
    assert!(p.threads >= 1 && p.mem_total > 0);
    assert!(!p.hostname.is_empty());
}

#[tokio::test]
async fn verrouillage_par_inactivite() {
    let Some(s) = state().await else { return };
    s.tree().await.unwrap();
    s.expire().await;
    assert!(matches!(s.tree().await, Err(Error::Locked)));
    assert!(!s.status().await.unlocked);

    // Délai 0 : jamais de verrouillage automatique.
    s.unlock(MASTER).await.unwrap();
    let mut r = s.settings().await.unwrap();
    r.lock_after_minutes = 0;
    s.save_settings(r).await.unwrap();
    s.expire().await;
    s.tree().await.unwrap();
}

/// Collecte la sortie des sessions pour les tests.
#[derive(Default)]
struct Collect {
    out: std::sync::Mutex<Vec<(u32, String)>>,
}

impl SessionSink for Collect {
    fn data(&self, id: u32, data: Vec<u8>) {
        self.out
            .lock()
            .unwrap()
            .push((id, String::from_utf8_lossy(&data).into_owned()));
    }

    fn closed(&self, id: u32, reason: String) {
        self.out.lock().unwrap().push((id, format!("[{reason}]")));
    }
}

impl Collect {
    async fn wait(&self, id: u32, needle: &str) {
        for _ in 0..250 {
            if self
                .out
                .lock()
                .unwrap()
                .iter()
                .any(|(i, s)| *i == id && s.contains(needle))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("« {needle} » jamais reçu sur la session {id}");
    }
}

#[tokio::test]
async fn sessions_ssh() {
    let Some(s) = state().await else { return };
    let srv = testing::ssh_server().await;
    let cred = s
        .add_credential("test", testing::SSH_USER, testing::SSH_PASSWORD)
        .await
        .unwrap();
    let mut f = host_form("srv", None);
    f.address = "127.0.0.1".into();
    f.port = srv.port;
    f.credential_id = Some(cred);
    let h = s.save_host(f).await.unwrap();
    let sink = Arc::new(Collect::default());

    let o = s.ssh_open(h.id, 80, 24, sink.clone()).await.unwrap();
    assert!(
        o.new_fingerprint
            .unwrap()
            .contains(&srv.host_key.fingerprint)
    );
    sink.wait(o.id, "bienvenue").await;
    s.ssh_write(o.id, b"pwd").unwrap();
    sink.wait(o.id, "pwd").await;
    s.ssh_resize(o.id, 132, 43).unwrap();
    sink.wait(o.id, "taille 132x43").await;
    assert_eq!(s.status().await.sessions, 1);

    // Verrouiller ne ferme pas la session ; en ouvrir une autre est refusé.
    s.lock().await;
    s.ssh_write(o.id, b"encore").unwrap();
    sink.wait(o.id, "encore").await;
    assert!(matches!(
        s.ssh_open(h.id, 80, 24, sink.clone()).await,
        Err(Error::Locked)
    ));
    s.unlock(MASTER).await.unwrap();

    // Deuxième session : empreinte déjà connue ; exit la termine.
    let o2 = s.ssh_open(h.id, 80, 24, sink.clone()).await.unwrap();
    assert_eq!(o2.new_fingerprint, None);
    s.ssh_write(o2.id, b"exit\r").unwrap();
    sink.wait(o2.id, "[session terminée (code 0)]").await;
    s.ssh_close(o2.id);
    s.ssh_close(o.id);
    sink.wait(o.id, "[session terminée]").await;
    s.ssh_close(o.id);
    assert!(matches!(s.ssh_write(o.id, b"x"), Err(Error::NotFound(_))));
    assert!(s.ssh_resize(o.id, 1, 1).is_err());
    assert_eq!(s.status().await.sessions, 0);

    // Empreinte changée, puis oubliée.
    s.with_ws(async |ws| ws.db.forget_host_keys(h.id).await)
        .await
        .unwrap();
    s.with_ws(async |ws| ws.db.trust_host_key(h.id, "ssh-ed25519", "SHA256:x").await)
        .await
        .unwrap();
    assert!(matches!(
        s.ssh_open(h.id, 80, 24, sink.clone()).await,
        Err(Error::HostKeyChanged(_))
    ));
    s.forget_host_keys(h.id).await.unwrap();
    let o3 = s.ssh_open(h.id, 80, 24, sink.clone()).await.unwrap();
    assert!(o3.new_fingerprint.is_some());
    s.ssh_close(o3.id);
}

#[tokio::test]
async fn metriques_d_un_hote() {
    let Some(s) = state().await else { return };
    let srv = testing::ssh_server().await;
    let cred = s
        .add_credential("test", testing::SSH_USER, testing::SSH_PASSWORD)
        .await
        .unwrap();
    let mut f = host_form("rb", None);
    f.address = "127.0.0.1".into();
    f.port = srv.port;
    f.kind = "routeros".into();
    f.credential_id = Some(cred);
    let h = s.save_host(f).await.unwrap();
    let m = s.host_metrics(h.id).await.unwrap();
    assert_eq!(m.model.as_deref(), Some("RB5009UG+S+"));
    assert_eq!(m.cpu, Some(3.0));
    // Empreinte enregistrée au premier relevé.
    assert_eq!(s.host_detail(h.id).await.unwrap().fingerprints.len(), 1);
    s.lock().await;
    assert!(matches!(s.host_metrics(h.id).await, Err(Error::Locked)));
}

#[tokio::test]
async fn tunnel_monte() {
    let Some(path) = testing::test_config(&testing::temp_dir("gui-wg"), MASTER).await else {
        return;
    };
    let peer = testing::wg_peer().await;
    testing::route_db_through(&path, MASTER, &peer);
    let s = GuiState::new(path);
    s.unlock(MASTER).await.unwrap();
    let st = s.status().await;
    assert!(st.tunnel_mounted && st.tunnel_up, "{st:?}");
    assert!(st.tunnel_handshake.unwrap() < 60);
    assert!(st.database.contains("10.66.0.1:3306"));
    s.lock().await;
    let st = s.status().await;
    assert!(st.tunnel_enabled && !st.tunnel_mounted);
}

#[tokio::test]
async fn transferts_sftp() {
    if testing::sftp_server_bin().is_none() {
        return;
    }
    let Some(s) = state().await else { return };
    let srv = testing::ssh_server().await;
    std::fs::write(srv.sftp_root.join("motd"), "salut").unwrap();
    let cred = s
        .add_credential("test", testing::SSH_USER, testing::SSH_PASSWORD)
        .await
        .unwrap();
    let mut f = host_form("srv", None);
    f.address = "127.0.0.1".into();
    f.port = srv.port;
    f.credential_id = Some(cred);
    let h = s.save_host(f).await.unwrap();
    let dl = testing::temp_dir("gui-dl");
    std::fs::create_dir_all(&dl).unwrap();
    *s.download_dir.lock().unwrap() = dl.clone();

    let o = s.sftp_open(h.id).await.unwrap();
    assert!(o.new_fingerprint.is_some());
    let home = o.home.clone();
    let l = s.sftp_list(o.id, &home).await.unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].name, "motd");

    let local = s
        .sftp_download(o.id, &format!("{home}/motd"))
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "salut");
    assert!(local.starts_with(dl.to_str().unwrap()));
    assert!(s.sftp_download(o.id, "/").await.is_err());

    s.sftp_upload(o.id, &home, "envoi.txt", b"gui")
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(srv.sftp_root.join("envoi.txt")).unwrap(),
        "gui"
    );
    assert!(s.sftp_upload(o.id, &home, "a/b", b"x").await.is_err());
    assert!(s.sftp_upload(o.id, &home, "", b"x").await.is_err());
    s.sftp_mkdir(o.id, &format!("{home}/d")).await.unwrap();
    s.sftp_rename(
        o.id,
        &format!("{home}/envoi.txt"),
        &format!("{home}/d/e.txt"),
    )
    .await
    .unwrap();
    assert!(srv.sftp_root.join("d/e.txt").exists());
    s.sftp_remove(o.id, &format!("{home}/d/e.txt"), false)
        .await
        .unwrap();
    s.sftp_remove(o.id, &format!("{home}/d"), true)
        .await
        .unwrap();

    // Verrouillé : la session reste, mais aucune opération.
    s.lock().await;
    assert!(matches!(s.sftp_list(o.id, &home).await, Err(Error::Locked)));
    s.unlock(MASTER).await.unwrap();
    assert_eq!(s.sftp_list(o.id, &home).await.unwrap().len(), 1);
    s.sftp_close(o.id).await;
    assert!(matches!(
        s.sftp_list(o.id, &home).await,
        Err(Error::NotFound(_))
    ));
    std::fs::remove_dir_all(dl).unwrap();
}

#[tokio::test]
async fn importer_des_hotes() {
    let Some(s) = state().await else { return };
    let dir = testing::temp_dir("gui-import");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config"),
        "Host lab1\n HostName 10.2.0.1\n Port 2201\n",
    )
    .unwrap();
    std::fs::write(dir.join("vide"), "").unwrap();
    let p = |n: &str| dir.join(n).display().to_string();
    assert!(s.import_hosts("putty", &p("config"), None).await.is_err());
    assert!(
        s.import_hosts("~/.ssh/config", &p("absent"), None)
            .await
            .is_err()
    );
    assert!(
        s.import_hosts("~/.ssh/config", &p("vide"), None)
            .await
            .is_err()
    );
    let cat = s.create_category(None, "Import").await.unwrap();
    let r = s
        .import_hosts("~/.ssh/config", &p("config"), Some(cat))
        .await
        .unwrap();
    assert_eq!(r.created, ["lab1"]);
    let tree = s.tree().await.unwrap();
    let h = &tree.roots[0].hosts[0];
    assert_eq!((h.name.as_str(), h.port), ("lab1", 2201));
    s.lock().await;
    assert!(matches!(
        s.import_hosts("~/.ssh/config", &p("config"), None).await,
        Err(Error::Locked)
    ));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn commandes_groupees() {
    let Some(s) = state().await else { return };
    let srv = testing::ssh_server().await;
    let cred = s
        .add_credential("test", testing::SSH_USER, testing::SSH_PASSWORD)
        .await
        .unwrap();
    let mut ids = Vec::new();
    for (name, port) in [("a", srv.port), ("ferme", 1)] {
        let mut f = host_form(name, None);
        f.address = "127.0.0.1".into();
        f.port = port;
        f.credential_id = Some(cred);
        ids.push(s.save_host(f).await.unwrap().id);
    }
    assert!(!s.batch_needs_confirmation("uptime"));
    assert!(s.batch_needs_confirmation("reboot"));
    assert!(matches!(
        s.batch_start(&ids, "  ", 4, 30).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        s.batch_start(&[], "uptime", 4, 30).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(s.batch_state(999, None), Err(Error::NotFound(_))));

    let id = s.batch_start(&ids, "echo salut", 2, 30).await.unwrap();
    let mut v = s.batch_state(id, Some(ids[0])).unwrap();
    for _ in 0..250 {
        if v.finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        v = s.batch_state(id, Some(ids[0])).unwrap();
    }
    assert!(v.finished);
    assert_eq!((v.ok, v.failed, v.unreachable), (1, 0, 1));
    assert_eq!(v.command, "echo salut");
    assert_eq!(v.timeout, "30 s");
    let a = &v.hosts[0];
    assert_eq!((a.state, a.code), ("ok", Some(0)));
    assert_eq!(a.output.as_deref(), Some("salut\n"));
    assert_eq!(a.last_line, "salut");
    assert_eq!(v.hosts[1].state, "unreachable");
    assert!(v.hosts[1].output.is_none());

    // Enregistrer les sorties.
    let dl = testing::temp_dir("gui-batch");
    std::fs::create_dir_all(&dl).unwrap();
    *s.download_dir.lock().unwrap() = dl.clone();
    let path = s.batch_save(id).unwrap();
    assert!(
        std::fs::read_to_string(path)
            .unwrap()
            .contains("===== a (code 0)")
    );
    *s.download_dir.lock().unwrap() = dl.join("absent");
    assert!(s.batch_save(id).is_err());
    assert!(s.batch_save(999).is_err());

    // Relancer les échecs : seule « ferme » repart.
    let id2 = s.batch_rerun(id).await.unwrap();
    let v2 = s.batch_state(id2, None).unwrap();
    assert_eq!(v2.hosts.len(), 1);
    assert_eq!(v2.hosts[0].name, "ferme");
    assert!(s.batch_rerun(999).await.is_err());

    // Code d'erreur.
    let id3 = s.batch_start(&ids[..1], "fail", 1, 30).await.unwrap();
    let mut v3 = s.batch_state(id3, None).unwrap();
    for _ in 0..250 {
        if v3.finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        v3 = s.batch_state(id3, None).unwrap();
    }
    assert_eq!((v3.hosts[0].state, v3.hosts[0].code), ("failed", Some(3)));
    // Pas d'échec : rien à relancer.
    let ok = s.batch_start(&ids[..1], "echo x", 1, 30).await.unwrap();
    for _ in 0..250 {
        if s.batch_state(ok, None).unwrap().finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(matches!(s.batch_rerun(ok).await, Err(Error::Invalid(_))));
    // En cours : visible comme tel.
    let slow = s.batch_start(&ids[..1], "sleep 9", 1, 30).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let vs = s.batch_state(slow, None).unwrap();
    assert!(!vs.finished);
    assert!(matches!(vs.hosts[0].state, "running" | "queued"));

    for b in [id, id2, id3, ok, slow] {
        s.batch_close(b);
    }
    assert!(s.batch_state(id, None).is_err());
    // Verrouillé : pas de lancement.
    s.lock().await;
    assert!(matches!(
        s.batch_start(&ids, "uptime", 1, 30).await,
        Err(Error::Locked)
    ));
}

#[tokio::test]
async fn sauvegarde_chiffree() {
    use rackline_core::backup::{Contents, Mode};
    let Some(s) = state().await else { return };
    let dir = testing::temp_dir("gui-rlbak");
    std::fs::create_dir_all(&dir).unwrap();
    *s.download_dir.lock().unwrap() = dir.clone();
    s.save_host(host_form("bak1", None)).await.unwrap();

    let info = s.backup_info().await.unwrap();
    assert_eq!(info.counts.hosts, 1);
    assert!(info.default_path.ends_with(".rlbak"));
    assert!(info.default_path.starts_with(&dir.display().to_string()));

    assert!(
        s.backup_export("  ", Contents::ALL, "mot-de-passe")
            .await
            .is_err()
    );
    let path = info.default_path.clone();
    let summary = s
        .backup_export(&path, Contents::ALL, "mot-de-passe")
        .await
        .unwrap();
    assert_eq!(summary, "1 hôte");

    assert!(
        s.backup_inspect("", "mot-de-passe", Mode::Merge)
            .await
            .is_err()
    );
    assert!(
        s.backup_inspect(&path, "mauvais", Mode::Merge)
            .await
            .is_err()
    );
    let p = s
        .backup_inspect(&path, "mot-de-passe", Mode::Merge)
        .await
        .unwrap();
    assert_eq!(p.contents, "1 hôte");
    assert_eq!(p.preview, "1 hôte déjà présent, laissé tel quel");
    assert!(!p.origin.is_empty() && p.created.contains(" à "));

    let done = s
        .backup_restore(&path, "mot-de-passe", Mode::Replace)
        .await
        .unwrap();
    assert_eq!(done, "existant remplacé : 1 hôte · + 1 hôte");
    assert!(
        s.backup_restore(&path, "mauvais", Mode::Merge)
            .await
            .is_err()
    );

    // Coffre verrouillé : refusé.
    s.lock().await;
    assert!(s.backup_info().await.is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn mode_hors_ligne() {
    use rackline_core::cache::{CACHE_TTL, EventKind, Link, LinkState, now};
    let dir = testing::temp_dir("gui-link");
    let locked = GuiState::new(dir.join("config.toml"));
    assert!(matches!(locked.link().await, Err(Error::Locked)));
    assert!(matches!(locked.link_retry().await, Err(Error::Locked)));
    let Some(s) = state().await else { return };
    let h = s.save_host(host_form("web", None)).await.unwrap();
    let v = s.link_retry().await.unwrap();
    assert!(v.link.is_online() && v.alerts.is_empty() && v.next_probe.is_none());
    assert!(v.cache_taken > 0 && v.now >= v.cache_taken);
    // La base tombe : lectures depuis le cache, modifications refusées.
    s.inner.lock().await.ws.as_ref().unwrap().db.close().await;
    assert_eq!(s.tree().await.unwrap().uncategorized.len(), 1);
    assert_eq!(s.host_detail(h.id).await.unwrap().host.name, "web");
    let v = s.link().await.unwrap();
    assert!(matches!(v.link, LinkState::Cached { .. }));
    assert_eq!(v.alerts.len(), 1);
    assert_eq!(v.alerts[0].kind, EventKind::Down);
    assert!(v.next_probe.is_some());
    assert!(matches!(
        s.save_host(host_form("db", None)).await,
        Err(Error::Offline(_))
    ));
    assert!(matches!(s.delete_host(h.id).await, Err(Error::Offline(_))));
    let v = s.link_retry().await.unwrap();
    assert!(v.alerts.is_empty() && v.journal.len() == 1);
    // Cache expiré.
    let n = now();
    s.inner
        .lock()
        .await
        .ws
        .as_ref()
        .unwrap()
        .set_link(Link::offline(n, n - CACHE_TTL - 1, "x"));
    let v = s.link().await.unwrap();
    assert!(matches!(v.link, LinkState::Expired { .. }));
    assert!(matches!(s.tree().await, Err(Error::Offline(_))));
}

/// Premier lancement : essai de la configuration ; écran de verrouillage :
/// réglages du tunnel avec le seul coffre local.
#[tokio::test]
async fn tunnel_sans_la_base() {
    use rackline_core::config::TunnelInput;
    let Some(base) = testing::server_url() else {
        return;
    };
    let parts = testing::parse_server_url(&base).unwrap();
    let name = testing::create_database().await.unwrap();
    let dir = testing::temp_dir("gui-tunnel");
    let s = GuiState::new(dir.join("config.toml"));
    let (_, peer) = rackline_core::tunnel::generate_keypair().unwrap();
    let mut form = SetupForm {
        host: parts.host.clone(),
        port: parts.port,
        user: parts.user.clone(),
        name,
        db_password: parts.password.clone(),
        master: "m".into(),
        tunnel: Some(TunnelInput {
            enabled: true,
            address: "10.66.0.3".into(),
            peer_public_key: peer,
            endpoint: "127.0.0.1:9".into(),
            allowed_ips: "10.66.0.9/32".into(),
            keepalive: 25,
            private_key: String::new(),
            preshared_key: String::new(),
        }),
    };
    // Tunnel activé sans clé : refusé avant tout essai.
    assert!(matches!(
        s.setup_test(form.clone()).await,
        Err(Error::Invalid(_))
    ));
    form.tunnel.as_mut().unwrap().private_key = "générer".into();
    let msg = s.setup_test(form.clone()).await.unwrap();
    assert!(msg.contains("MariaDB"), "{msg}");
    assert!(!s.config_path.exists(), "l'essai n'écrit rien");
    s.setup(form).await.unwrap();
    s.lock().await;
    // Écran de verrouillage : coffre local seulement.
    assert!(matches!(
        s.local_tunnel("faux").await,
        Err(Error::BadPassword)
    ));
    let t = s.local_tunnel("m").await.unwrap();
    assert!(t.tunnel.enabled && t.has_private_key && !t.public_key.is_empty());
    assert!(!t.has_preshared_key);
    let mut input = t.tunnel;
    input.enabled = false;
    let (psk, _) = rackline_core::tunnel::generate_keypair().unwrap();
    input.preshared_key = psk.to_string();
    s.save_local_tunnel("m", input).await.unwrap();
    assert!(s.status().await.unlocked);
    let c = Config::load(&s.config_path).unwrap();
    assert!(!c.tunnel.enabled && c.tunnel.preshared_key.is_some());
    assert!(s.local_tunnel("m").await.unwrap().has_preshared_key);
}

#[tokio::test]
async fn page_de_statut() {
    use rackline_core::statut::{NewProbe, ProbeKind, Settings};
    let Some(s) = state().await else { return };
    let mut f = host_form("pve1", None);
    f.public = Some(true);
    f.public_group = "Infrastructure".into();
    let h = s.save_host(f).await.unwrap();
    let d = s.host_detail(h.id).await.unwrap();
    let p = d.public.unwrap();
    assert_eq!(p.public_name, "pve1", "nom vide : nom de l'hôte");
    assert_eq!(p.public_group, "Infrastructure");
    assert_eq!(s.status().await.public_hosts, 1);
    // Champ absent : publication inchangée ; false : retirée.
    let mut f = host_form("pve1", None);
    f.id = Some(h.id);
    s.save_host(f.clone()).await.unwrap();
    assert_eq!(s.status().await.public_hosts, 1);
    f.public = Some(false);
    s.save_host(f).await.unwrap();
    assert!(s.host_detail(h.id).await.unwrap().public.is_none());
    s.save_host(host_form("acme-db1", None)).await.unwrap();

    let v = s.status_page().await.unwrap();
    assert_eq!(v.settings, Settings::default());
    assert_eq!(v.hosts.len(), 2);
    assert_eq!(v.hosts[0].name, "acme-db1");
    assert!(!v.hosts[1].public);
    assert_eq!(v.hosts[1].public_name, "pve1");

    let mut hosts = v.hosts.clone();
    hosts[1].public = true;
    hosts[1].public_name = "Proxmox 1".into();
    let settings = Settings {
        title: "Statut zerbaib.fr".into(),
        ..Settings::default()
    };
    s.save_status_page(settings.clone(), hosts.clone())
        .await
        .unwrap();
    let v = s.status_page().await.unwrap();
    assert_eq!(v.settings.title, "Statut zerbaib.fr");
    assert!(v.hosts[1].public && !v.hosts[0].public);
    assert_eq!(v.hosts[1].public_name, "Proxmox 1");
    let bad = Settings {
        interval_s: 1,
        ..settings
    };
    assert!(s.save_status_page(bad, hosts).await.is_err());

    let probe = NewProbe {
        name: "zerbaib.fr".into(),
        public_group: "Sites web".into(),
        kind: ProbeKind::Https,
        target: "https://zerbaib.fr".into(),
        ..Default::default()
    };
    let p = s.save_probe(None, probe.clone()).await.unwrap();
    let mut upd = probe.clone();
    upd.keyword = "RackLine".into();
    assert_eq!(
        s.save_probe(Some(p.id), upd).await.unwrap().keyword,
        "RackLine"
    );
    assert_eq!(s.status_page().await.unwrap().probes.len(), 1);
    // Le type arrive de la page en minuscules.
    let json: NewProbe = serde_json::from_str(
        r#"{"name":"SMTP","public_group":"","kind":"tcp","target":"mail.zerbaib.fr:587","expect_code":null,"keyword":"","timeout_s":5}"#,
    )
    .unwrap();
    assert_eq!(json.kind, ProbeKind::Tcp);
    s.delete_probe(p.id).await.unwrap();
    assert!(s.delete_probe(p.id).await.is_err());
}
