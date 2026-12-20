//! `rl status --installer-service` et `rl serveur --installer-service` :
//! installent la page de statut ou le serveur RackLine comme service
//! systemd.
//!
//! - le mot de passe maître est vérifié avec le coffre local, puis confié
//!   à systemd sous forme d'identifiant chiffré
//!   (`/etc/credstore.encrypted/rackline-maitre`, lu par
//!   `LoadCredentialEncrypted=`) : il n'est jamais écrit en clair ;
//! - sans `systemd-creds` (systemd < 250), il est écrit dans
//!   `/etc/credstore/rackline-maitre`, lisible par root seul ;
//! - le service tourne sous le compte qui a lancé `sudo`, avec sa
//!   configuration RackLine.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::CREDENTIAL;

/// Nom de l'unité de la page de statut.
pub const UNIT: &str = "rackline-status.service";
/// Nom de l'unité du serveur RackLine.
pub const UNIT_SERVEUR: &str = "rackline-serveur.service";

/// Service à installer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Page de statut (`rl status --serve`).
    Statut,
    /// Serveur RackLine (`rl serveur`).
    Serveur,
}

impl Kind {
    /// Nom de l'unité systemd.
    pub fn unit(self) -> &'static str {
        match self {
            Kind::Statut => UNIT,
            Kind::Serveur => UNIT_SERVEUR,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Kind::Statut => "RackLine : page de statut publique",
            Kind::Serveur => "RackLine : serveur avec comptes",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Kind::Statut => "status --serve",
            Kind::Serveur => "serveur",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Kind::Statut => "page",
            Kind::Serveur => "API",
        }
    }
}

/// Ce qu'il faut pour écrire l'unité.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub kind: Kind,
    /// Compte qui fait tourner le service.
    pub user: String,
    /// Binaire `rl`.
    pub exe: PathBuf,
    /// Configuration RackLine du compte.
    pub config: PathBuf,
    pub listen: String,
    /// Identifiant chiffré (sinon fichier en clair lisible par root).
    pub encrypted: bool,
}

impl Plan {
    /// Chemin de l'identifiant sous `root` (`/` en vrai).
    pub fn credential_path(&self, root: &Path) -> PathBuf {
        let dir = if self.encrypted {
            "etc/credstore.encrypted"
        } else {
            "etc/credstore"
        };
        root.join(dir).join(CREDENTIAL)
    }

    /// Texte de l'unité systemd.
    pub fn unit(&self) -> String {
        let load = if self.encrypted {
            "LoadCredentialEncrypted"
        } else {
            "LoadCredential"
        };
        let cred = self.credential_path(Path::new("/"));
        let dir = self
            .config
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!(
            "# Créé par « rl {command} --installer-service ».\n\
             [Unit]\n\
             Description={description}\n\
             After=network-online.target mariadb.service\n\
             Wants=network-online.target\n\
             \n\
             [Service]\n\
             Type=simple\n\
             User={user}\n\
             ExecStart={exe} {command} --ecoute {listen} --config {config}\n\
             {load}={CREDENTIAL}:{cred}\n\
             Restart=on-failure\n\
             RestartSec=10\n\
             NoNewPrivileges=yes\n\
             PrivateTmp=yes\n\
             ProtectSystem=strict\n\
             ProtectHome=read-only\n\
             ReadWritePaths={dir}\n\
             \n\
             [Install]\n\
             WantedBy=multi-user.target\n",
            command = self.kind.command(),
            description = self.kind.description(),
            user = self.user,
            exe = self.exe.display(),
            listen = self.listen,
            config = self.config.display(),
            cred = cred.display(),
        )
    }
}

/// Dossier personnel d'un compte, lu dans une ligne de `getent passwd`.
pub fn home_from_passwd(line: &str) -> Option<PathBuf> {
    let home = line.trim().split(':').nth(5)?;
    (!home.is_empty()).then(|| PathBuf::from(home))
}

