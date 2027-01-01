use std::path::{Path, PathBuf};

use rackline_core::testing;

use super::service::{self, Plan, System};
use super::*;

#[test]
fn passwords() {
    let dir = testing::temp_dir("serve-mdp");
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("mdp");
    std::fs::write(&f, "secret\n").unwrap();
    assert_eq!(&*password_from(Some(&f), None).unwrap().unwrap(), "secret");
    assert!(password_from(None, None).unwrap().is_none());
    assert!(
        password_from(None, Some(dir.join("vide")))
            .unwrap()
            .is_none()
    );
    std::fs::write(dir.join(CREDENTIAL), "cred\r\n").unwrap();
    assert_eq!(
        &*password_from(None, Some(dir.clone())).unwrap().unwrap(),
        "cred"
    );
    std::fs::write(&f, "\n").unwrap();
    assert!(password_from(Some(&f), None).is_err());
    assert!(password_from(Some(&dir.join("absent")), None).is_err());
}

/// Faux système : journalise les commandes, racine dans un dossier
/// temporaire.
struct Fake {
    root: PathBuf,
    calls: Vec<String>,
    uid: &'static str,
    fail: Option<&'static str>,
}

impl System for Fake {
    fn run(
        &mut self,
        program: &str,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> anyhow::Result<String> {
        self.calls.push(format!(
            "{program} {}{}",
            args.join(" "),
            if input.is_some() { " <" } else { "" }
        ));
        if self.fail == Some(program) {
            anyhow::bail!("{program} absent");
        }
        Ok(match program {
            "id" => format!("{}\n", self.uid),
            "getent" => "hugo:x:1000:1000:Hugo:/home/hugo:/bin/bash\n".into(),
            _ => String::new(),
        })
    }

    fn root(&self) -> PathBuf {
        self.root.clone()
    }
}

fn fake(tag: &str) -> Fake {
    Fake {
        root: testing::temp_dir(tag),
        calls: Vec::new(),
        uid: "0",
        fail: None,
    }
}

// Chemins systemd : Linux seulement (l’installation refuse ailleurs).
#[cfg(unix)]
#[test]
fn systemd_unit() {
    let plan = Plan {
        kind: service::Kind::Serveur,
        user: "hugo".into(),
        exe: "/usr/bin/rl".into(),
        config: "/home/hugo/.config/rackline/config.toml".into(),
        listen: "127.0.0.1:8484".into(),
        encrypted: true,
    };
    let u = plan.unit();
    assert!(u.contains("User=hugo\n"));
    assert!(u.contains(
        "ExecStart=/usr/bin/rl serveur --ecoute 127.0.0.1:8484 --config /home/hugo/.config/rackline/config.toml\n"
    ));
    assert!(u.contains(
        "LoadCredentialEncrypted=rackline-maitre:/etc/credstore.encrypted/rackline-maitre\n"
    ));
    assert!(u.contains("ReadWritePaths=/home/hugo/.config/rackline\n"));
    let plain = Plan {
        encrypted: false,
        ..plan
    };
    assert!(
        plain
            .unit()
            .contains("LoadCredential=rackline-maitre:/etc/credstore/rackline-maitre\n")
    );
    assert_eq!(
        service::home_from_passwd("hugo:x:1000:1000::/home/hugo:/bin/bash"),
        Some(PathBuf::from("/home/hugo"))
    );
    assert_eq!(service::home_from_passwd("hugo:x:1000"), None);
    assert_eq!(service::home_from_passwd("a:x:1:1:::"), None);
}

// Chemins systemd : Linux seulement (l’installation refuse ailleurs).
#[cfg(unix)]
#[test]
fn target_user_checks() {
    let mut f = fake("svc-user");
    let (u, c) = service::target_user(&mut f, Some("hugo".into()), None).unwrap();
    assert_eq!(u, "hugo");
    assert_eq!(c, Path::new("/home/hugo/.config/rackline/config.toml"));
    let abs = Path::new("/srv/rl/config.toml");
    assert_eq!(
        service::target_user(&mut f, Some("hugo".into()), Some(abs))
            .unwrap()
            .1,
        abs
    );
    assert!(
        service::target_user(&mut f, Some("hugo".into()), Some(Path::new("rel.toml"))).is_err()
    );
    assert!(service::target_user(&mut f, Some("root".into()), None).is_err());
    assert!(service::target_user(&mut f, None, None).is_err());
    f.uid = "1000";
    let e = service::target_user(&mut f, Some("hugo".into()), None).unwrap_err();
    assert!(e.to_string().contains("sudo"));
}

#[test]
fn install_service() {
    let mut f = fake("svc-install");
    let plan = Plan {
        kind: service::Kind::Serveur,
        user: "hugo".into(),
        exe: "/usr/bin/rl".into(),
        config: "/home/hugo/.config/rackline/config.toml".into(),
        listen: "127.0.0.1:8484".into(),
        encrypted: true,
    };
    assert!(service::has_systemd_creds(&mut f));
    let done = service::install(&mut f, &plan, "secret").unwrap();
    assert_eq!(done.len(), 3);
    assert!(f.calls.iter().any(
        |c| c.starts_with("systemd-creds encrypt --name=rackline-maitre - ") && c.ends_with(" <")
    ));
    assert!(f.calls.contains(&"systemctl daemon-reload".to_string()));
    assert!(
        f.calls
            .contains(&"systemctl enable --now rackline-serveur.service".to_string())
    );
    let unit = f
        .root
        .join("etc/systemd/system")
        .join(service::UNIT_SERVEUR);
    assert!(std::fs::read_to_string(unit).unwrap().contains("User=hugo"));

    // Sans systemd-creds : fichier lisible par root seul.
    let mut f = fake("svc-install-plain");
    f.fail = Some("systemd-creds");
    assert!(!service::has_systemd_creds(&mut f));
    let plain = Plan {
        encrypted: false,
        ..plan.clone()
    };
    service::install(&mut f, &plain, "secret").unwrap();
    let cred = plain.credential_path(&f.root);
    assert_eq!(std::fs::read_to_string(&cred).unwrap(), "secret");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&cred).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // systemctl en échec : erreur remontée.
    let mut f = fake("svc-install-fail");
    f.fail = Some("systemctl");
    assert!(service::install(&mut f, &plan, "secret").is_err());
}

