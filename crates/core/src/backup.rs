//! Sauvegarde chiffrée (`.rlbak`) et restauration.
//!
//! Le fichier ne dépend ni de la base ni du mot de passe maître : tout son
//! contenu est chiffré avec une clé dérivée du mot de passe de la
//! sauvegarde (Argon2id + XChaCha20-Poly1305). Les secrets (mots de passe,
//! clés privées) y sont donc lisibles une fois le fichier ouvert, et nulle
//! part ailleurs.
//!
//! Format : `MAGIC` (8 octets) · sel (16) · m, t, p Argon2 (3 × u32 LE) ·
//! nonce (24) · chiffré. L'en-tête avant le nonce est lié au chiffré (AAD).
//!
//! Les références entre éléments (catégorie d'un hôte, identifiant, clé,
//! profil WireGuard) passent par les noms, uniques en base : une
//! restauration peut ainsi rattacher un hôte à un identifiant déjà présent.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::model::{Category, Host, HostKind, Id, NewHost};
use crate::vault::{KdfParams, MasterKey, NONCE_LEN, SALT_LEN, Sealed, random_bytes};
use crate::workspace::Workspace;
use crate::{Error, Result};

#[cfg(test)]
mod tests;

/// Début de tout fichier `.rlbak`.
pub const MAGIC: &[u8; 8] = b"RLBAK\0\0\x01";
/// Extension des sauvegardes.
pub const EXTENSION: &str = "rlbak";
/// Longueur minimale du mot de passe d'une sauvegarde.
pub const MIN_PASSWORD: usize = 8;
/// Version du contenu.
const FORMAT: u32 = 1;
/// Taille de l'en-tête lié au chiffré : magic, sel, paramètres.
const HEADER: usize = 8 + SALT_LEN + 12;

/// Ce que contient (ou contiendra) une sauvegarde.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contents {
    /// Hôtes et catégories.
    pub hosts: bool,
    pub credentials: bool,
    pub ssh_keys: bool,
    /// Empreintes connues (seulement avec les hôtes).
    pub known_hosts: bool,
    pub wg_profiles: bool,
}

impl Contents {
    /// Tout.
    pub const ALL: Self = Self {
        hosts: true,
        credentials: true,
        ssh_keys: true,
        known_hosts: true,
        wg_profiles: true,
    };

    /// Au moins une case cochée.
    pub fn any(&self) -> bool {
        self.hosts || self.credentials || self.ssh_keys || self.wg_profiles
    }
}

/// Nombre d'éléments de chaque sorte.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub hosts: usize,
    pub categories: usize,
    pub credentials: usize,
    pub ssh_keys: usize,
    pub known_hosts: usize,
    pub wg_profiles: usize,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

impl Counts {
    /// Morceaux non nuls : « 3 hôtes », « 1 catégorie »…
    pub fn parts(&self) -> Vec<String> {
        [
            (self.hosts, "hôte", "hôtes"),
            (self.categories, "catégorie", "catégories"),
            (self.credentials, "identifiant", "identifiants"),
            (self.ssh_keys, "clé SSH", "clés SSH"),
            (self.known_hosts, "empreinte", "empreintes"),
            (self.wg_profiles, "profil WireGuard", "profils WireGuard"),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| plural(n, one, many))
        .collect()
    }

    /// « 14 hôtes · 9 catégories · 3 identifiants », ou « vide ».
    pub fn summary(&self) -> String {
        let p = self.parts();
        if p.is_empty() {
            "vide".into()
        } else {
            p.join(" · ")
        }
    }

    pub fn is_empty(&self) -> bool {
        self.parts().is_empty()
    }
}

