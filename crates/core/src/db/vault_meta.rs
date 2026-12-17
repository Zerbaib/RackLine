//! Table `vault_meta` : sel Argon2, paramètres et valeur de vérification.

use sqlx::Row;

use super::Db;
use crate::Result;
use crate::vault::{KdfParams, Sealed, VaultMeta};

impl Db {
    /// Métadonnées du coffre, ou `None` si la base est neuve.
    pub async fn vault_meta(&self) -> Result<Option<VaultMeta>> {
        let row = sqlx::query(
            "SELECT salt, m_cost, t_cost, p_cost, check_nonce, check_enc FROM vault_meta WHERE id = 1",
        )
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|r| VaultMeta {
            salt: r.get("salt"),
            params: KdfParams {
                m_cost: r.get("m_cost"),
                t_cost: r.get("t_cost"),
                p_cost: r.get("p_cost"),
            },
            check: Sealed {
                nonce: r.get("check_nonce"),
                ciphertext: r.get("check_enc"),
            },
        }))
    }

    /// Enregistre les métadonnées (création du coffre ou changement de mot
    /// de passe maître).
    pub async fn save_vault_meta(&self, meta: &VaultMeta) -> Result<()> {
        sqlx::query(
            "REPLACE INTO vault_meta (id, salt, m_cost, t_cost, p_cost, check_nonce, check_enc)
             VALUES (1, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&meta.salt)
        .bind(meta.params.m_cost)
        .bind(meta.params.t_cost)
        .bind(meta.params.p_cost)
        .bind(&meta.check.nonce)
        .bind(&meta.check.ciphertext)
        .execute(self.pool())
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::db::testing::test_db;
    use crate::vault::{KdfParams, VaultMeta};

    #[tokio::test]
    async fn vault_meta_roundtrip() {
        let Some(db) = test_db().await else { return };
        assert!(db.vault_meta().await.unwrap().is_none());
        let (meta, _) = VaultMeta::create(b"pw", KdfParams::insecure_for_tests()).unwrap();
        db.save_vault_meta(&meta).await.unwrap();
        let back = db.vault_meta().await.unwrap().unwrap();
        assert_eq!(back, meta);
        back.unlock(b"pw").unwrap();
    }
}