#[cfg(unix)]
#[test]
fn real_system() {
    let mut s = service::RealSystem;
    assert_eq!(s.root(), PathBuf::from("/"));
    assert_eq!(s.run("cat", &[], Some(b"abc")).unwrap(), "abc");
    assert!(s.run("false", &[], None).is_err());
    assert!(s.run("rackline-commande-absente", &[], None).is_err());
}

#[test]
fn password_check() {
    let dir = testing::temp_dir("svc-check");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    assert!(service::check_password(&path, "x").is_err(), "absente");
    let mut c = rackline_core::config::Config::default();
    c.save(&path).unwrap();
    assert!(
        service::check_password(&path, "x").is_err(),
        "pas de coffre"
    );
    c.unlock_local_with(
        b"maitre",
        rackline_core::vault::KdfParams::insecure_for_tests(),
    )
    .unwrap();
    c.save(&path).unwrap();
    assert!(service::check_password(&path, "maitre").is_ok());
    assert!(service::check_password(&path, "faux").is_err());
}

#[test]
fn unite_du_serveur() {
    let plan = Plan {
        kind: service::Kind::Serveur,
        user: "hugo".into(),
        exe: "/usr/bin/rl".into(),
        config: "/home/hugo/.config/rackline/config.toml".into(),
        listen: "127.0.0.1:8485".into(),
        encrypted: true,
    };
    let u = plan.unit();
    assert!(u.contains("Description=RackLine : serveur avec comptes\n"));
    assert!(u.contains("ExecStart=/usr/bin/rl serveur --ecoute 127.0.0.1:8485 --config"));
    assert!(u.starts_with("# Créé par « rl serveur --installer-service »."));
    assert_eq!(service::Kind::Serveur.unit(), "rackline-serveur.service");
}