/// Mode de restauration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// Ajoute ce qui manque, garde l'existant tel quel.
    Merge,
    /// Supprime d'abord ce que la sauvegarde contient (hôtes et catégories,
    /// identifiants…), puis restaure.
    Replace,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Merge => "fusionner : ajouter ce qui manque, garder l'existant",
            Mode::Replace => "remplacer tout : effacer puis restaurer",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BCategory {
    id: Id,
    parent_id: Option<Id>,
    name: String,
    position: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BHost {
    category_id: Option<Id>,
    name: String,
    address: String,
    port: u16,
    kind: String,
    credential: Option<String>,
    ssh_key: Option<String>,
    wg_profile: Option<String>,
    notes: String,
    /// Empreintes connues : (type, empreinte).
    known: Vec<(String, String)>,
    /// Nom du site (absent des anciennes sauvegardes).
    #[serde(default)]
    site: Option<String>,
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct BCredential {
    name: String,
    username: String,
    secret: String,
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct BSshKey {
    name: String,
    key_type: String,
    public_key: String,
    private_key: String,
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct BWgProfile {
    name: String,
    address: String,
    private_key: String,
    peer_public_key: String,
    endpoint: String,
    allowed_ips: String,
}

/// Contenu d'une sauvegarde, en clair en mémoire seulement.
#[derive(Serialize, Deserialize)]
pub struct Backup {
    format: u32,
    /// Date de création (secondes Unix).
    created: i64,
    /// Nom de la machine qui l'a faite.
    origin: String,
    contents: Contents,
    categories: Vec<BCategory>,
    hosts: Vec<BHost>,
    credentials: Vec<BCredential>,
    ssh_keys: Vec<BSshKey>,
    wg_profiles: Vec<BWgProfile>,
}

impl std::fmt::Debug for Backup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Backup({} · {})", self.origin, self.counts().summary())
    }
}

/// Nom proposé : `rackline-sauvegarde-AAAA-MM-JJ.rlbak`.
pub fn default_file_name() -> String {
    format!(
        "rackline-sauvegarde-{}.{EXTENSION}",
        chrono::Local::now().format("%Y-%m-%d")
    )
}

fn bad_file() -> Error {
    Error::Invalid("mot de passe de la sauvegarde incorrect, ou fichier abîmé".into())
}

impl Backup {
    pub fn contents(&self) -> Contents {
        self.contents
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// « 01/12/2026 à 10:14 », à l'heure locale.
    pub fn created_at(&self) -> String {
        use chrono::TimeZone;
        chrono::Local
            .timestamp_opt(self.created, 0)
            .single()
            .map(|d| d.format("%d/%m/%Y à %H:%M").to_string())
            .unwrap_or_else(|| "date inconnue".into())
    }

    pub fn counts(&self) -> Counts {
        Counts {
            hosts: self.hosts.len(),
            categories: self.categories.len(),
            credentials: self.credentials.len(),
            ssh_keys: self.ssh_keys.len(),
            known_hosts: self.hosts.iter().map(|h| h.known.len()).sum(),
            wg_profiles: self.wg_profiles.len(),
        }
    }

    /// Chiffre la sauvegarde avec son mot de passe.
    pub fn encrypt(&self, password: &str) -> Result<Vec<u8>> {
        self.encrypt_with(password, KdfParams::default())
    }

    #[doc(hidden)]
    pub fn encrypt_with(&self, password: &str, params: KdfParams) -> Result<Vec<u8>> {
        if password.chars().count() < MIN_PASSWORD {
            return Err(Error::Invalid(format!(
                "mot de passe de la sauvegarde trop court ({MIN_PASSWORD} caractères au moins)"
            )));
        }
        let salt = random_bytes::<SALT_LEN>()?;
        let key = MasterKey::derive(password.as_bytes(), &salt, params)?;
        let mut out = Vec::with_capacity(HEADER + NONCE_LEN);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&salt);
        for v in [params.m_cost, params.t_cost, params.p_cost] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let plain = Zeroizing::new(
            serde_json::to_vec(self).map_err(|e| Error::Invalid(format!("sauvegarde : {e}")))?,
        );
        let sealed = key.seal(&plain, &out)?;
        out.extend_from_slice(&sealed.nonce);
        out.extend_from_slice(&sealed.ciphertext);
        Ok(out)
    }

    /// Ouvre une sauvegarde chiffrée.
    pub fn decrypt(bytes: &[u8], password: &str) -> Result<Self> {
        if bytes.len() < HEADER + NONCE_LEN || !bytes.starts_with(MAGIC) {
            return Err(Error::Invalid(
                "ce fichier n'est pas une sauvegarde Rackline (.rlbak)".into(),
            ));
        }
        let (header, rest) = bytes.split_at(HEADER);
        let salt = &header[8..8 + SALT_LEN];
        let n = |i: usize| {
            let at = 8 + SALT_LEN + 4 * i;
            u32::from_le_bytes(header[at..at + 4].try_into().expect("4 octets"))
        };
        let params = KdfParams {
            m_cost: n(0),
            t_cost: n(1),
            p_cost: n(2),
        };
        // Pas de paramètres démesurés venus d'un fichier inconnu.
        if params.m_cost > 1 << 20 || params.t_cost > 16 || params.p_cost > 16 {
            return Err(bad_file());
        }
        let key = MasterKey::derive(password.as_bytes(), salt, params).map_err(|_| bad_file())?;
        let (nonce, ciphertext) = rest.split_at(NONCE_LEN);
        let plain = key
            .open(
                &Sealed {
                    nonce: nonce.to_vec(),
                    ciphertext: ciphertext.to_vec(),
                },
                header,
            )
            .map_err(|_| bad_file())?;
        let b: Backup = serde_json::from_slice(&plain).map_err(|_| bad_file())?;
        if b.format > FORMAT {
            return Err(Error::Invalid(
                "sauvegarde faite par une version plus récente de Rackline".into(),
            ));
        }
        Ok(b)
    }

    /// Écrit le fichier chiffré. Refuse d'écraser un fichier existant.
    pub fn write(&self, path: &Path, password: &str) -> Result<()> {
        let bytes = self.encrypt(password)?;
        write_new(path, &bytes)
    }

    /// Lit et ouvre un fichier `.rlbak`.
    pub fn read(path: &Path, password: &str) -> Result<Self> {
        Self::decrypt(&std::fs::read(path)?, password)
    }
}

/// Crée le fichier (lisible par son seul propriétaire sous Unix).
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Error::Invalid(format!(
                "{} existe déjà : choisissez un autre nom",
                path.display()
            ))
        } else {
            Error::Io(e)
        }
    })?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

