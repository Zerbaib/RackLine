//! Tables `credentials`, `ssh_keys` et `wg_profiles`.
//!
//! Les secrets sont chiffrés ici, avant l'écriture, et ne sont déchiffrés
//! qu'à la demande. Chaque table a sa propre AAD : un chiffré recopié dans
//! une autre table ne se déchiffre pas.

use sqlx::Row;
use zeroize::Zeroizing;

use super::Db;
use crate::model::{Credential, Id, SshKey, WgProfile};
use crate::vault::{MasterKey, Sealed};
use crate::{Error, Result};

/// AAD des mots de passe.
pub const AAD_CREDENTIAL: &[u8] = b"credentials.secret";
/// AAD des clés privées SSH.
pub const AAD_SSH_KEY: &[u8] = b"ssh_keys.private_key";
/// AAD des clés privées WireGuard.
pub const AAD_WG_KEY: &[u8] = b"wg_profiles.private_key";

impl Credential {
    /// Mot de passe en clair, effacé après usage.
    pub fn secret(&self, key: &MasterKey) -> Result<Zeroizing<String>> {
        key.open_str(
            &Sealed {
                nonce: self.nonce.clone(),
                ciphertext: self.secret_enc.clone(),
            },
            AAD_CREDENTIAL,
        )
    }
}

impl SshKey {
    /// Clé privée (format OpenSSH) en clair, effacée après usage.
    pub fn private_key(&self, key: &MasterKey) -> Result<Zeroizing<String>> {
        key.open_str(
            &Sealed {
                nonce: self.nonce.clone(),
                ciphertext: self.private_key_enc.clone(),
            },
            AAD_SSH_KEY,
        )
    }
}

impl WgProfile {
    /// Clé privée WireGuard (base64) en clair, effacée après usage.
    pub fn private_key(&self, key: &MasterKey) -> Result<Zeroizing<String>> {
        key.open_str(
            &Sealed {
                nonce: self.nonce.clone(),
                ciphertext: self.private_key_enc.clone(),
            },
            AAD_WG_KEY,
        )
    }
}

impl Db {
    // ---------- identifiants ----------

