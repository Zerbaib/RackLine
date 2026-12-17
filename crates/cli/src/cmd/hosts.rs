//! Hôtes : `add`, `edit`, `show`, `rm`.

use anyhow::{Context, Result};
use clap::Args;
use rackline_core::model::{HostKind, NewHost};
use rackline_core::workspace::Workspace;

use super::{confirm, resolve_category};

#[derive(Debug, Args)]
pub struct AddArgs {
    /// Nom de l'hôte (unique).
    pub name: String,
    /// Adresse IP ou nom DNS.
    pub address: String,
    /// Catégorie (`Homelab/Réseau`).
    #[arg(long = "cat")]
    pub category: Option<String>,
    /// Port SSH.
    #[arg(short, long, default_value_t = 22)]
    pub port: u16,
    /// Type : linux, routeros, ios, swos, proxmox.
    #[arg(short = 't', long = "type", default_value = "linux")]
    pub kind: HostKind,
    /// Identifiant enregistré (`rackline cred add`).
    #[arg(long)]
    pub cred: Option<String>,
    /// Clé SSH enregistrée (`rackline key add`).
    #[arg(long)]
    pub key: Option<String>,
    /// Notes libres.
    #[arg(long, default_value = "")]
    pub notes: String,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    /// Hôte à modifier.
    pub host: String,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub address: Option<String>,
    #[arg(long = "cat")]
    pub category: Option<String>,
    #[arg(short, long)]
    pub port: Option<u16>,
    #[arg(short = 't', long = "type")]
    pub kind: Option<HostKind>,
    /// Identifiant (`-` pour aucun).
    #[arg(long)]
    pub cred: Option<String>,
    /// Clé SSH (`-` pour aucune).
    #[arg(long)]
    pub key: Option<String>,
    #[arg(long)]
    pub notes: Option<String>,
}

async fn cred_id(ws: &Workspace, name: &str) -> Result<Option<i64>> {
    if name == "-" {
        return Ok(None);
    }
    let all = ws.db.credentials().await?;
    all.iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
        .map(|c| Some(c.id))
        .with_context(|| format!("identifiant « {name} » introuvable"))
}

async fn key_id(ws: &Workspace, name: &str) -> Result<Option<i64>> {
    if name == "-" {
        return Ok(None);
    }
    Ok(Some(ws.db.ssh_key_by_name(name).await?.id))
}

pub async fn add(ws: &Workspace, a: AddArgs) -> Result<()> {
    let tree = ws.tree().await?;
    let category_id = match &a.category {
        Some(c) => resolve_category(&tree, c)?,
        None => None,
    };
    let credential_id = match &a.cred {
        Some(c) => cred_id(ws, c).await?,
        None => None,
    };
    let ssh_key_id = match &a.key {
        Some(k) => key_id(ws, k).await?,
        None => None,
    };
    let h = ws
        .db
        .create_host(&NewHost {
            category_id,
            name: a.name,
            address: a.address,
            port: a.port,
            kind: a.kind,
            credential_id,
            ssh_key_id,
            wg_profile_id: None,
            notes: a.notes,
        })
        .await?;
    println!("Hôte ajouté : {}", crate::output::host_line(&h));
    Ok(())
}

pub async fn edit(ws: &Workspace, a: EditArgs) -> Result<()> {
    let h = ws.find_host(&a.host).await?;
    let mut n = NewHost {
        category_id: h.category_id,
        name: h.name.clone(),
        address: h.address.clone(),
        port: h.port,
        kind: h.kind,
        credential_id: h.credential_id,
        ssh_key_id: h.ssh_key_id,
        wg_profile_id: h.wg_profile_id,
        notes: h.notes.clone(),
    };
    if let Some(v) = a.name {
        n.name = v;
    }
    if let Some(v) = a.address {
        n.address = v;
    }
    if let Some(v) = a.category {
        n.category_id = resolve_category(&ws.tree().await?, &v)?;
    }
    if let Some(v) = a.port {
        n.port = v;
    }
    if let Some(v) = a.kind {
        n.kind = v;
    }
    if let Some(v) = a.cred {
        n.credential_id = cred_id(ws, &v).await?;
    }
    if let Some(v) = a.key {
        n.ssh_key_id = key_id(ws, &v).await?;
    }
    if let Some(v) = a.notes {
        n.notes = v;
    }
    let h = ws.db.update_host(h.id, &n).await?;
    println!("Hôte modifié : {}", crate::output::host_line(&h));
    Ok(())
}

pub async fn show(ws: &Workspace, name: &str) -> Result<()> {
    let h = ws.find_host(name).await?;
    let tree = ws.tree().await?;
    let cat = h
        .category_id
        .and_then(|id| tree.path_of(id))
        .unwrap_or_else(|| "—".into());
    let cred = match h.credential_id {
        Some(id) => {
            let c = ws.db.credential(id).await?;
            format!("{} ({})", c.name, c.username)
        }
        None => "—".into(),
    };
    let key = match h.ssh_key_id {
        Some(id) => ws.db.ssh_key(id).await?.name,
        None => "—".into(),
    };
    let known = ws.db.known_hosts(h.id).await?;
    println!("Nom         : {}", h.name);
    println!("Adresse     : {}:{}", h.address, h.port);
    println!("Type        : {}", h.kind);
    println!("Catégorie   : {cat}");
    println!("Identifiant : {cred}");
    println!("Clé SSH     : {key}");
    if known.is_empty() {
        println!("Empreinte   : — (jamais connecté)");
    }
    for k in known {
        println!("Empreinte   : {} {}", k.key_type, k.fingerprint);
    }
    if !h.notes.is_empty() {
        println!("Notes       : {}", h.notes);
    }
    Ok(())
}

pub async fn rm(ws: &Workspace, name: &str, yes: bool) -> Result<()> {
    let h = ws.find_host(name).await?;
    if !yes && !confirm(&format!("Supprimer l'hôte {} ({}) ?", h.name, h.address))? {
        println!("Annulé.");
        return Ok(());
    }
    ws.db.delete_host(h.id).await?;
    println!("Hôte {} supprimé.", h.name);
    Ok(())
}
