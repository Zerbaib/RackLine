//! Import d'hôtes depuis `~/.ssh/config` ou un export mRemoteNG.
//!
//! Seules les informations de connexion sont reprises (nom, adresse, port,
//! utilisateur, clé, dossier). Les mots de passe ne sont jamais importés :
//! ceux de mRemoteNG sont chiffrés avec une clé propre à mRemoteNG.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::model::{HostKind, Id, NewHost};
use crate::workspace::Workspace;
use crate::{Error, Result};

/// Hôte lu dans un fichier à importer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportedHost {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub user: Option<String>,
    /// Chemin de la clé privée (`IdentityFile`).
    pub identity_file: Option<String>,
    /// Dossier d'origine (`a/b`), relatif à la catégorie cible.
    pub group: Option<String>,
    pub notes: String,
}

/// Source d'import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    SshConfig,
    MRemoteNg,
}

impl Source {
    pub const ALL: [&str; 2] = ["~/.ssh/config", "mRemoteNG"];

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "~/.ssh/config" | "ssh" | "ssh_config" => Ok(Self::SshConfig),
            "mRemoteNG" | "mremoteng" => Ok(Self::MRemoteNg),
            _ => Err(Error::Invalid(format!("source d'import inconnue : {s}"))),
        }
    }

    /// Chemin proposé par défaut.
    pub fn default_path(self) -> String {
        match self {
            Self::SshConfig => "~/.ssh/config".into(),
            Self::MRemoteNg => "~/confCons.xml".into(),
        }
    }
}

/// Remplace `~/` par le dossier personnel.
pub fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(p),
    }
}

/// Lit un fichier `ssh_config` : un hôte par bloc `Host` sans joker.
/// Les blocs `Host *` et `Match` sont ignorés, comme `Include`.
pub fn parse_ssh_config(text: &str) -> Vec<ImportedHost> {
    let mut out: Vec<ImportedHost> = Vec::new();
    let mut current: Option<ImportedHost> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k.to_lowercase(), v.trim().trim_start_matches('=').trim()),
            None => continue,
        };
        let value = value.trim_matches('"');
        match key.as_str() {
            "host" | "match" => {
                out.extend(current.take());
                if key == "host" {
                    let alias = value
                        .split_whitespace()
                        .find(|a| !a.contains(['*', '?', '!']));
                    current = alias.map(|a| ImportedHost {
                        name: a.to_owned(),
                        address: a.to_owned(),
                        port: 22,
                        ..Default::default()
                    });
                }
            }
            _ => {
                let Some(h) = current.as_mut() else {
                    continue;
                };
                match key.as_str() {
                    "hostname" => h.address = value.to_owned(),
                    "port" => h.port = value.parse().unwrap_or(22),
                    "user" => h.user = Some(value.to_owned()),
                    "identityfile" if h.identity_file.is_none() => {
                        h.identity_file = Some(value.to_owned());
                    }
                    "proxyjump" => h.notes = format!("ProxyJump {value} (non repris)"),
                    _ => {}
                }
            }
        }
    }
    out.extend(current);
    out
}

/// Lit un export mRemoteNG (`confCons.xml`) : les connexions SSH, avec
/// leurs dossiers. Un fichier entièrement chiffré est refusé.
pub fn parse_mremoteng(xml: &str) -> Result<Vec<ImportedHost>> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::Invalid(format!("XML mRemoteNG invalide : {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() != "Connections" {
        return Err(Error::Invalid("ce n'est pas un export mRemoteNG".into()));
    }
    if root.attribute("FullFileEncryption") == Some("true") {
        return Err(Error::Invalid(
            "fichier mRemoteNG entièrement chiffré : exportez-le sans chiffrement complet".into(),
        ));
    }
    let mut out = Vec::new();
    walk(root, &mut Vec::new(), &mut out);
    Ok(out)
}

fn walk(node: roxmltree::Node, path: &mut Vec<String>, out: &mut Vec<ImportedHost>) {
    for n in node.children().filter(|n| n.has_tag_name("Node")) {
        let name = n.attribute("Name").unwrap_or("").trim().to_owned();
        match n.attribute("Type") {
            Some("Container") => {
                path.push(name);
                walk(n, path, out);
                path.pop();
            }
            Some("Connection")
                if matches!(n.attribute("Protocol"), Some("SSH1" | "SSH2")) && !name.is_empty() =>
            {
                let address = n.attribute("Hostname").unwrap_or("").trim();
                out.push(ImportedHost {
                    address: if address.is_empty() { &name } else { address }.to_owned(),
                    name,
                    port: n
                        .attribute("Port")
                        .and_then(|p| p.parse().ok())
                        .unwrap_or(22),
                    user: n
                        .attribute("Username")
                        .map(str::trim)
                        .filter(|u| !u.is_empty())
                        .map(str::to_owned),
                    identity_file: None,
                    group: (!path.is_empty()).then(|| path.join("/")),
                    notes: n.attribute("Descr").unwrap_or("").trim().to_owned(),
                });
            }
            _ => {}
        }
    }
}