/// Résultat (ou aperçu) d'une restauration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    /// Éléments ajoutés.
    pub added: Counts,
    /// Hôtes de la sauvegarde déjà présents, laissés tels quels.
    pub kept_hosts: usize,
    /// Éléments actuels supprimés (mode « remplacer tout »).
    pub removed: Counts,
}

impl Outcome {
    /// « + 3 hôtes · + 1 catégorie · 11 hôtes déjà présents, laissés tels quels »,
    /// précédé de « existant remplacé : … » en mode « remplacer tout ».
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.removed.is_empty() {
            parts.push(format!(
                "existant remplacé : {}",
                self.removed.parts().join(", ")
            ));
        }
        parts.extend(self.added.parts().into_iter().map(|p| format!("+ {p}")));
        if self.kept_hosts > 0 {
            parts.push(format!(
                "{} déjà présent{}, laissé{} tel{} quel{}",
                plural(self.kept_hosts, "hôte", "hôtes"),
                s(self.kept_hosts),
                s(self.kept_hosts),
                s(self.kept_hosts),
                s(self.kept_hosts)
            ));
        }
        if parts.is_empty() {
            "rien à ajouter : tout est déjà présent".into()
        } else {
            parts.join(" · ")
        }
    }
}

fn s(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

/// Catégorie de destination : déjà en base, ou à créer (indice).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CatRef {
    Old(Id),
    New(usize),
}

/// Ce qu'une restauration va faire, calculé avant toute écriture.
struct Plan<'a> {
    /// Catégories à créer, parents d'abord : (parent, nom, position).
    new_cats: Vec<(Option<CatRef>, &'a str, i32)>,
    /// Catégorie de destination de chaque catégorie de la sauvegarde.
    cats: HashMap<Id, CatRef>,
    new_creds: Vec<&'a BCredential>,
    new_keys: Vec<&'a BSshKey>,
    new_wgs: Vec<&'a BWgProfile>,
    new_hosts: Vec<&'a BHost>,
    kept_hosts: usize,
    removed: Counts,
}

