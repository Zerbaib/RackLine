//! Écritures qu'un poste demande au serveur sur la base de son compte.
//!
//! Une opération par écriture de [`Db`] utile au poste. Les secrets y
//! arrivent déjà chiffrés avec la clé de compte : le serveur les range
//! sans pouvoir les lire. Chaque compte ayant sa propre base, un poste ne
//! peut toucher que ses propres données.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::Db;
use crate::model::{Id, NewHost};
use crate::vault::Sealed;
use crate::{Error, Result};

/// Longueur maximale d'un texte court (nom, utilisateur, type de clé).
const TEXTE_MAX: usize = 255;
/// Longueur maximale d'un chiffré ou d'une clé publique.
const CHIFFRE_MAX: usize = 16 * 1024;

/// Écriture sur la base du compte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    CreerCategorie {
        parent: Option<Id>,
        nom: String,
    },
    RenommerCategorie {
        id: Id,
        nom: String,
    },
    DeplacerCategorie {
        id: Id,
        parent: Option<Id>,
    },
    PositionCategorie {
        id: Id,
        position: i32,
    },
    DecalerCategorie {
        id: Id,
        delta: i32,
    },
    SupprimerCategorie {
        id: Id,
    },
    CreerHote {
        hote: NewHost,
    },
    ModifierHote {
        id: Id,
        hote: NewHost,
    },
    DeplacerHote {
        id: Id,
        categorie: Option<Id>,
    },
    SupprimerHote {
        id: Id,
    },
    CreerIdentifiant {
        nom: String,
        utilisateur: String,
        secret: Sealed,
    },
    ModifierSecretIdentifiant {
        id: Id,
        secret: Sealed,
    },
    SupprimerIdentifiant {
        id: Id,
    },
    CreerCleSsh {
        nom: String,
        type_cle: String,
        publique: String,
        privee: Sealed,
    },
    SupprimerCleSsh {
        id: Id,
    },
    FaireConfiance {
        hote: Id,
        type_cle: String,
        empreinte: String,
    },
    OublierEmpreintes {
        hote: Id,
    },
}

impl Operation {
    /// Vérifie les tailles avant d'écrire (le poste peut être n'importe
    /// qui ayant un compte).
    pub fn verifier(&self) -> Result<()> {
        let court = |s: &str| {
            if s.chars().count() > TEXTE_MAX {
                Err(Error::Invalid(format!(
                    "texte de {TEXTE_MAX} caractères au plus"
                )))
            } else {
                Ok(())
            }
        };
        let chiffre = |s: &Sealed| {
            if s.ciphertext.len() > CHIFFRE_MAX || s.nonce.len() != crate::vault::NONCE_LEN {
                Err(Error::Invalid("chiffré invalide".into()))
            } else {
                Ok(())
            }
        };
        match self {
            Self::CreerCategorie { nom, .. } | Self::RenommerCategorie { nom, .. } => court(nom),
            Self::CreerHote { hote } | Self::ModifierHote { hote, .. } => {
                court(&hote.name)?;
                court(&hote.address)?;
                if hote.notes.len() > CHIFFRE_MAX {
                    return Err(Error::Invalid("notes trop longues".into()));
                }
                Ok(())
            }
            Self::CreerIdentifiant {
                nom,
                utilisateur,
                secret,
            } => {
                court(nom)?;
                court(utilisateur)?;
                chiffre(secret)
            }
            Self::ModifierSecretIdentifiant { secret, .. } => chiffre(secret),
            Self::CreerCleSsh {
                nom,
                type_cle,
                publique,
                privee,
            } => {
                court(nom)?;
                court(type_cle)?;
                if publique.len() > CHIFFRE_MAX {
                    return Err(Error::Invalid("clé publique trop longue".into()));
                }
                chiffre(privee)
            }
            Self::FaireConfiance {
                type_cle,
                empreinte,
                ..
            } => {
                court(type_cle)?;
                court(empreinte)
            }
            _ => Ok(()),
        }
    }

    /// Applique l'opération ; rend l'élément créé ou modifié, sinon `null`.
    pub async fn appliquer(&self, db: &Db) -> Result<Value> {
        self.verifier()?;
        Ok(match self {
            Self::CreerCategorie { parent, nom } => json(&db.create_category(*parent, nom).await?),
            Self::RenommerCategorie { id, nom } => {
                db.rename_category(*id, nom).await?;
                Value::Null
            }
            Self::DeplacerCategorie { id, parent } => {
                db.move_category(*id, *parent).await?;
                Value::Null
            }
            Self::PositionCategorie { id, position } => {
                db.set_category_position(*id, *position).await?;
                Value::Null
            }
            Self::DecalerCategorie { id, delta } => {
                db.shift_category(*id, *delta).await?;
                Value::Null
            }
            Self::SupprimerCategorie { id } => {
                db.delete_category(*id).await?;
                Value::Null
            }
            Self::CreerHote { hote } => json(&db.create_host(hote).await?),
            Self::ModifierHote { id, hote } => json(&db.update_host(*id, hote).await?),
            Self::DeplacerHote { id, categorie } => {
                db.move_host(*id, *categorie).await?;
                Value::Null
            }
            Self::SupprimerHote { id } => {
                db.delete_host(*id).await?;
                Value::Null
            }
            Self::CreerIdentifiant {
                nom,
                utilisateur,
                secret,
            } => Value::from(
                db.create_credential_sealed(nom, utilisateur, secret)
                    .await?,
            ),
            Self::ModifierSecretIdentifiant { id, secret } => {
                db.credential(*id).await?;
                db.update_credential_sealed(*id, secret).await?;
                Value::Null
            }
            Self::SupprimerIdentifiant { id } => {
                db.delete_credential(*id).await?;
                Value::Null
            }
            Self::CreerCleSsh {
                nom,
                type_cle,
                publique,
                privee,
            } => Value::from(
                db.create_ssh_key_sealed(nom, type_cle, publique, privee)
                    .await?,
            ),
            Self::SupprimerCleSsh { id } => {
                db.delete_ssh_key(*id).await?;
                Value::Null
            }
            Self::FaireConfiance {
                hote,
                type_cle,
                empreinte,
            } => {
                db.host(*hote).await?;
                db.trust_host_key(*hote, type_cle, empreinte).await?;
                Value::Null
            }
            Self::OublierEmpreintes { hote } => {
                db.forget_host_keys(*hote).await?;
                Value::Null
            }
        })
    }
}

/// Élément renvoyé au poste (nos types se sérialisent toujours).
fn json<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests;
