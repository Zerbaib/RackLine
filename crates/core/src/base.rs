//! Base de l'espace de travail : MariaDB en direct, ou le compte d'un
//! serveur RackLine.
//!
//! [`Base`] offre les mêmes méthodes que [`Db`] : la TUI, la GUI, l'import
//! et la sauvegarde écrivent `ws.db.create_host(…)` sans savoir où vont les
//! données. En mode serveur, les lectures viennent de la base du compte
//! (relue au plus toutes les deux secondes) et chaque écriture est une
//! [`Operation`] ; les secrets sont chiffrés ici, avant l'envoi.
//!
//! La page de statut et les profils WireGuard par hôte n'existent qu'en
//! base directe : en mode serveur, le tunnel est celui du serveur.

use std::sync::Arc;

use crate::db::{AAD_CREDENTIAL, AAD_SSH_KEY, Db};
use crate::model::{Category, Credential, Host, Id, KnownHost, NewHost, SshKey, WgProfile};
use crate::serveur::{ClientServeur, Operation};
use crate::statut::{NewProbe, Probe, PublicHost, Settings};
use crate::vault::{MasterKey, VaultMeta};
use crate::{Error, Result};

/// Où vivent les données.
#[derive(Debug, Clone)]
pub enum Base {
    /// MariaDB, jointe directement (ou par le tunnel du poste).
    Directe(Db),
    /// Le compte d'un serveur RackLine.
    Serveur(Arc<ClientServeur>),
}

impl From<Db> for Base {
    fn from(db: Db) -> Self {
        Base::Directe(db)
    }
}

fn reserve_directe(quoi: &str) -> Error {
    Error::Invalid(format!(
        "{quoi} : seulement en base directe (pas avec un serveur RackLine)"
    ))
}

/// Id rendu par une opération de création.
fn id_de(v: serde_json::Value) -> Result<Id> {
    v.as_i64()
        .or_else(|| v["id"].as_i64())
        .ok_or_else(|| Error::Invalid("réponse du serveur sans identifiant".into()))
}

fn element<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| Error::Invalid(format!("réponse du serveur : {e}")))
}

impl Base {
    /// La base MariaDB, en mode direct.
    pub fn directe(&self) -> Result<&Db> {
        match self {
            Base::Directe(db) => Ok(db),
            Base::Serveur(_) => Err(reserve_directe("accès direct à MariaDB")),
        }
    }

    /// Le client du serveur, en mode serveur.
    pub fn serveur(&self) -> Option<&Arc<ClientServeur>> {
        match self {
            Base::Serveur(c) => Some(c),
            Base::Directe(_) => None,
        }
    }

    async fn op(c: &ClientServeur, op: Operation) -> Result<serde_json::Value> {
        c.operation(&op).await
    }

    /// Vérifie que la base (ou le serveur) répond.
    pub async fn ping(&self) -> Result<()> {
        match self {
            Base::Directe(db) => db.ping().await,
            Base::Serveur(c) => c.ping().await,
        }
    }

    /// Applique les migrations (rien à faire en mode serveur).
    pub async fn migrate(&self) -> Result<()> {
        match self {
            Base::Directe(db) => db.migrate().await,
            Base::Serveur(_) => Ok(()),
        }
    }

    /// Ferme les connexions.
    pub async fn close(&self) {
        if let Base::Directe(db) = self {
            db.close().await;
        }
    }

    // ---------- coffre ----------

    /// Méta du coffre de la base (aucune en mode serveur : la clé de
    /// compte vient de l'enveloppe).
    pub async fn vault_meta(&self) -> Result<Option<VaultMeta>> {
        match self {
            Base::Directe(db) => db.vault_meta().await,
            Base::Serveur(_) => Ok(None),
        }
    }

    // ---------- catégories ----------

    pub async fn categories(&self) -> Result<Vec<Category>> {
        match self {
            Base::Directe(db) => db.categories().await,
            Base::Serveur(c) => Ok(c.donnees().await?.categories),
        }
    }

    pub async fn category(&self, id: Id) -> Result<Category> {
        match self {
            Base::Directe(db) => db.category(id).await,
            Base::Serveur(c) => c.donnees().await?.category(id),
        }
    }

