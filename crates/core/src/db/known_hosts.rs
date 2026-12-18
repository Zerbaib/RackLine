//! Table `known_hosts` : empreintes des clés d'hôtes SSH (TOFU).

use super::Db;
use crate::Result;
use crate::model::{Id, KnownHost};

/// Résultat de la vérification d'une clé d'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    /// Empreinte déjà connue et identique.
    Trusted,
    /// Première connexion : aucune empreinte de ce type.
    Unknown,
    /// L'empreinte a changé : possible attaque de l'homme du milieu.
    Changed { expected: String },
}

impl Db {
    /// Empreintes connues d'un hôte.
    pub async fn known_hosts(&self, host_id: Id) -> Result<Vec<KnownHost>> {
        let rows: Vec<(Id, String, String)> = sqlx::query_as(
            "SELECT host_id, key_type, fingerprint FROM known_hosts WHERE host_id = ? ORDER BY key_type",
        )
        .bind(host_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(host_id, key_type, fingerprint)| KnownHost {
                host_id,
                key_type,
                fingerprint,
            })
            .collect())
    }

    /// Toutes les empreintes connues (cache hors ligne).
    pub async fn all_known_hosts(&self) -> Result<Vec<KnownHost>> {
        let rows: Vec<(Id, String, String)> = sqlx::query_as(
            "SELECT host_id, key_type, fingerprint FROM known_hosts ORDER BY host_id, key_type",
        )
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(host_id, key_type, fingerprint)| KnownHost {
                host_id,
                key_type,
                fingerprint,
            })
            .collect())
    }

    /// Compare une clé présentée par le serveur aux empreintes connues.
    pub async fn check_host_key(
        &self,
        host_id: Id,
        key_type: &str,
        fingerprint: &str,
    ) -> Result<HostKeyStatus> {
        let known: Option<String> = sqlx::query_scalar(
            "SELECT fingerprint FROM known_hosts WHERE host_id = ? AND key_type = ?",
        )
        .bind(host_id)
        .bind(key_type)
        .fetch_optional(self.pool())
        .await?;
        Ok(match known {
            None => HostKeyStatus::Unknown,
            Some(f) if f == fingerprint => HostKeyStatus::Trusted,
            Some(expected) => HostKeyStatus::Changed { expected },
        })
    }

    /// Enregistre (ou remplace) l'empreinte d'un hôte.
    pub async fn trust_host_key(
        &self,
        host_id: Id,
        key_type: &str,
        fingerprint: &str,
    ) -> Result<()> {
        sqlx::query("REPLACE INTO known_hosts (host_id, key_type, fingerprint) VALUES (?, ?, ?)")
            .bind(host_id)
            .bind(key_type)
            .bind(fingerprint)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Oublie les empreintes d'un hôte (réinstallation, changement de clé).
    pub async fn forget_host_keys(&self, host_id: Id) -> Result<()> {
        sqlx::query("DELETE FROM known_hosts WHERE host_id = ?")
            .bind(host_id)
            .execute(self.pool())
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::HostKeyStatus;
    use crate::model::NewHost;
    use crate::testing::test_db;

    #[tokio::test]
    async fn tofu_flow() {
        let Some(db) = test_db().await else { return };
        let h = db
            .create_host(&NewHost {
                name: "pve".into(),
                address: "10.0.0.5".into(),
                port: 22,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            db.check_host_key(h.id, "ssh-ed25519", "SHA256:aaa")
                .await
                .unwrap(),
            HostKeyStatus::Unknown
        );
        db.trust_host_key(h.id, "ssh-ed25519", "SHA256:aaa")
            .await
            .unwrap();
        assert_eq!(
            db.check_host_key(h.id, "ssh-ed25519", "SHA256:aaa")
                .await
                .unwrap(),
            HostKeyStatus::Trusted
        );
        assert_eq!(
            db.check_host_key(h.id, "ssh-ed25519", "SHA256:bbb")
                .await
                .unwrap(),
            HostKeyStatus::Changed {
                expected: "SHA256:aaa".into()
            }
        );
        db.forget_host_keys(h.id).await.unwrap();
        assert!(db.known_hosts(h.id).await.unwrap().is_empty());
    }
}