/// Bilan d'un import.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Report {
    /// Hôtes créés.
    pub created: Vec<String>,
    /// Hôtes ignorés (nom déjà présent).
    pub skipped: Vec<String>,
    /// Catégories créées.
    pub categories: usize,
    /// Clés SSH associées (importées dans le coffre ou déjà présentes).
    pub keys: usize,
    /// Hôtes dont l'utilisateur n'a pas d'identifiant correspondant.
    pub without_credential: Vec<String>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{} hôte(s) importé(s), {} ignoré(s) (déjà présents), {} catégorie(s) créée(s), {} clé(s) SSH associée(s)",
            self.created.len(),
            self.skipped.len(),
            self.categories,
            self.keys
        );
        if !self.without_credential.is_empty() {
            s.push_str(&format!(
                " ; identifiant à associer : {}",
                self.without_credential.join(", ")
            ));
        }
        s.push('.');
        s
    }
}

/// Lit le fichier d'une source.
pub fn read(source: Source, path: &Path) -> Result<Vec<ImportedHost>> {
    let text = std::fs::read_to_string(path)?;
    match source {
        Source::SshConfig => Ok(parse_ssh_config(&text)),
        Source::MRemoteNg => parse_mremoteng(&text),
    }
}

impl Workspace {
    /// Crée les hôtes importés sous la catégorie `target` (racine si
    /// `None`). Les dossiers d'origine deviennent des sous-catégories ; un
    /// hôte dont le nom existe déjà est ignoré. L'utilisateur est associé à
    /// un identifiant du coffre portant ce nom d'utilisateur, s'il y en a
    /// un ; la clé (`IdentityFile`) est importée si elle est lisible.
    pub async fn import_hosts(&self, hosts: &[ImportedHost], target: Option<Id>) -> Result<Report> {
        let mut report = Report::default();
        let existing: std::collections::HashSet<String> =
            self.db.hosts().await?.into_iter().map(|h| h.name).collect();
        let creds = self.db.credentials().await?;
        let mut cats: HashMap<String, Id> = HashMap::new();
        let mut keys: HashMap<String, Option<Id>> = HashMap::new();
        for h in hosts {
            if existing.contains(&h.name) || report.created.contains(&h.name) {
                report.skipped.push(h.name.clone());
                continue;
            }
            let mut category = target;
            if let Some(group) = &h.group {
                let mut path = String::new();
                for part in group.split('/').filter(|p| !p.is_empty()) {
                    path.push('/');
                    path.push_str(part);
                    category = Some(match cats.get(&path) {
                        Some(id) => *id,
                        None => {
                            let id = self.child_category(category, part, &mut report).await?;
                            cats.insert(path.clone(), id);
                            id
                        }
                    });
                }
            }
            let ssh_key_id = match &h.identity_file {
                Some(f) => match keys.get(f) {
                    Some(id) => *id,
                    None => {
                        let id = self.import_identity(f).await;
                        if id.is_some() {
                            report.keys += 1;
                        }
                        keys.insert(f.clone(), id);
                        id
                    }
                },
                None => None,
            };
            let credential_id = h
                .user
                .as_ref()
                .and_then(|u| creds.iter().find(|c| &c.username == u).map(|c| c.id));
            let mut notes = h.notes.clone();
            if let (Some(u), None) = (&h.user, credential_id) {
                report.without_credential.push(h.name.clone());
                if !notes.is_empty() {
                    notes.push('\n');
                }
                notes.push_str(&format!("Utilisateur importé : {u}"));
            }
            self.db
                .create_host(&NewHost {
                    category_id: category,
                    name: h.name.clone(),
                    address: h.address.clone(),
                    port: h.port,
                    kind: HostKind::Linux,
                    credential_id,
                    ssh_key_id,
                    wg_profile_id: None,
                    notes,
                    site_id: None,
                })
                .await?;
            report.created.push(h.name.clone());
        }
        Ok(report)
    }

    /// Sous-catégorie `name` de `parent`, créée si besoin.
    async fn child_category(
        &self,
        parent: Option<Id>,
        name: &str,
        report: &mut Report,
    ) -> Result<Id> {
        if let Some(c) = self
            .db
            .categories()
            .await?
            .into_iter()
            .find(|c| c.parent_id == parent && c.name == name)
        {
            return Ok(c.id);
        }
        report.categories += 1;
        Ok(self.db.create_category(parent, name).await?.id)
    }

    /// Importe une clé privée OpenSSH et sa clé publique (`.pub`) dans le
    /// coffre ; `None` si elle est illisible ou d'un autre format.
    async fn import_identity(&self, file: &str) -> Option<Id> {
        let path = expand_home(file);
        let private = zeroize::Zeroizing::new(std::fs::read_to_string(&path).ok()?);
        if !private.contains("OPENSSH PRIVATE KEY") {
            return None;
        }
        let public = std::fs::read_to_string(format!("{}.pub", path.display())).ok()?;
        let key_type = public.split_whitespace().next()?.to_owned();
        let name = path.file_name()?.to_string_lossy().into_owned();
        if let Some(k) = self
            .db
            .ssh_keys()
            .await
            .ok()?
            .into_iter()
            .find(|k| k.public_key.trim() == public.trim())
        {
            return Some(k.id);
        }
        self.db
            .create_ssh_key(self.key(), &name, &key_type, public.trim(), &private)
            .await
            .ok()
    }
}

#[cfg(test)]
mod tests;