    /// Tous les identifiants (secrets toujours chiffrés).
    pub async fn credentials(&self) -> Result<Vec<Credential>> {
        let rows = sqlx::query(
            "SELECT id, name, username, secret_enc, nonce FROM credentials ORDER BY name",
        )
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| Credential {
                id: r.get("id"),
                name: r.get("name"),
                username: r.get("username"),
                secret_enc: r.get("secret_enc"),
                nonce: r.get("nonce"),
            })
            .collect())
    }

    /// Identifiant par id.
    pub async fn credential(&self, id: Id) -> Result<Credential> {
        self.credentials()
            .await?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| Error::NotFound(format!("identifiant {id}")))
    }

    /// Enregistre un identifiant ; le mot de passe est chiffré avant l'envoi.
    pub async fn create_credential(
        &self,
        key: &MasterKey,
        name: &str,
        username: &str,
        password: &str,
    ) -> Result<Id> {
        let s = key.seal_str(password, AAD_CREDENTIAL)?;
        self.create_credential_sealed(name, username, &s).await
    }

    /// Enregistre un identifiant dont le mot de passe est déjà chiffré
    /// (serveur RackLine : le chiffrement est fait sur le poste).
    pub async fn create_credential_sealed(
        &self,
        name: &str,
        username: &str,
        s: &Sealed,
    ) -> Result<Id> {
        Ok(sqlx::query(
            "INSERT INTO credentials (name, username, secret_enc, nonce) VALUES (?, ?, ?, ?)",
        )
        .bind(name.trim())
        .bind(username)
        .bind(&s.ciphertext)
        .bind(&s.nonce)
        .execute(self.pool())
        .await?
        .last_insert_id() as Id)
    }

    /// Change le mot de passe d'un identifiant.
    pub async fn update_credential_secret(
        &self,
        key: &MasterKey,
        id: Id,
        password: &str,
    ) -> Result<()> {
        let s = key.seal_str(password, AAD_CREDENTIAL)?;
        self.update_credential_sealed(id, &s).await
    }

    /// Remplace le mot de passe chiffré d'un identifiant.
    pub async fn update_credential_sealed(&self, id: Id, s: &Sealed) -> Result<()> {
        sqlx::query("UPDATE credentials SET secret_enc = ?, nonce = ? WHERE id = ?")
            .bind(&s.ciphertext)
            .bind(&s.nonce)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Supprime un identifiant (les hôtes qui l'utilisaient le perdent).
    pub async fn delete_credential(&self, id: Id) -> Result<()> {
        sqlx::query("DELETE FROM credentials WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    // ---------- clés SSH ----------

    /// Toutes les clés SSH (parties privées chiffrées).
    pub async fn ssh_keys(&self) -> Result<Vec<SshKey>> {
        let rows = sqlx::query(
            "SELECT id, name, key_type, public_key, private_key_enc, nonce FROM ssh_keys ORDER BY name",
        )
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| SshKey {
                id: r.get("id"),
                name: r.get("name"),
                key_type: r.get("key_type"),
                public_key: r.get("public_key"),
                private_key_enc: r.get("private_key_enc"),
                nonce: r.get("nonce"),
            })
            .collect())
    }

    /// Clé SSH par id.
    pub async fn ssh_key(&self, id: Id) -> Result<SshKey> {
        self.ssh_keys()
            .await?
            .into_iter()
            .find(|k| k.id == id)
            .ok_or_else(|| Error::NotFound(format!("clé SSH {id}")))
    }

    /// Clé SSH par nom.
    pub async fn ssh_key_by_name(&self, name: &str) -> Result<SshKey> {
        self.ssh_keys()
            .await?
            .into_iter()
            .find(|k| k.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| Error::NotFound(format!("clé SSH « {name} »")))
    }

    /// Enregistre une clé SSH ; la partie privée est chiffrée avant l'envoi.
    pub async fn create_ssh_key(
        &self,
        key: &MasterKey,
        name: &str,
        key_type: &str,
        public_key: &str,
        private_key: &str,
    ) -> Result<Id> {
        let s = key.seal_str(private_key, AAD_SSH_KEY)?;
        self.create_ssh_key_sealed(name, key_type, public_key, &s)
            .await
    }

    /// Enregistre une clé SSH dont la partie privée est déjà chiffrée.
    pub async fn create_ssh_key_sealed(
        &self,
        name: &str,
        key_type: &str,
        public_key: &str,
        s: &Sealed,
    ) -> Result<Id> {
        Ok(sqlx::query(
            "INSERT INTO ssh_keys (name, key_type, public_key, private_key_enc, nonce) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(name.trim())
        .bind(key_type)
        .bind(public_key)
        .bind(&s.ciphertext)
        .bind(&s.nonce)
        .execute(self.pool())
        .await?
        .last_insert_id() as Id)
    }

    /// Supprime une clé SSH.
    pub async fn delete_ssh_key(&self, id: Id) -> Result<()> {
        sqlx::query("DELETE FROM ssh_keys WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    // ---------- profils WireGuard ----------

    /// Tous les profils WireGuard (clés privées chiffrées).
    pub async fn wg_profiles(&self) -> Result<Vec<WgProfile>> {
        let rows = sqlx::query(
            "SELECT id, name, address, private_key_enc, nonce, peer_public_key, endpoint, allowed_ips
             FROM wg_profiles ORDER BY name",
        )
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| WgProfile {
                id: r.get("id"),
                name: r.get("name"),
                address: r.get("address"),
                private_key_enc: r.get("private_key_enc"),
                nonce: r.get("nonce"),
                peer_public_key: r.get("peer_public_key"),
                endpoint: r.get("endpoint"),
                allowed_ips: r.get("allowed_ips"),
            })
            .collect())
    }

    /// Enregistre un profil WireGuard ; la clé privée est chiffrée.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_wg_profile(
        &self,
        key: &MasterKey,
        name: &str,
        address: &str,
        private_key: &str,
        peer_public_key: &str,
        endpoint: &str,
        allowed_ips: &str,
    ) -> Result<Id> {
        let s = key.seal_str(private_key, AAD_WG_KEY)?;
        Ok(sqlx::query(
            "INSERT INTO wg_profiles (name, address, private_key_enc, nonce, peer_public_key, endpoint, allowed_ips)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(name.trim())
        .bind(address)
        .bind(&s.ciphertext)
        .bind(&s.nonce)
        .bind(peer_public_key)
        .bind(endpoint)
        .bind(allowed_ips)
        .execute(self.pool())
        .await?
        .last_insert_id() as Id)
    }

    /// Supprime un profil WireGuard.
    pub async fn delete_wg_profile(&self, id: Id) -> Result<()> {
        sqlx::query("DELETE FROM wg_profiles WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::test_db;
    use crate::vault::{KdfParams, VaultMeta};

    #[tokio::test]
    async fn secrets_stored_encrypted() {
        let Some(db) = test_db().await else { return };
        let (_, key) = VaultMeta::create(b"pw", KdfParams::insecure_for_tests()).unwrap();

        let cid = db
            .create_credential(&key, "admin-lan", "admin", "s3cr3t!")
            .await
            .unwrap();
        let raw: Vec<u8> = sqlx::query_scalar("SELECT secret_enc FROM credentials WHERE id = ?")
            .bind(cid)
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert!(!raw.windows(7).any(|w| w == b"s3cr3t!"));
        let c = db.credential(cid).await.unwrap();
        assert_eq!(c.secret(&key).unwrap().as_str(), "s3cr3t!");
        db.update_credential_secret(&key, cid, "nouveau")
            .await
            .unwrap();
        assert_eq!(
            db.credential(cid)
                .await
                .unwrap()
                .secret(&key)
                .unwrap()
                .as_str(),
            "nouveau"
        );

        let kid = db
            .create_ssh_key(
                &key,
                "hugo-ed25519",
                "ssh-ed25519",
                "ssh-ed25519 AAAA…",
                "-----BEGIN…",
            )
            .await
            .unwrap();
        let k = db.ssh_key_by_name("HUGO-ED25519").await.unwrap();
        assert_eq!(k.id, kid);
        assert_eq!(k.private_key(&key).unwrap().as_str(), "-----BEGIN…");

        db.create_wg_profile(
            &key,
            "maison",
            "10.66.0.2/32",
            "wgpriv",
            "peerpub",
            "vpn:51820",
            "0.0.0.0/0",
        )
        .await
        .unwrap();
        let p = &db.wg_profiles().await.unwrap()[0];
        assert_eq!(p.private_key(&key).unwrap().as_str(), "wgpriv");
    }
}