    pub async fn create_category(&self, parent_id: Option<Id>, name: &str) -> Result<Category> {
        match self {
            Base::Directe(db) => db.create_category(parent_id, name).await,
            Base::Serveur(c) => element(
                Self::op(
                    c,
                    Operation::CreerCategorie {
                        parent: parent_id,
                        nom: name.to_owned(),
                    },
                )
                .await?,
            ),
        }
    }

    pub async fn rename_category(&self, id: Id, name: &str) -> Result<()> {
        match self {
            Base::Directe(db) => db.rename_category(id, name).await,
            Base::Serveur(c) => Self::op(
                c,
                Operation::RenommerCategorie {
                    id,
                    nom: name.to_owned(),
                },
            )
            .await
            .map(|_| ()),
        }
    }

    pub async fn move_category(&self, id: Id, new_parent: Option<Id>) -> Result<()> {
        match self {
            Base::Directe(db) => db.move_category(id, new_parent).await,
            Base::Serveur(c) => Self::op(
                c,
                Operation::DeplacerCategorie {
                    id,
                    parent: new_parent,
                },
            )
            .await
            .map(|_| ()),
        }
    }

    pub async fn set_category_position(&self, id: Id, position: i32) -> Result<()> {
        match self {
            Base::Directe(db) => db.set_category_position(id, position).await,
            Base::Serveur(c) => Self::op(c, Operation::PositionCategorie { id, position })
                .await
                .map(|_| ()),
        }
    }

    pub async fn shift_category(&self, id: Id, delta: i32) -> Result<()> {
        match self {
            Base::Directe(db) => db.shift_category(id, delta).await,
            Base::Serveur(c) => Self::op(c, Operation::DecalerCategorie { id, delta })
                .await
                .map(|_| ()),
        }
    }

    pub async fn delete_category(&self, id: Id) -> Result<()> {
        match self {
            Base::Directe(db) => db.delete_category(id).await,
            Base::Serveur(c) => Self::op(c, Operation::SupprimerCategorie { id })
                .await
                .map(|_| ()),
        }
    }

    // ---------- hôtes ----------

    pub async fn hosts(&self) -> Result<Vec<Host>> {
        match self {
            Base::Directe(db) => db.hosts().await,
            Base::Serveur(c) => Ok(c.donnees().await?.hosts),
        }
    }

    pub async fn host(&self, id: Id) -> Result<Host> {
        match self {
            Base::Directe(db) => db.host(id).await,
            Base::Serveur(c) => c.donnees().await?.host(id),
        }
    }

    /// Hôte par nom exact (insensible à la casse).
    pub async fn host_by_name(&self, name: &str) -> Result<Host> {
        match self {
            Base::Directe(db) => db.host_by_name(name).await,
            Base::Serveur(c) => c
                .donnees()
                .await?
                .hosts
                .into_iter()
                .find(|h| h.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| Error::NotFound(format!("hôte « {name} »"))),
        }
    }

    pub async fn create_host(&self, h: &NewHost) -> Result<Host> {
        match self {
            Base::Directe(db) => db.create_host(h).await,
            Base::Serveur(c) => {
                element(Self::op(c, Operation::CreerHote { hote: h.clone() }).await?)
            }
        }
    }

    pub async fn update_host(&self, id: Id, h: &NewHost) -> Result<Host> {
        match self {
            Base::Directe(db) => db.update_host(id, h).await,
            Base::Serveur(c) => element(
                Self::op(
                    c,
                    Operation::ModifierHote {
                        id,
                        hote: h.clone(),
                    },
                )
                .await?,
            ),
        }
    }

    pub async fn move_host(&self, id: Id, category_id: Option<Id>) -> Result<()> {
        match self {
            Base::Directe(db) => db.move_host(id, category_id).await,
            Base::Serveur(c) => Self::op(
                c,
                Operation::DeplacerHote {
                    id,
                    categorie: category_id,
                },
            )
            .await
            .map(|_| ()),
        }
    }

    pub async fn delete_host(&self, id: Id) -> Result<()> {
        match self {
            Base::Directe(db) => db.delete_host(id).await,
            Base::Serveur(c) => Self::op(c, Operation::SupprimerHote { id })
                .await
                .map(|_| ()),
        }
    }