/// Catégories triées parents d'abord (un parent absent vaut la racine).
fn ordered(cats: &[BCategory]) -> Vec<&BCategory> {
    let ids: HashSet<Id> = cats.iter().map(|c| c.id).collect();
    let by_id: HashMap<Id, &BCategory> = cats.iter().map(|c| (c.id, c)).collect();
    let depth = |c: &BCategory| {
        let mut d = 0;
        let mut p = c.parent_id;
        while let Some(id) = p.filter(|id| ids.contains(id)) {
            d += 1;
            if d > cats.len() {
                break; // cycle : on s'arrête
            }
            p = by_id[&id].parent_id;
        }
        d
    };
    let mut v: Vec<(usize, &BCategory)> = cats.iter().map(|c| (depth(c), c)).collect();
    v.sort_by_key(|(d, c)| (*d, c.position, c.name.to_lowercase()));
    v.into_iter().map(|(_, c)| c).collect()
}

fn lower(s: &str) -> String {
    s.trim().to_lowercase()
}

impl Workspace {
    /// Nombre d'éléments en base, pour le formulaire d'export.
    pub async fn backup_counts(&self) -> Result<Counts> {
        let (cats, hosts, creds, keys, wgs) = tokio::try_join!(
            self.db.categories(),
            self.db.hosts(),
            self.db.credentials(),
            self.db.ssh_keys(),
            self.db.wg_profiles(),
        )?;
        let known: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM known_hosts")
            .fetch_one(self.db.pool())
            .await?;
        Ok(Counts {
            hosts: hosts.len(),
            categories: cats.len(),
            credentials: creds.len(),
            ssh_keys: keys.len(),
            known_hosts: known as usize,
            wg_profiles: wgs.len(),
        })
    }

    /// Rassemble le contenu choisi, secrets déchiffrés.
    pub async fn export_backup(&self, contents: Contents) -> Result<Backup> {
        if !contents.any() {
            return Err(Error::Invalid(
                "rien à sauvegarder : cochez au moins un contenu".into(),
            ));
        }
        let key = self.key();
        let creds = self.db.credentials().await?;
        let keys = self.db.ssh_keys().await?;
        let wgs = self.db.wg_profiles().await?;
        let name_of = |list: &[(Id, String)], id: Option<Id>| {
            id.and_then(|id| list.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone()))
        };
        let cred_names: Vec<(Id, String)> = creds.iter().map(|c| (c.id, c.name.clone())).collect();
        let key_names: Vec<(Id, String)> = keys.iter().map(|k| (k.id, k.name.clone())).collect();
        let wg_names: Vec<(Id, String)> = wgs.iter().map(|w| (w.id, w.name.clone())).collect();

