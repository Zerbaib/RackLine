//! Tables `sites` et `instances` : lien entre les sites.

use sqlx::Row;
use sqlx::mysql::MySqlRow;

use super::Db;
use crate::model::{Id, Instance, Site};
use crate::{Error, Result};

fn row_to_site(r: MySqlRow) -> Site {
    Site {
        id: r.get("id"),
        name: r.get("name"),
    }
}

impl Db {
    /// Tous les sites, triés par nom.
    pub async fn sites(&self) -> Result<Vec<Site>> {
        Ok(sqlx::query("SELECT id, name FROM sites ORDER BY name")
            .fetch_all(self.pool())
            .await?
            .into_iter()
            .map(row_to_site)
            .collect())
    }

    /// Site de ce nom, créé s'il n'existe pas.
    pub async fn ensure_site(&self, name: &str) -> Result<Site> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("nom de site vide".into()));
        }
        // Deux postes peuvent créer le même site en même temps.
        sqlx::query("INSERT IGNORE INTO sites (name) VALUES (?)")
            .bind(name)
            .execute(self.pool())
            .await?;
        sqlx::query("SELECT id, name FROM sites WHERE name = ?")
            .bind(name)
            .fetch_optional(self.pool())
            .await?
            .map(row_to_site)
            .ok_or_else(|| Error::NotFound(format!("site « {name} »")))
    }

    /// Toutes les instances, avec l'âge de leur dernier signe de vie
    /// (horloge de la base : celles des postes peuvent différer).
    pub async fn instances(&self) -> Result<Vec<Instance>> {
        Ok(sqlx::query(
            "SELECT uid, site_id, name, addresses,
                    CAST(TIMESTAMPDIFF(SECOND, seen_at, UTC_TIMESTAMP()) AS SIGNED) AS age
             FROM instances ORDER BY name, uid",
        )
        .fetch_all(self.pool())
        .await?
        .into_iter()
        .map(|r| Instance {
            uid: r.get("uid"),
            site_id: r.get("site_id"),
            name: r.get("name"),
            addresses: r
                .get::<String, _>("addresses")
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            age: r.get("age"),
        })
        .collect())
    }

    /// Annonce une instance (à répéter : c'est aussi son signe de vie) et
    /// rend son site. Si elle change de nom de site et qu'elle était seule
    /// sur l'ancien, le site est renommé et garde ses hôtes.
    pub async fn announce_instance(
        &self,
        uid: &str,
        site: &str,
        name: &str,
        addresses: &[String],
    ) -> Result<Site> {
        let target = site.trim();
        let current: Option<(Id, String)> = sqlx::query_as(
            "SELECT s.id, s.name FROM instances i JOIN sites s ON s.id = i.site_id WHERE i.uid = ?",
        )
        .bind(uid)
        .fetch_optional(self.pool())
        .await?;
        if let Some((id, old)) = current
            && old != target
            && !target.is_empty()
        {
            let others: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM instances WHERE site_id = ? AND uid <> ?")
                    .bind(id)
                    .bind(uid)
                    .fetch_one(self.pool())
                    .await?;
            let taken = self
                .sites()
                .await?
                .iter()
                .any(|s| s.id != id && s.name.to_lowercase() == target.to_lowercase());
            if others == 0 && !taken {
                sqlx::query("UPDATE sites SET name = ? WHERE id = ?")
                    .bind(target)
                    .bind(id)
                    .execute(self.pool())
                    .await?;
            }
        }
        let site = self.ensure_site(target).await?;
        sqlx::query(
            "INSERT INTO instances (uid, site_id, name, addresses, seen_at)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP())
             ON DUPLICATE KEY UPDATE site_id = VALUES(site_id), name = VALUES(name),
                addresses = VALUES(addresses), seen_at = VALUES(seen_at)",
        )
        .bind(uid)
        .bind(site.id)
        .bind(name)
        .bind(addresses.join(" "))
        .execute(self.pool())
        .await?;
        Ok(site)
    }

    /// Recule le dernier signe de vie d'une instance (tests).
    #[cfg(any(test, feature = "testing"))]
    pub async fn vieillir_instance(&self, uid: &str, secondes: i64) -> Result<()> {
        sqlx::query(
            "UPDATE instances SET seen_at = UTC_TIMESTAMP() - INTERVAL ? SECOND WHERE uid = ?",
        )
        .bind(secondes)
        .bind(uid)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Retire une instance, et son site s'il ne sert plus à rien (ni
    /// instance, ni hôte).
    pub async fn delete_instance(&self, uid: &str) -> Result<()> {
        sqlx::query("DELETE FROM instances WHERE uid = ?")
            .bind(uid)
            .execute(self.pool())
            .await?;
        sqlx::query(
            "DELETE FROM sites WHERE id NOT IN (SELECT site_id FROM instances)
             AND id NOT IN (SELECT site_id FROM hosts WHERE site_id IS NOT NULL)",
        )
        .execute(self.pool())
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::Error;
    use crate::model::NewHost;
    use crate::testing::test_db;

    #[tokio::test]
    async fn annonce_renommage_et_retrait() {
        let Some(db) = test_db().await else { return };
        let adr = vec![
            "wg:10.66.0.2:8487".to_owned(),
            "192.168.1.5:8487".to_owned(),
        ];
        assert!(matches!(
            db.announce_instance("a", " ", "pc", &adr).await,
            Err(Error::Invalid(_))
        ));
        let maison = db
            .announce_instance("a", "Maison", "pc", &adr)
            .await
            .unwrap();
        let i = db.instances().await.unwrap();
        assert_eq!(
            (i[0].site_id, &i[0].addresses, i[0].online()),
            (maison.id, &adr, true)
        );

        // Seule sur son site : il est renommé, ses hôtes suivent.
        let h = db
            .create_host(&NewHost {
                name: "nas".into(),
                address: "192.168.1.9".into(),
                port: 22,
                site_id: Some(maison.id),
                ..Default::default()
            })
            .await
            .unwrap();
        let r = db
            .announce_instance("a", "Principale", "pc", &adr)
            .await
            .unwrap();
        assert_eq!(r.id, maison.id);
        assert_eq!(db.sites().await.unwrap().len(), 1);

        // À deux sur le site : celui qui part crée le sien.
        db.announce_instance("b", "principale", "pi", &[])
            .await
            .unwrap();
        let b = db
            .announce_instance("b", "Secondaire", "pi", &[])
            .await
            .unwrap();
        assert_ne!(b.id, maison.id);
        // Nom déjà pris : l'instance rejoint ce site.
        let b2 = db
            .announce_instance("b", "Principale", "pi", &[])
            .await
            .unwrap();
        assert_eq!(b2.id, maison.id);

        db.delete_instance("b").await.unwrap();
        db.delete_instance("a").await.unwrap();
        // Le site vide part, celui qui a un hôte reste.
        let s = db.sites().await.unwrap();
        assert_eq!(s.iter().map(|s| s.id).collect::<Vec<_>>(), [maison.id]);
        assert_eq!(db.host(h.id).await.unwrap().site_id, Some(maison.id));
    }
}
