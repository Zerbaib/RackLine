//! `rackline cat …` : arborescence des catégories.

use anyhow::{Context, Result};
use clap::Subcommand;
use rackline_core::workspace::Workspace;

use super::{confirm, resolve_category};

#[derive(Debug, Subcommand)]
pub enum CatCommand {
    /// Crée une catégorie ; les parents manquants sont créés
    /// (`Homelab/Réseau/Switchs`).
    Add { path: String },
    /// Renomme une catégorie.
    Rename { path: String, new_name: String },
    /// Déplace une catégorie sous un autre parent (`/` pour la racine).
    Mv { path: String, parent: String },
    /// Remonte une catégorie parmi ses sœurs.
    Up { path: String },
    /// Descend une catégorie parmi ses sœurs.
    Down { path: String },
    /// Supprime une catégorie et ses sous-catégories (les hôtes restent).
    Rm {
        path: String,
        #[arg(short, long)]
        yes: bool,
    },
}

pub async fn run(ws: &Workspace, c: CatCommand) -> Result<()> {
    let tree = ws.tree().await?;
    let id_of = |p: &str| -> Result<i64> {
        resolve_category(&tree, p)?.context("la racine n'est pas une catégorie")
    };
    match c {
        CatCommand::Add { path } => {
            let mut parent = None;
            let mut done = Vec::new();
            for part in path.split('/').map(str::trim).filter(|p| !p.is_empty()) {
                done.push(part);
                let cur = done.join("/");
                let existing = ws.tree().await?.find_path(&cur).map(|n| n.category.id);
                parent = Some(match existing {
                    Some(id) => id,
                    None => ws.db.create_category(parent, part).await?.id,
                });
            }
            println!("Catégorie {path} prête.");
        }
        CatCommand::Rename { path, new_name } => {
            ws.db.rename_category(id_of(&path)?, &new_name).await?;
            println!("Catégorie renommée en {new_name}.");
        }
        CatCommand::Mv { path, parent } => {
            let id = id_of(&path)?;
            ws.db
                .move_category(id, resolve_category(&tree, &parent)?)
                .await?;
            println!("Catégorie {path} déplacée sous {parent}.");
        }
        CatCommand::Up { path } => ws.db.shift_category(id_of(&path)?, -1).await?,
        CatCommand::Down { path } => ws.db.shift_category(id_of(&path)?, 1).await?,
        CatCommand::Rm { path, yes } => {
            let id = id_of(&path)?;
            if !yes && !confirm(&format!("Supprimer {path} et ses sous-catégories ?"))? {
                println!("Annulé.");
                return Ok(());
            }
            ws.db.delete_category(id).await?;
            println!("Catégorie {path} supprimée (ses hôtes sont maintenant sans catégorie).");
        }
    }
    Ok(())
}
