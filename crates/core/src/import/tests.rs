use super::*;
use crate::testing;

const SSH_CONFIG: &str = "# Mes serveurs
Host *
    ServerAliveInterval 30

Host pve1 pve1.lan
    HostName 10.0.10.5
    User root
    IdentityFile ~/.ssh/id_pve
    IdentityFile ~/.ssh/autre

Host rb5009
  Hostname=192.168.88.1
  Port 2222
  User \"admin\"

Host bastion-*
    User jump

Match host *.lan
    User ignored

Host saut
    ProxyJump bastion
Port 22
";

#[test]
fn lire_ssh_config() {
    let h = parse_ssh_config(SSH_CONFIG);
    assert_eq!(h.len(), 3, "{h:?}");
    assert_eq!(h[0].name, "pve1");
    assert_eq!(h[0].address, "10.0.10.5");
    assert_eq!(h[0].port, 22);
    assert_eq!(h[0].user.as_deref(), Some("root"));
    assert_eq!(h[0].identity_file.as_deref(), Some("~/.ssh/id_pve"));
    assert_eq!(h[1].name, "rb5009");
    assert_eq!(h[1].address, "192.168.88.1");
    assert_eq!(h[1].port, 2222);
    assert_eq!(h[1].user.as_deref(), Some("admin"));
    assert_eq!(h[2].name, "saut");
    assert_eq!(h[2].address, "saut");
    assert!(h[2].notes.contains("ProxyJump bastion"));
    assert!(parse_ssh_config("").is_empty());
    assert!(parse_ssh_config("User orphelin\nHost\n").is_empty());
}

const MREMOTENG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Connections Name="Connections" FullFileEncryption="false" ConfVersion="2.6">
  <Node Name="Homelab" Type="Container">
    <Node Name="Réseau" Type="Container">
      <Node Name="crs326" Type="Connection" Hostname="192.168.88.2" Port="22" Username="admin" Protocol="SSH2" Descr="Switch cœur" Password="xxxx" />
      <Node Name="nas-rdp" Type="Connection" Hostname="192.168.1.20" Port="3389" Protocol="RDP" />
    </Node>
    <Node Name="pve2" Type="Connection" Hostname="" Port="abc" Username=" " Protocol="SSH1" />
  </Node>
  <Node Name="vps" Type="Connection" Hostname="203.0.113.7" Port="2200" Protocol="SSH2" />
  <Node Name="" Type="Connection" Hostname="x" Protocol="SSH2" />
</Connections>"#;