/// Commandes système (remplacées dans les tests).
pub trait System {
    /// Lance `program args`, avec `input` sur l'entrée standard.
    fn run(&mut self, program: &str, args: &[&str], input: Option<&[u8]>) -> Result<String>;
    /// Racine du système de fichiers (`/`).
    fn root(&self) -> PathBuf;
}

/// Le vrai système.
pub struct RealSystem;

impl System for RealSystem {
    fn run(&mut self, program: &str, args: &[&str], input: Option<&[u8]>) -> Result<String> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new(program)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("lancement de {program}"))?;
        if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(data)?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "{program} {} : {}",
                args.first().copied().unwrap_or_default(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn root(&self) -> PathBuf {
        PathBuf::from("/")
    }
}

/// Compte qui a lancé `sudo` et sa configuration RackLine.
pub fn target_user(
    sys: &mut impl System,
    sudo_user: Option<String>,
    config: Option<&Path>,
) -> Result<(String, PathBuf)> {
    let uid = sys.run("id", &["-u"], None)?;
    if uid.trim() != "0" {
        bail!(
            "à lancer avec sudo : « sudo rl status --installer-service » ou « sudo rl serveur --installer-service »"
        );
    }
    let user = match sudo_user {
        Some(u) if !u.is_empty() && u != "root" => u,
        _ => bail!("lancez la commande avec sudo depuis le compte qui utilise RackLine"),
    };
    let config = match config {
        Some(c) => c.to_owned(),
        None => {
            let line = sys.run("getent", &["passwd", &user], None)?;
            home_from_passwd(&line)
                .context("dossier personnel introuvable")?
                .join(".config/rackline/config.toml")
        }
    };
    if !config.is_absolute() {
        bail!(
            "chemin de configuration absolu attendu : {}",
            config.display()
        );
    }
    Ok((user, config))
}

/// Écrit l'identifiant et l'unité, puis démarre le service.
pub fn install(sys: &mut impl System, plan: &Plan, password: &str) -> Result<Vec<String>> {
    let root = sys.root();
    let mut done = Vec::new();
    let cred = plan.credential_path(&root);
    std::fs::create_dir_all(cred.parent().expect("dossier parent"))?;
    if plan.encrypted {
        let name = format!("--name={CREDENTIAL}");
        let path = cred.display().to_string();
        sys.run(
            "systemd-creds",
            &["encrypt", &name, "-", &path],
            Some(password.as_bytes()),
        )?;
        done.push(format!("identifiant chiffré par systemd : {path}"));
    } else {
        write_private(&cred, password.as_bytes())?;
        done.push(format!(
            "identifiant lisible par root seul : {} (systemd-creds absent)",
            cred.display()
        ));
    }
    let name = plan.kind.unit();
    let unit = root.join("etc/systemd/system").join(name);
    std::fs::create_dir_all(unit.parent().expect("dossier parent"))?;
    std::fs::write(&unit, plan.unit())?;
    done.push(format!(
        "unité créée : {} (compte {})",
        unit.display(),
        plan.user
    ));
    sys.run("systemctl", &["daemon-reload"], None)?;
    sys.run("systemctl", &["enable", "--now", name], None)?;
    done.push(format!(
        "service démarré, {} sur http://{} (journal : journalctl -u {name})",
        plan.kind.what(),
        plan.listen
    ));
    Ok(done)
}

/// Fichier lisible par son propriétaire seul.
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data)?;
    }
    #[cfg(not(unix))]
    std::fs::write(path, data)?;
    Ok(())
}

/// `systemd-creds` est-il là ?
pub fn has_systemd_creds(sys: &mut impl System) -> bool {
    sys.run("systemd-creds", &["--version"], None).is_ok()
}

/// Vérifie le mot de passe maître avec le coffre local de la
/// configuration, sans rien écrire.
pub fn check_password(config: &Path, password: &str) -> Result<()> {
    let mut c = rackline_core::config::Config::load(config)
        .with_context(|| format!("configuration {}", config.display()))?;
    if c.vault.local.is_none() {
        bail!("RackLine n'est pas encore configuré pour ce compte : lancez « rl » une fois");
    }
    c.unlock_local(password.as_bytes())?;
    Ok(())
}
