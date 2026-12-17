//! Arborescence des catégories et des hôtes.

use crate::model::{Category, Id};

/// `candidate` est-elle `ancestor` ou une de ses descendantes ?
pub fn is_descendant_or_self(categories: &[Category], candidate: Id, ancestor: Id) -> bool {
    let mut cur = Some(candidate);
    let mut guard = 0;
    while let Some(id) = cur {
        if id == ancestor {
            return true;
        }
        guard += 1;
        if guard > categories.len() {
            return false;
        }
        cur = categories
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.parent_id);
    }
    false
}