#[test]
fn lire_mremoteng() {
    let h = parse_mremoteng(MREMOTENG).unwrap();
    assert_eq!(h.len(), 3, "{h:?}");
    assert_eq!(h[0].name, "crs326");
    assert_eq!(h[0].group.as_deref(), Some("Homelab/Réseau"));
    assert_eq!(h[0].user.as_deref(), Some("admin"));
    assert_eq!(h[0].notes, "Switch cœur");
    assert_eq!(h[1].name, "pve2");
    assert_eq!(h[1].address, "pve2");
    assert_eq!(h[1].port, 22);
    assert_eq!(h[1].user, None);
    assert_eq!(h[1].group.as_deref(), Some("Homelab"));
    assert_eq!(h[2].name, "vps");
    assert_eq!(h[2].port, 2200);
    assert_eq!(h[2].group, None);

    assert!(parse_mremoteng("pas du xml").is_err());
    assert!(parse_mremoteng("<Autre/>").is_err());
    let chiffre = parse_mremoteng(r#"<Connections FullFileEncryption="true">xx</Connections>"#);
    assert!(chiffre.unwrap_err().to_string().contains("chiffré"));
}

#[test]
fn sources() {
    assert_eq!(Source::parse("~/.ssh/config").unwrap(), Source::SshConfig);
    assert_eq!(Source::parse("mRemoteNG").unwrap(), Source::MRemoteNg);
    assert!(Source::parse("putty").is_err());
    assert_eq!(Source::SshConfig.default_path(), "~/.ssh/config");
    assert!(Source::MRemoteNg.default_path().ends_with(".xml"));
    assert_eq!(expand_home("/etc/x"), PathBuf::from("/etc/x"));
    assert!(expand_home("~/x").ends_with("x"));
    assert!(!expand_home("~/x").starts_with("~"));
}

#[tokio::test]
async fn importer_dans_la_base() {
    let dir = testing::temp_dir("import");
    let Some(path) = testing::test_config(&dir, "maitre").await else {
        return;
    };
    let ws = Workspace::open(&path, "maitre").await.unwrap();
    let key = ws.key().clone();
    ws.db
        .create_credential(&key, "admin-net", "admin", "secret")
        .await
        .unwrap();
    let racine = ws.db.create_category(None, "Importés").await.unwrap().id;

    // Clé lisible (OpenSSH + .pub) et clé d'un autre format.
    let pem = testing::openssh_pem(&testing::ed25519_key());
    let pub_line = russh::keys::PrivateKey::from_openssh(pem.as_bytes())
        .unwrap()
        .public_key()
        .to_openssh()
        .unwrap();
    std::fs::write(dir.join("id_lab"), pem.as_bytes()).unwrap();
    std::fs::write(dir.join("id_lab.pub"), &pub_line).unwrap();
    std::fs::write(dir.join("id_rsa_pem"), "-----BEGIN RSA PRIVATE KEY-----").unwrap();
    let id_lab = dir.join("id_lab").display().to_string();
    let config = format!(
        "Host a\n HostName 10.0.0.1\n User admin\n IdentityFile {id_lab}\n\
         Host b\n HostName 10.0.0.2\n IdentityFile {id_lab}\n\
         Host c\n User inconnu\n IdentityFile {}\n\
         Host a\n HostName 10.9.9.9\n",
        dir.join("id_rsa_pem").display()
    );
    std::fs::write(dir.join("config"), &config).unwrap();
    let hosts = read(Source::SshConfig, &dir.join("config")).unwrap();
    let r = ws.import_hosts(&hosts, Some(racine)).await.unwrap();
    assert_eq!(r.created, ["a", "b", "c"]);
    assert_eq!(r.skipped, ["a"]);
    assert_eq!((r.keys, r.categories), (1, 0));
    assert_eq!(r.without_credential, ["c"]);
    assert!(r.summary().contains("3 hôte(s) importé(s)"));
    assert!(r.summary().contains("identifiant à associer : c"));

    let a = ws.db.host_by_name("a").await.unwrap();
    assert_eq!(a.category_id, Some(racine));
    assert!(a.credential_id.is_some() && a.ssh_key_id.is_some());
    let b = ws.db.host_by_name("b").await.unwrap();
    assert_eq!(b.ssh_key_id, a.ssh_key_id, "clé importée une seule fois");
    let c = ws.db.host_by_name("c").await.unwrap();
    assert!(c.notes.contains("Utilisateur importé : inconnu"));
    assert_eq!(c.ssh_key_id, None);

    // Un second import retrouve la clé et les catégories existantes.
    std::fs::write(dir.join("cons.xml"), MREMOTENG).unwrap();
    let hosts = read(Source::MRemoteNg, &dir.join("cons.xml")).unwrap();
    let r = ws.import_hosts(&hosts, None).await.unwrap();
    assert_eq!(r.created, ["crs326", "pve2", "vps"]);
    assert_eq!(r.categories, 2);
    let crs = ws.db.host_by_name("crs326").await.unwrap();
    assert!(crs.credential_id.is_some());
    assert_eq!(crs.notes, "Switch cœur");
    let tree = ws.tree().await.unwrap();
    assert!(tree.find_path("Homelab/Réseau").is_some());
    let again = ws.import_hosts(&hosts, None).await.unwrap();
    assert_eq!(
        (again.created.len(), again.skipped.len(), again.categories),
        (0, 3, 0)
    );

    let mut lone = hosts[0].clone();
    lone.name = "crs-bis".into();
    lone.identity_file = Some(id_lab);
    let r = ws.import_hosts(&[lone], None).await.unwrap();
    assert_eq!(
        (r.categories, r.keys),
        (0, 1),
        "clé déjà au coffre : retrouvée"
    );
    assert!(read(Source::SshConfig, &dir.join("absent")).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}
