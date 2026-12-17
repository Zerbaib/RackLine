//! Table `categories`.

use sqlx::Row;
use sqlx::mysql::MySqlRow;

use super::Db;
use crate::model::{Category, Id};
use crate::{Error, Result};

fn row_to_category(r: MySqlRow) -> Category {
    Category {
        id: r.get("id"),
        parent_id: r.get("parent_id"),
        name: r.get("name"),
        position: r.get("position"),
    }
}

impl Db {
    /// Toutes les catégories, triées par parent puis position.
    pub async fn categories(&self) -> Result<Vec<Category>> {
        let rows = sqlx::query(
            "SELECT id, parent_id, name, position FROM categories ORDER BY parent_id, position, name",
        )
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(row_to_category).collect())
    }

    /// Une catégorie par identifiant.
    pub async fn category(&self, id: Id) -> Result<Category> {
        sqlx::query("SELECT id, parent_id, name, position FROM categories WHERE id = ?")
            .bind(id)
            .fetch_optional(self.pool())
            .await?
            .map(row_to_category)
            .ok_or_else(|| Error::NotFound(format!("catégorie {id}")))
    }

    /// Crée une catégorie, placée en dernier sous son parent.
    pub async fn create_category(&self, parent_id: Option<Id>, name: &str) -> Result<Category> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("nom de catégorie vide".into()));
        }
        let position: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM categories WHERE parent_id <=> ?",
        )
        .bind(parent_id)
        .fetch_one(self.pool())
        .await?;
        let id = sqlx::query("INSERT INTO categories (parent_id, name, position) VALUES (?, ?, ?)")
            .bind(parent_id)
            .bind(name)
            .bind(position)
            .execute(self.pool())
            .await?
            .last_insert_id() as Id;
        Ok(Category {
            id,
            parent_id,
            name: name.to_owned(),
            position,
        })
    }

    /// Renomme une catégorie.
    pub async fn rename_category(&self, id: Id, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("nom de catégorie vide".into()));
        }
        let n = sqlx::query("UPDATE categories SET name = ? WHERE id = ?")
            .bind(name)
            .bind(id)
            .execute(self.pool())
            .await?
            .rows_affected();
        if n == 0 {
            self.category(id).await?;
        }
        Ok(())
    }

    /// Déplace une catégorie sous un autre parent (ou à la racine), en
    /// dernière position. Refuse de la placer sous elle-même ou sous une de
    /// ses descendantes.
    pub async fn move_category(&self, id: Id, new_parent: Option<Id>) -> Result<()> {
        let all = self.categories().await?;
        if let Some(p) = new_parent {
            if crate::tree::is_descendant_or_self(&all, p, id) {
                return Err(Error::Invalid(
                    "une catégorie ne peut pas être déplacée dans elle-même".into(),
                ));
            }
            if !all.iter().any(|c| c.id == p) {
                return Err(Error::NotFound(format!("catégorie {p}")));
            }
        }
        let position: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM categories WHERE parent_id <=> ?",
        )
        .bind(new_parent)
        .fetch_one(self.pool())
        .await?;
        sqlx::query("UPDATE categories SET parent_id = ?, position = ? WHERE id = ?")
            .bind(new_parent)
            .bind(position)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Change la position d'une catégorie parmi ses sœurs.
    pub async fn set_category_position(&self, id: Id, position: i32) -> Result<()> {
        sqlx::query("UPDATE categories SET position = ? WHERE id = ?")
            .bind(position)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Remonte (`delta = -1`) ou descend (`delta = 1`) une catégorie parmi
    /// ses sœurs, en renumérotant les positions.
    pub async fn shift_category(&self, id: Id, delta: i32) -> Result<()> {
        let all = self.categories().await?;
        let me = all
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(|| Error::NotFound(format!("catégorie {id}")))?;
        let mut siblings: Vec<&Category> =
            all.iter().filter(|c| c.parent_id == me.parent_id).collect();
        siblings.sort_by(|a, b| (a.position, &a.name).cmp(&(b.position, &b.name)));
        let idx = siblings.iter().position(|c| c.id == id).unwrap_or(0) as i32;
        let target = (idx + delta).clamp(0, siblings.len() as i32 - 1) as usize;
        let moved = siblings.remove(idx as usize);
        siblings.insert(target, moved);
        let mut tx = self.pool().begin().await?;
        for (pos, c) in siblings.iter().enumerate() {
            sqlx::query("UPDATE categories SET position = ? WHERE id = ?")
                .bind(pos as i32)
                .bind(c.id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Supprime une catégorie et ses sous-catégories. Les hôtes qu'elles
    /// contenaient restent, sans catégorie.
    pub async fn delete_category(&self, id: Id) -> Result<()> {
        let n = sqlx::query("DELETE FROM categories WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?
            .rows_affected();
        if n == 0 {
            return Err(Error::NotFound(format!("catégorie {id}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::Error;
    use crate::db::testing::test_db;

    #[tokio::test]
    async fn category_crud_and_move() {
        let Some(db) = test_db().await else { return };
        let homelab = db.create_category(None, "Homelab").await.unwrap();
        let reseau = db
            .create_category(Some(homelab.id), "Réseau")
            .await
            .unwrap();
        let vps = db.create_category(None, "VPS clients").await.unwrap();
        assert_eq!(vps.position, 1);

        db.rename_category(reseau.id, "Réseau cœur").await.unwrap();
        assert_eq!(db.category(reseau.id).await.unwrap().name, "Réseau cœur");

        assert!(matches!(
            db.move_category(homelab.id, Some(reseau.id)).await,
            Err(Error::Invalid(_))
        ));
        db.move_category(reseau.id, Some(vps.id)).await.unwrap();
        assert_eq!(
            db.category(reseau.id).await.unwrap().parent_id,
            Some(vps.id)
        );

        db.shift_category(vps.id, -1).await.unwrap();
        let roots: Vec<String> = db
            .categories()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.parent_id.is_none())
            .map(|c| c.name)
            .collect();
        assert_eq!(roots, ["VPS clients", "Homelab"]);

        db.delete_category(vps.id).await.unwrap();
        assert_eq!(db.categories().await.unwrap().len(), 1);
    }
}
