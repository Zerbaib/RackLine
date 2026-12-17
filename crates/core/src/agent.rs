//! Agent de déverrouillage (Unix).
//!
//! `rackline unlock` lance un petit processus qui garde les clés dérivées
//! en mémoire, comme `ssh-agent`, pour ne pas retaper le mot de passe
//! maître à chaque commande. Il écoute sur une socket Unix en `0600` dans
//! le dossier d'exécution de l'utilisateur et oublie les clés après le
//! délai d'inactivité ou sur `rackline lock`.
//!
//! Protocole : une ligne de commande, une ligne de réponse.
//! - `GET`    → `OK <clé locale hex> <clé base hex>` ou `LOCKED`
//! - `LOCK`   → `OK` (l'agent s'arrête)
//! - `STATUS` → `OK <secondes avant verrouillage>`

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use zeroize::Zeroizing;

use crate::vault::{KEY_LEN, MasterKey};
use crate::workspace::Keys;
use crate::{Error, Result};

/// Chemin de la socket de l'agent.
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("RACKLINE_AGENT_SOCK") {
        return PathBuf::from(p);
    }
    let dir = dirs::runtime_dir().unwrap_or_else(std::env::temp_dir);
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    dir.join(format!("rackline-agent-{user}.sock"))
}

fn parse_key(s: &str) -> Result<MasterKey> {
    let v =
        Zeroizing::new(hex::decode(s).map_err(|_| Error::Crypto("clé d'agent invalide".into()))?);
    let arr: [u8; KEY_LEN] = v
        .as_slice()
        .try_into()
        .map_err(|_| Error::Crypto("clé d'agent invalide".into()))?;
    Ok(MasterKey::from_bytes(arr))
}

#[cfg(unix)]
mod imp {
    use super::*;
    use tokio::net::{UnixListener, UnixStream};

    async fn request(cmd: &str) -> Result<Option<String>> {
        let Ok(mut s) = UnixStream::connect(socket_path()).await else {
            return Ok(None);
        };
        s.write_all(format!("{cmd}\n").as_bytes()).await?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).await?;
        Ok(Some(line.trim_end().to_owned()))
    }

    /// Clés détenues par l'agent, s'il tourne et n'est pas verrouillé.
    pub async fn get_keys() -> Result<Option<Keys>> {
        let Some(line) = request("GET").await? else {
            return Ok(None);
        };
        let line = Zeroizing::new(line);
        let mut it = line.split(' ');
        match (it.next(), it.next(), it.next()) {
            (Some("OK"), Some(l), Some(d)) => Ok(Some(Keys {
                local: parse_key(l)?,
                db: parse_key(d)?,
            })),
            _ => Ok(None),
        }
    }

    /// Demande à l'agent d'oublier les clés et de s'arrêter.
    pub async fn lock() -> Result<bool> {
        Ok(request("LOCK").await?.is_some())
    }

    /// Secondes restantes avant verrouillage, ou `None` sans agent.
    pub async fn status() -> Result<Option<u64>> {
        Ok(request("STATUS")
            .await?
            .and_then(|l| l.strip_prefix("OK ").and_then(|n| n.parse().ok())))
    }

    /// Fait tourner l'agent jusqu'au verrouillage.
    pub async fn serve(keys: Keys, lock_after: Duration) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let path = socket_path();
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let mut keys = Some(keys);
        let mut last = Instant::now();
        let tick = Duration::from_secs(1);
        loop {
            let accepted = tokio::time::timeout(tick, listener.accept()).await;
            if last.elapsed() >= lock_after {
                break;
            }
            let Ok(Ok((stream, _))) = accepted else {
                continue;
            };
            // Seul le propriétaire de l'agent peut lui parler.
            match stream.peer_cred() {
                Ok(c) if c.uid() == socket_owner_uid() => {}
                _ => continue,
            }
            let (r, mut w) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(r).read_line(&mut line).await.is_err() {
                continue;
            }
            match line.trim() {
                "GET" => {
                    last = Instant::now();
                    let reply = match &keys {
                        Some(k) => Zeroizing::new(format!(
                            "OK {} {}\n",
                            hex::encode(k.local.expose_bytes()),
                            hex::encode(k.db.expose_bytes())
                        )),
                        None => Zeroizing::new("LOCKED\n".to_owned()),
                    };
                    let _ = w.write_all(reply.as_bytes()).await;
                }
                "STATUS" => {
                    let left = lock_after.saturating_sub(last.elapsed()).as_secs();
                    let _ = w.write_all(format!("OK {left}\n").as_bytes()).await;
                }
                "LOCK" => {
                    keys = None;
                    let _ = w.write_all(b"OK\n").await;
                    break;
                }
                _ => {
                    let _ = w.write_all(b"ERR\n").await;
                }
            }
        }
        drop(keys);
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    fn socket_owner_uid() -> u32 {
        // Propriétaire de la socket = utilisateur courant.
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(socket_path())
            .map(|m| m.uid())
            .unwrap_or(u32::MAX)
    }
}

#[cfg(not(unix))]
mod imp {
    use super::*;

    pub async fn get_keys() -> Result<Option<Keys>> {
        Ok(None)
    }
    pub async fn lock() -> Result<bool> {
        Ok(false)
    }
    pub async fn status() -> Result<Option<u64>> {
        Ok(None)
    }
    pub async fn serve(_keys: Keys, _lock_after: Duration) -> Result<()> {
        Err(Error::Config("agent disponible seulement sous Unix".into()))
    }
}

pub use imp::{get_keys, lock, serve, status};

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::vault::{KdfParams, VaultMeta};

    #[tokio::test]
    async fn agent_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rl-agent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY : test isolé, variable propre à ce processus.
        unsafe { std::env::set_var("RACKLINE_AGENT_SOCK", dir.join("a.sock")) };
        let (_, k1) = VaultMeta::create(b"a", KdfParams::insecure_for_tests()).unwrap();
        let (_, k2) = VaultMeta::create(b"b", KdfParams::insecure_for_tests()).unwrap();
        let keys = Keys {
            local: k1.clone(),
            db: k2.clone(),
        };
        let h = tokio::spawn(serve(keys, Duration::from_secs(60)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        let got = get_keys().await.unwrap().unwrap();
        assert_eq!(got.local.expose_bytes(), k1.expose_bytes());
        assert_eq!(got.db.expose_bytes(), k2.expose_bytes());
        assert!(status().await.unwrap().unwrap() > 50);
        assert!(lock().await.unwrap());
        h.await.unwrap().unwrap();
        assert!(get_keys().await.unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