    // ---------- empreintes ----------

    pub async fn known_hosts(&self, host_id: Id) -> Result<Vec<KnownHost>> {
        match self {
            Base::Directe(db) => db.known_hosts(host_id).await,
            Base::Serveur(c) => Ok(c.donnees().await?.known_hosts(host_id)),
        }
    }

    pub async fn all_known_hosts(&self) -> Result<Vec<KnownHost>> {
        match self {
            Base::Directe(db) => db.all_known_hosts().await,
            Base::Serveur(c) => Ok(c.donnees().await?.known_hosts),
        }
    }

    pub async fn trust_host_key(
        &self,
        host_id: Id,
        key_type: &str,
        fingerprint: &str,
    ) -> Result<()> {
        match self {
            Base::Directe(db) => db.trust_host_key(host_id, key_type, fingerprint).await,
            Base::Serveur(c) => Self::op(
                c,
                Operation::FaireConfiance {
                    hote: host_id,
                    type_cle: key_type.to_owned(),
                    empreinte: fingerprint.to_owned(),
                },
            )
            .await
            .map(|_| ()),
        }
    }

    pub async fn forget_host_keys(&self, host_id: Id) -> Result<()> {
        match self {
            Base::Directe(db) => db.forget_host_keys(host_id).await,
            Base::Serveur(c) => Self::op(c, Operation::OublierEmpreintes { hote: host_id })
                .await
                .map(|_| ()),
        }
    }

    // ---------- identifiants ----------

    pub async fn credentials(&self) -> Result<Vec<Credential>> {
        match self {
            Base::Directe(db) => db.credentials().await,
            Base::Serveur(c) => Ok(c.donnees().await?.credentials),
        }
    }

    pub async fn credential(&self, id: Id) -> Result<Credential> {
        match self {
            Base::Directe(db) => db.credential(id).await,
            Base::Serveur(c) => c.donnees().await?.credential(id),
        }
    }

    /// Enregistre un identifiant ; le mot de passe est chiffré ici.
    pub async fn create_credential(
        &self,
        key: &MasterKey,
        name: &str,
        username: &str,
        password: &str,
    ) -> Result<Id> {
        match self {
            Base::Directe(db) => db.create_credential(key, name, username, password).await,
            Base::Serveur(c) => id_de(
                Self::op(
                    c,
                    Operation::CreerIdentifiant {
                        nom: name.trim().to_owned(),
                        utilisateur: username.to_owned(),
                        secret: key.seal_str(password, AAD_CREDENTIAL)?,
                    },
                )
                .await?,
            ),
        }
    }

    pub async fn update_credential_secret(
        &self,
        key: &MasterKey,
        id: Id,
        password: &str,
    ) -> Result<()> {
        match self {
            Base::Directe(db) => db.update_credential_secret(key, id, password).await,
            Base::Serveur(c) => Self::op(
                c,
                Operation::ModifierSecretIdentifiant {
                    id,
                    secret: key.seal_str(password, AAD_CREDENTIAL)?,
                },
            )
            .await
            .map(|_| ()),
        }
    }

    pub async fn delete_credential(&self, id: Id) -> Result<()> {
        match self {
            Base::Directe(db) => db.delete_credential(id).await,
            Base::Serveur(c) => Self::op(c, Operation::SupprimerIdentifiant { id })
                .await
                .map(|_| ()),
        }
    }

    // ---------- clés SSH ----------

    pub async fn ssh_keys(&self) -> Result<Vec<SshKey>> {
        match self {
            Base::Directe(db) => db.ssh_keys().await,
            Base::Serveur(c) => Ok(c.donnees().await?.ssh_keys),
        }
    }

    pub async fn ssh_key(&self, id: Id) -> Result<SshKey> {
        match self {
            Base::Directe(db) => db.ssh_key(id).await,
            Base::Serveur(c) => c.donnees().await?.ssh_key(id),
        }
    }

    pub async fn ssh_key_by_name(&self, name: &str) -> Result<SshKey> {
        match self {
            Base::Directe(db) => db.ssh_key_by_name(name).await,
            Base::Serveur(c) => c
                .donnees()
                .await?
                .ssh_keys
                .into_iter()
                .find(|k| k.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| Error::NotFound(format!("clé SSH « {name} »"))),
        }
    }