        let mut b = Backup {
            format: FORMAT,
            created: chrono::Utc::now().timestamp(),
            origin: sysinfo::System::host_name().unwrap_or_else(|_| "inconnu".into()),
            contents: Contents {
                known_hosts: contents.known_hosts && contents.hosts,
                ..contents
            },
            categories: Vec::new(),
            hosts: Vec::new(),
            credentials: Vec::new(),
            ssh_keys: Vec::new(),
            wg_profiles: Vec::new(),
        };
        if contents.hosts {
            b.categories = self
                .db
                .categories()
                .await?
                .into_iter()
                .map(|c: Category| BCategory {
                    id: c.id,
                    parent_id: c.parent_id,
                    name: c.name,
                    position: c.position,
                })
                .collect();
            let site_names: Vec<(Id, String)> = self
                .db
                .sites()
                .await?
                .into_iter()
                .map(|s| (s.id, s.name))
                .collect();
            for h in self.db.hosts().await? {
                let known = if b.contents.known_hosts {
                    self.db
                        .known_hosts(h.id)
                        .await?
                        .into_iter()
                        .map(|k| (k.key_type, k.fingerprint))
                        .collect()
                } else {
                    Vec::new()
                };
                b.hosts.push(BHost {
                    site: name_of(&site_names, h.site_id),
                    category_id: h.category_id,
                    credential: name_of(&cred_names, h.credential_id),
                    ssh_key: name_of(&key_names, h.ssh_key_id),
                    wg_profile: name_of(&wg_names, h.wg_profile_id),
                    kind: h.kind.as_str().to_owned(),
                    name: h.name,
                    address: h.address,
                    port: h.port,
                    notes: h.notes,
                    known,
                });
            }
        }
        if contents.credentials {
            for c in &creds {
                b.credentials.push(BCredential {
                    name: c.name.clone(),
                    username: c.username.clone(),
                    secret: c.secret(key)?.to_string(),
                });
            }
        }
        if contents.ssh_keys {
            for k in &keys {
                b.ssh_keys.push(BSshKey {
                    name: k.name.clone(),
                    key_type: k.key_type.clone(),
                    public_key: k.public_key.clone(),
                    private_key: k.private_key(key)?.to_string(),
                });
            }
        }
        if contents.wg_profiles {
            for w in &wgs {
                b.wg_profiles.push(BWgProfile {
                    name: w.name.clone(),
                    address: w.address.clone(),
                    private_key: w.private_key(key)?.to_string(),
                    peer_public_key: w.peer_public_key.clone(),
                    endpoint: w.endpoint.clone(),
                    allowed_ips: w.allowed_ips.clone(),
                });
            }
        }
        Ok(b)
    }

    /// Calcule la restauration sans rien écrire.
    async fn plan<'a>(&self, b: &'a Backup, mode: Mode) -> Result<Plan<'a>> {
        let replace = mode == Mode::Replace;
        let c = b.contents;
        let mut cats_db = self.db.categories().await?;
        let mut hosts_db = self.db.hosts().await?;
        let mut creds_db = self.db.credentials().await?;
        let mut keys_db = self.db.ssh_keys().await?;
        let mut wgs_db = self.db.wg_profiles().await?;
        let mut removed = Counts::default();
        if replace {
            if c.hosts {
                removed.hosts = hosts_db.len();
                removed.categories = cats_db.len();
                hosts_db.clear();
                cats_db.clear();
            }
            if c.credentials {
                removed.credentials = creds_db.len();
                creds_db.clear();
            }
            if c.ssh_keys {
                removed.ssh_keys = keys_db.len();
                keys_db.clear();
            }
            if c.wg_profiles {
                removed.wg_profiles = wgs_db.len();
                wgs_db.clear();
            }
        }

        // Catégories : même nom sous le même parent = même catégorie.
        let mut existing: HashMap<(Option<CatRef>, String), CatRef> = cats_db
            .iter()
            .map(|c| {
                (
                    (c.parent_id.map(CatRef::Old), lower(&c.name)),
                    CatRef::Old(c.id),
                )
            })
            .collect();
        let mut cats = HashMap::new();
        let mut new_cats = Vec::new();
        for bc in ordered(&b.categories) {
            let parent = bc.parent_id.and_then(|p| cats.get(&p).copied());
            let k = (parent, lower(&bc.name));
            let r = match existing.get(&k) {
                Some(r) => *r,
                None => {
                    new_cats.push((parent, bc.name.as_str(), bc.position));
                    let r = CatRef::New(new_cats.len() - 1);
                    existing.insert(k, r);
                    r
                }
            };
            cats.insert(bc.id, r);
        }

        let names = |v: Vec<String>| v.into_iter().map(|n| lower(&n)).collect::<HashSet<_>>();
        let creds_have = names(creds_db.into_iter().map(|c| c.name).collect());
        let keys_have = names(keys_db.into_iter().map(|k| k.name).collect());
        let wgs_have = names(wgs_db.into_iter().map(|w| w.name).collect());
        let hosts_have = names(hosts_db.into_iter().map(|h| h.name).collect());

        let new_hosts: Vec<&BHost> = b
            .hosts
            .iter()
            .filter(|h| !hosts_have.contains(&lower(&h.name)))
            .collect();
        Ok(Plan {
            new_cats,
            cats,
            new_creds: b
                .credentials
                .iter()
                .filter(|x| !creds_have.contains(&lower(&x.name)))
                .collect(),
            new_keys: b
                .ssh_keys
                .iter()
                .filter(|x| !keys_have.contains(&lower(&x.name)))
                .collect(),
            new_wgs: b
                .wg_profiles
                .iter()
                .filter(|x| !wgs_have.contains(&lower(&x.name)))
                .collect(),
            kept_hosts: b.hosts.len() - new_hosts.len(),
            new_hosts,
            removed,
        })
    }

    /// Ce que ferait la restauration, sans rien écrire.
    pub async fn restore_preview(&self, b: &Backup, mode: Mode) -> Result<Outcome> {
        let p = self.plan(b, mode).await?;
        Ok(outcome(&p))
    }

    /// Restaure la sauvegarde ; les secrets sont rechiffrés avec la clé du
    /// coffre de la base.
    pub async fn restore_backup(&self, b: &Backup, mode: Mode) -> Result<Outcome> {
        let p = self.plan(b, mode).await?;
        let key = self.key();
        let db = &self.db;
        let pool = db.pool();
        if mode == Mode::Replace {
            let c = b.contents;
            if c.hosts {
                sqlx::query("DELETE FROM hosts").execute(pool).await?;
                sqlx::query("DELETE FROM categories").execute(pool).await?;
            }
            if c.credentials {
                sqlx::query("DELETE FROM credentials").execute(pool).await?;
            }
            if c.ssh_keys {
                sqlx::query("DELETE FROM ssh_keys").execute(pool).await?;
            }
            if c.wg_profiles {
                sqlx::query("DELETE FROM wg_profiles").execute(pool).await?;
            }
        }

        let mut created: Vec<Id> = Vec::with_capacity(p.new_cats.len());
        let real = |r: CatRef, created: &[Id]| match r {
            CatRef::Old(id) => id,
            CatRef::New(i) => created[i],
        };
        for (parent, name, position) in &p.new_cats {
            let parent = parent.map(|r| real(r, &created));
            let cat = db.create_category(parent, name).await?;
            db.set_category_position(cat.id, *position).await?;
            created.push(cat.id);
        }
        for c in &p.new_creds {
            db.create_credential(key, &c.name, &c.username, &c.secret)
                .await?;
        }
        for k in &p.new_keys {
            db.create_ssh_key(key, &k.name, &k.key_type, &k.public_key, &k.private_key)
                .await?;
        }
        for w in &p.new_wgs {
            db.create_wg_profile(
                key,
                &w.name,
                &w.address,
                &w.private_key,
                &w.peer_public_key,
                &w.endpoint,
                &w.allowed_ips,
            )
            .await?;
        }

        // Références par nom, vers l'existant comme vers ce qui vient d'être créé.
        let by_name = |v: Vec<(Id, String)>| {
            v.into_iter()
                .map(|(id, n)| (lower(&n), id))
                .collect::<HashMap<_, _>>()
        };
        let creds = by_name(
            db.credentials()
                .await?
                .into_iter()
                .map(|c| (c.id, c.name))
                .collect(),
        );
        let keys = by_name(
            db.ssh_keys()
                .await?
                .into_iter()
                .map(|k| (k.id, k.name))
                .collect(),
        );
        let wgs = by_name(
            db.wg_profiles()
                .await?
                .into_iter()
                .map(|w| (w.id, w.name))
                .collect(),
        );
        let find = |m: &HashMap<String, Id>, n: &Option<String>| {
            n.as_deref().and_then(|n| m.get(&lower(n)).copied())
        };
        for h in &p.new_hosts {
            let site_id = match &h.site {
                Some(s) => Some(db.ensure_site(s).await?.id),
                None => None,
            };
            let host: Host = db
                .create_host(&NewHost {
                    category_id: h
                        .category_id
                        .and_then(|c| p.cats.get(&c))
                        .map(|r| real(*r, &created)),
                    name: h.name.clone(),
                    address: h.address.clone(),
                    port: h.port,
                    kind: h.kind.parse().unwrap_or(HostKind::Linux),
                    credential_id: find(&creds, &h.credential),
                    ssh_key_id: find(&keys, &h.ssh_key),
                    wg_profile_id: find(&wgs, &h.wg_profile),
                    notes: h.notes.clone(),
                    site_id,
                })
                .await?;
            for (t, fp) in &h.known {
                db.trust_host_key(host.id, t, fp).await?;
            }
        }
        Ok(outcome(&p))
    }
}

fn outcome(p: &Plan<'_>) -> Outcome {
    Outcome {
        added: Counts {
            hosts: p.new_hosts.len(),
            categories: p.new_cats.len(),
            credentials: p.new_creds.len(),
            ssh_keys: p.new_keys.len(),
            known_hosts: p.new_hosts.iter().map(|h| h.known.len()).sum(),
            wg_profiles: p.new_wgs.len(),
        },
        kept_hosts: p.kept_hosts,
        removed: p.removed,
    }
}
