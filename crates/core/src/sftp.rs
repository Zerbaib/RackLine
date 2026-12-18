//! Transferts de fichiers SFTP.
//!
//! Le sous-système `sftp` est ouvert sur une connexion SSH vérifiée comme
//! pour un shell (empreinte connue ou premier contact). Les transferts se
//! font par blocs, sans charger le fichier entier en mémoire.

use std::path::Path;

use russh::Disconnect;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileType;
use tokio::io::AsyncWriteExt;

use crate::ssh::{HostKey, Target, connect, ssh_err};
use crate::{Error, Result};

/// Entrée d'un dossier distant.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// Date de modification (secondes Unix).
    pub mtime: Option<u32>,
    /// Droits Unix (bits de permission seulement).
    pub mode: Option<u32>,
}

impl Entry {
    /// Droits au format `rwxr-xr-x`.
    pub fn mode_text(&self) -> String {
        let Some(m) = self.mode else {
            return "—".into();
        };
        let mut s = String::with_capacity(9);
        for shift in [6, 3, 0] {
            let b = (m >> shift) & 7;
            s.push(if b & 4 != 0 { 'r' } else { '-' });
            s.push(if b & 2 != 0 { 'w' } else { '-' });
            s.push(if b & 1 != 0 { 'x' } else { '-' });
        }
        s
    }
}

/// Session SFTP ouverte.
pub struct Sftp {
    sftp: SftpSession,
    ssh: russh::client::Handle<crate::ssh::Handler>,
    /// Dossier de départ (le dossier personnel en général).
    pub home: String,
}

impl std::fmt::Debug for Sftp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sftp").field("home", &self.home).finish()
    }
}

fn sftp_err(e: russh_sftp::client::error::Error) -> Error {
    Error::Ssh(format!("sftp : {e}"))
}

/// Ouvre une session SFTP. Rend aussi la clé présentée par l'hôte.
pub async fn open(target: &Target, known: &[HostKey]) -> Result<(Sftp, HostKey)> {
    let (ssh, presented) = connect(target, known).await?;
    let channel = ssh.channel_open_session().await.map_err(ssh_err)?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(ssh_err)?;
    let sftp = SftpSession::new(channel.into_stream())
        .await
        .map_err(sftp_err)?;
    let home = sftp.canonicalize(".").await.map_err(sftp_err)?;
    Ok((Sftp { sftp, ssh, home }, presented))
}

/// Joint un nom à un dossier distant.
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Dossier parent d'un chemin distant (`/` reste `/`).
pub fn parent(path: &str) -> String {
    let p = path.trim_end_matches('/');
    match p.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => p[..i].to_owned(),
    }
}

impl Sftp {
    /// Liste un dossier : dossiers d'abord, puis par nom (sans `.` ni `..`).
    pub async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        let mut out: Vec<Entry> = self
            .sftp
            .read_dir(path)
            .await
            .map_err(sftp_err)?
            .filter(|e| e.file_name() != "." && e.file_name() != "..")
            .map(|e| {
                let m = e.metadata();
                let ft = e.file_type();
                Entry {
                    name: e.file_name(),
                    is_dir: ft == FileType::Dir,
                    is_link: ft == FileType::Symlink,
                    size: m.size.unwrap_or(0),
                    mtime: m.mtime,
                    mode: m.permissions.map(|p| p & 0o777),
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(out)
    }

    /// Vrai si le chemin distant est un dossier (en suivant les liens).
    pub async fn is_dir(&self, path: &str) -> Result<bool> {
        Ok(self.sftp.metadata(path).await.map_err(sftp_err)?.is_dir())
    }

    /// Télécharge un fichier distant vers `local`. Rend le nombre d'octets.
    pub async fn download(&self, remote: &str, local: &Path) -> Result<u64> {
        let mut src = self.sftp.open(remote).await.map_err(sftp_err)?;
        let mut dst = tokio::fs::File::create(local).await?;
        let n = tokio::io::copy(&mut src, &mut dst).await?;
        dst.flush().await?;
        Ok(n)
    }

    /// Envoie un fichier local vers `remote` (écrasé s'il existe).
    pub async fn upload(&self, local: &Path, remote: &str) -> Result<u64> {
        let mut src = tokio::fs::File::open(local).await?;
        let mut dst = self.sftp.create(remote).await.map_err(sftp_err)?;
        let n = tokio::io::copy(&mut src, &mut dst).await?;
        dst.shutdown().await?;
        Ok(n)
    }

    /// Écrit des octets dans un fichier distant (envoi depuis la GUI).
    pub async fn write(&self, remote: &str, data: &[u8]) -> Result<()> {
        let mut dst = self.sftp.create(remote).await.map_err(sftp_err)?;
        dst.write_all(data).await?;
        dst.shutdown().await?;
        Ok(())
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.sftp.create_dir(path).await.map_err(sftp_err)
    }

    /// Supprime un fichier ou un dossier vide.
    pub async fn remove(&self, path: &str, is_dir: bool) -> Result<()> {
        if is_dir {
            self.sftp.remove_dir(path).await.map_err(sftp_err)
        } else {
            self.sftp.remove_file(path).await.map_err(sftp_err)
        }
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.sftp.rename(from, to).await.map_err(sftp_err)
    }

    /// Ferme la session et la connexion.
    pub async fn close(self) {
        let _ = self.sftp.close().await;
        let _ = self
            .ssh
            .disconnect(Disconnect::ByApplication, "", "fr")
            .await;
    }
}

#[cfg(test)]
mod tests;