    /// Enregistre une clé SSH ; la partie privée est chiffrée ici.
    pub async fn create_ssh_key(
        &self,
        key: &MasterKey,
        name: &str,
        key_type: &str,
        public_key: &str,
        private_key: &str,
    ) -> Result<Id> {
        match self {
            Base::Directe(db) => {
                db.create_ssh_key(key, name, key_type, public_key, private_key)
                    .await
            }
            Base::Serveur(c) => id_de(
                Self::op(
                    c,
                    Operation::CreerCleSsh {
                        nom: name.trim().to_owned(),
                        type_cle: key_type.to_owned(),
                        publique: public_key.to_owned(),
                        privee: key.seal_str(private_key, AAD_SSH_KEY)?,
                    },
                )
                .await?,
            ),
        }
    }

    pub async fn delete_ssh_key(&self, id: Id) -> Result<()> {
        match self {
            Base::Directe(db) => db.delete_ssh_key(id).await,
            Base::Serveur(c) => Self::op(c, Operation::SupprimerCleSsh { id })
                .await
                .map(|_| ()),
        }
    }

    // ---------- profils WireGuard (base directe) ----------

    pub async fn wg_profiles(&self) -> Result<Vec<WgProfile>> {
        match self {
            Base::Directe(db) => db.wg_profiles().await,
            Base::Serveur(_) => Ok(Vec::new()),
        }
    }

    // ---------- page de statut (base directe) ----------

    pub async fn status_settings(&self) -> Result<Settings> {
        self.directe_ou("page de statut")?.status_settings().await
    }

    pub async fn save_status_settings(&self, s: &Settings) -> Result<()> {
        self.directe_ou("page de statut")?
            .save_status_settings(s)
            .await
    }

    pub async fn public_hosts(&self) -> Result<Vec<PublicHost>> {
        match self {
            Base::Directe(db) => db.public_hosts().await,
            Base::Serveur(_) => Ok(Vec::new()),
        }
    }

    pub async fn set_public_host(&self, host_id: Id, public: Option<(&str, &str)>) -> Result<()> {
        self.directe_ou("page de statut")?
            .set_public_host(host_id, public)
            .await
    }

    pub async fn probes(&self) -> Result<Vec<Probe>> {
        self.directe_ou("page de statut")?.probes().await
    }

    pub async fn probe(&self, id: Id) -> Result<Probe> {
        self.directe_ou("page de statut")?.probe(id).await
    }

    pub async fn create_probe(&self, p: &NewProbe) -> Result<Probe> {
        self.directe_ou("page de statut")?.create_probe(p).await
    }

    pub async fn update_probe(&self, id: Id, p: &NewProbe) -> Result<Probe> {
        self.directe_ou("page de statut")?.update_probe(id, p).await
    }

    pub async fn delete_probe(&self, id: Id) -> Result<()> {
        self.directe_ou("page de statut")?.delete_probe(id).await
    }

    fn directe_ou(&self, quoi: &str) -> Result<&Db> {
        match self {
            Base::Directe(db) => Ok(db),
            Base::Serveur(_) => Err(reserve_directe(quoi)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reponses() {
        assert_eq!(id_de(serde_json::json!(5)).unwrap(), 5);
        assert_eq!(id_de(serde_json::json!({"id": 7})).unwrap(), 7);
        assert!(id_de(serde_json::Value::Null).is_err());
        assert!(element::<Host>(serde_json::json!({"x": 1})).is_err());
        assert!(reserve_directe("x").to_string().contains("base directe"));
    }

    #[tokio::test]
    async fn base_directe() {
        let Some(db) = crate::testing::test_db().await else {
            return;
        };
        let b = Base::from(db);
        assert!(b.serveur().is_none());
        b.directe().unwrap();
        b.ping().await.unwrap();
        b.migrate().await.unwrap();
        assert!(b.vault_meta().await.unwrap().is_none());
        assert!(b.wg_profiles().await.unwrap().is_empty());
        assert!(b.public_hosts().await.unwrap().is_empty());
        b.status_settings().await.unwrap();
        assert!(b.probes().await.unwrap().is_empty());
        b.close().await;
    }
}
