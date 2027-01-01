//! Table `hosts`.

use sqlx::Row;
use sqlx::mysql::MySqlRow;

use super::Db;
use crate::model::{Host, Id, NewHost};
use crate::{Error, Result};

const COLUMNS: &str = "id, category_id, name, address, port, kind, credential_id, ssh_key_id, wg_profile_id, notes, site_id";

fn row_to_host(r: MySqlRow) -> Result<Host> {
    let kind: String = r.get("kind");
    Ok(Host {
        id: r.get("id"),
        category_id: r.get("category_id"),
        name: r.get("name"),
        address: r.get("address"),
        port: r.get("port"),
        kind: kind.parse()?,
        credential_id: r.get("credential_id"),
        ssh_key_id: r.get("ssh_key_id"),
        wg_profile_id: r.get("wg_profile_id"),
        notes: r.get("notes"),
        site_id: r.get("site_id"),
    })
}

fn validate(h: &NewHost) -> Result<()> {
    if h.name.trim().is_empty() {
        return Err(Error::Invalid("nom d'hôte vide".into()));
    }
    if h.address.trim().is_empty() {
        return Err(Error::Invalid("adresse vide".into()));
    }
    if h.port == 0 {
        return Err(Error::Invalid("port 0".into()));
    }
    Ok(())
}

impl Db {
    /// Tous les hôtes, triés par nom.
    pub async fn hosts(&self) -> Result<Vec<Host>> {
        sqlx::query(&format!("SELECT {COLUMNS} FROM hosts ORDER BY name"))
            .fetch_all(self.pool())
            .await?
            .into_iter()
            .map(row_to_host)
            .collect()
    }

    /// Hôte par identifiant.
    pub async fn host(&self, id: Id) -> Result<Host> {
        sqlx::query(&format!("SELECT {COLUMNS} FROM hosts WHERE id = ?"))
            .bind(id)
            .fetch_optional(self.pool())
            .await?
            .map(row_to_host)
            .transpose()?
            .ok_or_else(|| Error::NotFound(format!("hôte {id}")))
    }

    /// Hôte par nom exact (insensible à la casse).
    pub async fn host_by_name(&self, name: &str) -> Result<Host> {
        sqlx::query(&format!("SELECT {COLUMNS} FROM hosts WHERE name = ?"))
            .bind(name)
            .fetch_optional(self.pool())
            .await?
            .map(row_to_host)
            .transpose()?
            .ok_or_else(|| Error::NotFound(format!("hôte « {name} »")))
    }

    /// Crée un hôte.
    pub async fn create_host(&self, h: &NewHost) -> Result<Host> {
        validate(h)?;
        let id = sqlx::query(
            "INSERT INTO hosts (category_id, name, address, port, kind, credential_id, ssh_key_id, wg_profile_id, notes, site_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(h.category_id)
        .bind(h.name.trim())
        .bind(h.address.trim())
        .bind(h.port)
        .bind(h.kind.as_str())
        .bind(h.credential_id)
        .bind(h.ssh_key_id)
        .bind(h.wg_profile_id)
        .bind(&h.notes)
        .bind(h.site_id)
        .execute(self.pool())
        .await?
        .last_insert_id() as Id;
        self.host(id).await
    }

    /// Met à jour un hôte.
    pub async fn update_host(&self, id: Id, h: &NewHost) -> Result<Host> {
        validate(h)?;
        sqlx::query(
            "UPDATE hosts SET category_id = ?, name = ?, address = ?, port = ?, kind = ?,
             credential_id = ?, ssh_key_id = ?, wg_profile_id = ?, notes = ?, site_id = ? WHERE id = ?",
        )
        .bind(h.category_id)
        .bind(h.name.trim())
        .bind(h.address.trim())
        .bind(h.port)
        .bind(h.kind.as_str())
        .bind(h.credential_id)
        .bind(h.ssh_key_id)
        .bind(h.wg_profile_id)
        .bind(&h.notes)
        .bind(h.site_id)
        .bind(id)
        .execute(self.pool())
        .await?;
        self.host(id).await
    }

    /// Déplace un hôte dans une autre catégorie.
    pub async fn move_host(&self, id: Id, category_id: Option<Id>) -> Result<()> {
        sqlx::query("UPDATE hosts SET category_id = ? WHERE id = ?")
            .bind(category_id)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Supprime un hôte (et ses empreintes connues).
    pub async fn delete_host(&self, id: Id) -> Result<()> {
        let n = sqlx::query("DELETE FROM hosts WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?
            .rows_affected();
        if n == 0 {
            return Err(Error::NotFound(format!("hôte {id}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::model::{HostKind, NewHost};
    use crate::testing::test_db;

    #[tokio::test]
    async fn host_crud() {
        let Some(db) = test_db().await else { return };
        let cat = db.create_category(None, "Homelab").await.unwrap();
        let new = NewHost {
            category_id: Some(cat.id),
            name: "rb5009".into(),
            address: "192.168.88.1".into(),
            port: 22,
            kind: HostKind::RouterOs,
            ..Default::default()
        };
        let h = db.create_host(&new).await.unwrap();
        assert_eq!(h.kind, HostKind::RouterOs);
        assert_eq!(db.host_by_name("RB5009").await.unwrap().id, h.id);

        let mut upd = new.clone();
        upd.port = 2222;
        assert_eq!(db.update_host(h.id, &upd).await.unwrap().port, 2222);

        db.delete_category(cat.id).await.unwrap();
        assert_eq!(db.host(h.id).await.unwrap().category_id, None);

        let dup = NewHost {
            category_id: None,
            ..new.clone()
        };
        assert!(db.create_host(&dup).await.is_err(), "nom unique");
        db.delete_host(h.id).await.unwrap();
        assert!(db.hosts().await.unwrap().is_empty());
    }
}
