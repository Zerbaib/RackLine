//! Annuaire du serveur : comptes, invitations, appareils, journal.
//!
//! - L'inscription est fermée : le premier compte est créé par
//!   l'administrateur du serveur, les suivants avec une invitation à usage
//!   unique.
//! - La connexion compare la clé de connexion dérivée sur le poste à son
//!   hachage Argon2id, en temps constant. Cinq échecs de suite bloquent le
//!   compte une minute, puis deux, quatre… jusqu'à une journée.
//! - Un appareil connecté reçoit un jeton, valable 30 jours et prolongé à
//!   chaque usage ; seule son empreinte SHA-256 est gardée ici.
//! - Un identifiant inconnu reçoit un sel factice mais stable : on ne peut
//!   pas savoir quels comptes existent.

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use sqlx::Row;
use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions};
use subtle::ConstantTimeEq;

use crate::compte::{CleConnexion, Inscription, Kdf};
use crate::db::Db;
use crate::model::Id;
use crate::vault::{KdfParams, SALT_LEN, Sealed, random_bytes};
use crate::{Error, Result};

/// Migrations de l'annuaire (`crates/core/migrations-serveur`).
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations-serveur");

/// Nom par défaut de la base de l'annuaire.
pub const BASE_ANNUAIRE: &str = "rackline_serveur";
/// Préfixe par défaut des bases de comptes (`rackline_c_1`, …).
pub const PREFIXE_COMPTES: &str = "rackline_c_";
/// Durée de vie d'un jeton d'appareil, prolongée à chaque usage (secondes).
pub const VALIDITE_APPAREIL: i64 = 30 * 24 * 3600;
/// Échecs de connexion tolérés avant blocage.
pub const ECHECS_AVANT_BLOCAGE: u32 = 5;
/// Blocage maximal (secondes).
pub const BLOCAGE_MAX: i64 = 24 * 3600;
/// Préfixe des jetons d'appareil (repérables dans un fichier, un journal).
const PREFIXE_JETON: &str = "rla_";
/// Longueur maximale d'un nom d'appareil.
const NOM_APPAREIL_MAX: usize = 128;

/// Compte du serveur.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Compte {
    pub id: Id,
    pub login: String,
    pub admin: bool,
    /// Base MariaDB du compte.
    pub base: String,
    pub cree_le: i64,
}

/// Appareil connecté à un compte.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Appareil {
    pub id: Id,
    pub nom: String,
    pub cree_le: i64,
    pub vu_le: i64,
    pub expire_le: i64,
}

/// Résultat d'une connexion réussie.
#[derive(Debug)]
pub struct Connexion {
    pub compte: Compte,
    pub appareil: Id,
    /// Jeton de l'appareil : à garder sur le poste, rendu une seule fois.
    pub jeton: String,
    /// Clé de compte chiffrée, que seul le poste sait ouvrir.
    pub enveloppe: Sealed,
}

/// Ligne du journal.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Evenement {
    pub quand: i64,
    pub compte: Option<Id>,
    pub evenement: String,
    pub detail: String,
}

/// Annuaire des comptes.
#[derive(Debug, Clone)]
pub struct Annuaire {
    pool: MySqlPool,
    /// Connexion au serveur MariaDB sans base choisie : sert à créer et
    /// ouvrir les bases de comptes.
    serveur: MySqlConnectOptions,
    prefixe: String,
    secret: Vec<u8>,
    /// Argon2id appliqué aux clés de connexion reçues.
    hachage: KdfParams,
    /// Argon2id proposé aux nouveaux comptes et aux identifiants inconnus.
    kdf_defaut: KdfParams,
}

/// Paramètres Argon2id du hachage côté serveur : la clé reçue est déjà
/// forte (256 bits), le minimum OWASP suffit (19 Mio, 2 passes).
pub fn hachage_par_defaut() -> KdfParams {
    KdfParams {
        m_cost: 19 * 1024,
        t_cost: 2,
        p_cost: 1,
    }
}

impl Annuaire {
    /// Ouvre l'annuaire `base` sur le serveur MariaDB décrit par `serveur`
    /// (sans base choisie) : crée la base au besoin, applique les
    /// migrations et tire le secret du serveur au premier lancement.
    pub async fn ouvrir(serveur: MySqlConnectOptions, base: &str, prefixe: &str) -> Result<Self> {
        verifier_nom_base(base)?;
        verifier_nom_base(prefixe)?;
        let admin = MySqlPoolOptions::new()
            .max_connections(1)
            .connect_with(serveur.clone())
            .await?;
        sqlx::query(&format!(
            "CREATE DATABASE IF NOT EXISTS `{base}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
        ))
        .execute(&admin)
        .await?;
        admin.close().await;
        let pool = MySqlPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(serveur.clone().database(base))
            .await?;
        MIGRATOR
            .run(&pool)
            .await
            .map_err(|e| Error::Db(e.to_string()))?;
        let neuf = random_bytes::<32>()?;
        sqlx::query("INSERT IGNORE INTO serveur_reglages (id, secret) VALUES (1, ?)")
            .bind(&neuf[..])
            .execute(&pool)
            .await?;
        let secret: Vec<u8> =
            sqlx::query_scalar("SELECT secret FROM serveur_reglages WHERE id = 1")
                .fetch_one(&pool)
                .await?;
        Ok(Self {
            pool,
            serveur,
            prefixe: prefixe.to_owned(),
            secret,
            hachage: hachage_par_defaut(),
            kdf_defaut: KdfParams::default(),
        })
    }

    /// Change les paramètres Argon2id (tests : paramètres allégés).
    pub fn avec_parametres(mut self, hachage: KdfParams, kdf_defaut: KdfParams) -> Self {
        self.hachage = hachage;
        self.kdf_defaut = kdf_defaut;
        self
    }

    /// Paramètres Argon2id à utiliser pour un nouveau compte.
    pub fn kdf_par_defaut(&self) -> KdfParams {
        self.kdf_defaut
    }

    /// Pool de l'annuaire.
    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// Nombre de comptes (0 : le serveur attend son premier compte).
    pub async fn nombre_de_comptes(&self) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM comptes")
            .fetch_one(&self.pool)
            .await?)
    }

    /// Sel et paramètres Argon2id d'un identifiant. Un identifiant inconnu
    /// reçoit un sel factice, toujours le même pour lui.
    pub async fn kdf_de(&self, login: &str) -> Result<Kdf> {
        let login = login.trim().to_lowercase();
        let row = sqlx::query("SELECT kdf_sel, kdf_m, kdf_t, kdf_p FROM comptes WHERE login = ?")
            .bind(&login)
            .fetch_optional(&self.pool)
            .await?;
        Ok(match row {
            Some(r) => Kdf {
                sel: r.get("kdf_sel"),
                params: KdfParams {
                    m_cost: r.get("kdf_m"),
                    t_cost: r.get("kdf_t"),
                    p_cost: r.get("kdf_p"),
                },
            },
            None => Kdf {
                sel: self.hmac(b"sel-factice:", login.as_bytes())[..SALT_LEN].to_vec(),
                params: self.kdf_defaut,
            },
        })
    }

    /// Crée le premier compte, administrateur. Refusé dès qu'un compte
    /// existe.
    pub async fn creer_premier_admin(&self, ins: &Inscription, maintenant: i64) -> Result<Compte> {
        if self.nombre_de_comptes().await? > 0 {
            return Err(Error::Invalid(
                "le serveur a déjà un compte : utilisez une invitation".into(),
            ));
        }
        self.creer(ins, true, maintenant).await
    }

    /// Invitation à usage unique, valable `heures` heures. Le code n'est
    /// rendu qu'ici ; l'annuaire n'en garde que l'empreinte.
    pub async fn creer_invitation(
        &self,
        admin: Id,
        heures: i64,
        maintenant: i64,
    ) -> Result<String> {
        let compte = self.compte(admin).await?;
        if !compte.admin {
            return Err(Error::Invalid("réservé à un administrateur".into()));
        }
        if !(1..=24 * 30).contains(&heures) {
            return Err(Error::Invalid("validité de 1 heure à 30 jours".into()));
        }
        let code = URL_SAFE_NO_PAD.encode(random_bytes::<16>()?);
        sqlx::query("INSERT INTO invitations (code_hash, cree_par, expire_le) VALUES (?, ?, ?)")
            .bind(&sha256(code.as_bytes())[..])
            .bind(admin)
            .bind(maintenant + heures * 3600)
            .execute(&self.pool)
            .await?;
        self.noter(Some(admin), "invitation", "", maintenant)
            .await?;
        Ok(code)
    }

    /// Crée un compte avec une invitation, qui est consommée.
    pub async fn inscrire(&self, code: &str, ins: &Inscription, maintenant: i64) -> Result<Compte> {
        let refus = || Error::Invalid("invitation inconnue, expirée ou déjà utilisée".into());
        // L'identifiant est vérifié avant de consommer l'invitation.
        self.login_libre(&ins.login).await?;
        let pris = sqlx::query("DELETE FROM invitations WHERE code_hash = ? AND expire_le > ?")
            .bind(&sha256(code.trim().as_bytes())[..])
            .bind(maintenant)
            .execute(&self.pool)
            .await?;
        if pris.rows_affected() != 1 {
            return Err(refus());
        }
        self.creer(ins, false, maintenant).await
    }

    async fn creer(&self, ins: &Inscription, admin: bool, maintenant: i64) -> Result<Compte> {
        let login = self.login_libre(&ins.login).await?;
        let auth_sel = random_bytes::<SALT_LEN>()?;
        let auth_hash = self.hacher(&ins.connexion, &auth_sel, self.hachage)?;
        // Nom de base provisoire et unique, remplacé une fois l'id connu.
        let provisoire = format!("{}n{}", self.prefixe, hex::encode(random_bytes::<6>()?));
        let id = sqlx::query(
            "INSERT INTO comptes (login, kdf_sel, kdf_m, kdf_t, kdf_p, auth_sel, auth_hash,
                                  auth_m, auth_t, auth_p, cle_nonce, cle_enc, admin, base, cree_le)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&login)
        .bind(&ins.kdf.sel)
        .bind(ins.kdf.params.m_cost)
        .bind(ins.kdf.params.t_cost)
        .bind(ins.kdf.params.p_cost)
        .bind(&auth_sel[..])
        .bind(&auth_hash[..])
        .bind(self.hachage.m_cost)
        .bind(self.hachage.t_cost)
        .bind(self.hachage.p_cost)
        .bind(&ins.enveloppe.nonce)
        .bind(&ins.enveloppe.ciphertext)
        .bind(admin)
        .bind(&provisoire)
        .bind(maintenant)
        .execute(&self.pool)
        .await?
        .last_insert_id() as Id;
        let base = format!("{}{id}", self.prefixe);
        sqlx::query("UPDATE comptes SET base = ? WHERE id = ?")
            .bind(&base)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if let Err(e) = self.creer_base(&base).await {
            sqlx::query("DELETE FROM comptes WHERE id = ?")
                .bind(id)
                .execute(&self.pool)
                .await?;
            return Err(e);
        }
        self.noter(Some(id), "compte_cree", &login, maintenant)
            .await?;
        self.compte(id).await
    }

    async fn login_libre(&self, login: &str) -> Result<String> {
        let login = crate::compte::normaliser_login(login)?;
        let existe: Option<i64> = sqlx::query_scalar("SELECT id FROM comptes WHERE login = ?")
            .bind(&login)
            .fetch_optional(&self.pool)
            .await?;
        if existe.is_some() {
            return Err(Error::Invalid(format!(
                "l'identifiant « {login} » est pris"
            )));
        }
        Ok(login)
    }

    async fn creer_base(&self, base: &str) -> Result<()> {
        let admin = MySqlPoolOptions::new()
            .max_connections(1)
            .connect_with(self.serveur.clone())
            .await?;
        let r = sqlx::query(&format!(
            "CREATE DATABASE `{base}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
        ))
        .execute(&admin)
        .await;
        admin.close().await;
        r?;
        let db = self.base(base).await?;
        db.close().await;
        Ok(())
    }

    /// Ouvre la base d'un compte (migrations appliquées).
    pub async fn base_du_compte(&self, compte: Id) -> Result<Db> {
        let c = self.compte(compte).await?;
        self.base(&c.base).await
    }

    async fn base(&self, base: &str) -> Result<Db> {
        Db::connect_with(self.serveur.clone().database(base)).await
    }

    /// Vérifie la clé de connexion et enregistre l'appareil.
    pub async fn connecter(
        &self,
        login: &str,
        cle: &CleConnexion,
        appareil: &str,
        maintenant: i64,
    ) -> Result<Connexion> {
        let login = login.trim().to_lowercase();
        let nom = nom_appareil(appareil)?;
        let (id, enveloppe) = self.controler(&login, cle, maintenant).await?;
        let jeton = format!(
            "{PREFIXE_JETON}{}",
            URL_SAFE_NO_PAD.encode(random_bytes::<32>()?)
        );
        let appareil = sqlx::query(
            "INSERT INTO appareils (compte_id, nom, jeton_hash, cree_le, vu_le, expire_le)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(&nom)
        .bind(&sha256(jeton.as_bytes())[..])
        .bind(maintenant)
        .bind(maintenant)
        .bind(maintenant + VALIDITE_APPAREIL)
        .execute(&self.pool)
        .await?
        .last_insert_id() as Id;
        self.noter(Some(id), "connexion", &nom, maintenant).await?;
        Ok(Connexion {
            compte: self.compte(id).await?,
            appareil,
            jeton,
            enveloppe,
        })
    }

    /// Compare la clé de connexion au hachage du compte, compte les
    /// échecs et bloque après [`ECHECS_AVANT_BLOCAGE`]. Rend l'id du compte
    /// et l'enveloppe de sa clé.
    async fn controler(
        &self,
        login: &str,
        cle: &CleConnexion,
        maintenant: i64,
    ) -> Result<(Id, Sealed)> {
        let row = sqlx::query(
            "SELECT id, auth_sel, auth_hash, auth_m, auth_t, auth_p, cle_nonce, cle_enc,
                    echecs, bloque_jusqu
             FROM comptes WHERE login = ?",
        )
        .bind(login)
        .fetch_optional(&self.pool)
        .await?;
        let Some(r) = row else {
            // Même travail qu'un vrai compte : le délai ne dit rien.
            let _ = self.hacher(cle, &[0u8; SALT_LEN], self.hachage)?;
            self.noter(None, "connexion_refusee", login, maintenant)
                .await?;
            return Err(Error::BadPassword);
        };
        let id: Id = r.get("id");
        let bloque: i64 = r.get("bloque_jusqu");
        if bloque > maintenant {
            let minutes = (bloque - maintenant + 59) / 60;
            return Err(Error::Invalid(format!(
                "trop d'essais : réessayez dans {minutes} min"
            )));
        }
        let params = KdfParams {
            m_cost: r.get("auth_m"),
            t_cost: r.get("auth_t"),
            p_cost: r.get("auth_p"),
        };
        let sel: Vec<u8> = r.get("auth_sel");
        let attendu: Vec<u8> = r.get("auth_hash");
        let calcule = self.hacher(cle, &sel, params)?;
        if !bool::from(calcule.as_slice().ct_eq(&attendu)) {
            let echecs: u32 = r.get::<u32, _>("echecs") + 1;
            let bloque_jusqu = if echecs >= ECHECS_AVANT_BLOCAGE {
                let n = (echecs - ECHECS_AVANT_BLOCAGE).min(20);
                maintenant + (60i64 << n).min(BLOCAGE_MAX)
            } else {
                0
            };
            sqlx::query("UPDATE comptes SET echecs = ?, bloque_jusqu = ? WHERE id = ?")
                .bind(echecs)
                .bind(bloque_jusqu)
                .bind(id)
                .execute(&self.pool)
                .await?;
            self.noter(Some(id), "connexion_refusee", login, maintenant)
                .await?;
            return Err(Error::BadPassword);
        }
        sqlx::query("UPDATE comptes SET echecs = 0, bloque_jusqu = 0 WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok((
            id,
            Sealed {
                nonce: r.get("cle_nonce"),
                ciphertext: r.get("cle_enc"),
            },
        ))
    }

    /// Reprise de session d'un appareil : son jeton **et** la clé de
    /// connexion (le mot de passe ressaisi au déverrouillage). Un jeton
    /// volé ne suffit pas.
    pub async fn reprendre(
        &self,
        jeton: &str,
        cle: &CleConnexion,
        maintenant: i64,
    ) -> Result<(Compte, Id, Sealed)> {
        let (compte, appareil) = self.appareil_par_jeton(jeton, maintenant).await?;
        let (_, enveloppe) = self.controler(&compte.login, cle, maintenant).await?;
        Ok((compte, appareil, enveloppe))
    }

    /// Reconnaît un appareil par son jeton et prolonge sa validité.
    pub async fn appareil_par_jeton(&self, jeton: &str, maintenant: i64) -> Result<(Compte, Id)> {
        let row = sqlx::query(
            "SELECT id, compte_id FROM appareils WHERE jeton_hash = ? AND expire_le > ?",
        )
        .bind(&sha256(jeton.trim().as_bytes())[..])
        .bind(maintenant)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| Error::Invalid("appareil inconnu, révoqué ou expiré".into()))?;
        let appareil: Id = row.get("id");
        sqlx::query("UPDATE appareils SET vu_le = ?, expire_le = ? WHERE id = ?")
            .bind(maintenant)
            .bind(maintenant + VALIDITE_APPAREIL)
            .bind(appareil)
            .execute(&self.pool)
            .await?;
        Ok((self.compte(row.get("compte_id")).await?, appareil))
    }

    /// Enveloppe de la clé de compte (déverrouillage sans reconnexion).
    pub async fn enveloppe(&self, compte: Id) -> Result<Sealed> {
        let r = sqlx::query("SELECT cle_nonce, cle_enc FROM comptes WHERE id = ?")
            .bind(compte)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| Error::NotFound(format!("compte {compte}")))?;
        Ok(Sealed {
            nonce: r.get("cle_nonce"),
            ciphertext: r.get("cle_enc"),
        })
    }

    /// Appareils d'un compte, le plus récemment vu en premier.
    pub async fn appareils(&self, compte: Id) -> Result<Vec<Appareil>> {
        let rows = sqlx::query(
            "SELECT id, nom, cree_le, vu_le, expire_le FROM appareils
             WHERE compte_id = ? ORDER BY vu_le DESC, id DESC",
        )
        .bind(compte)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| Appareil {
                id: r.get("id"),
                nom: r.get("nom"),
                cree_le: r.get("cree_le"),
                vu_le: r.get("vu_le"),
                expire_le: r.get("expire_le"),
            })
            .collect())
    }

    /// Révoque un appareil du compte (perdu, volé, plus utilisé).
    pub async fn revoquer(&self, compte: Id, appareil: Id, maintenant: i64) -> Result<()> {
        let n = sqlx::query("DELETE FROM appareils WHERE id = ? AND compte_id = ?")
            .bind(appareil)
            .bind(compte)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if n == 0 {
            return Err(Error::NotFound(format!("appareil {appareil}")));
        }
        self.noter(
            Some(compte),
            "appareil_revoque",
            &appareil.to_string(),
            maintenant,
        )
        .await
    }

    /// Change le mot de passe : l'ancienne clé de connexion est exigée, la
    /// nouvelle enveloppe remplace l'ancienne et les autres appareils sont
    /// déconnectés (`garder` reste connecté).
    pub async fn changer_mot_de_passe(
        &self,
        compte: Id,
        ancienne: &CleConnexion,
        ins: &Inscription,
        garder: Option<Id>,
        maintenant: i64,
    ) -> Result<()> {
        let c = self.compte(compte).await?;
        if crate::compte::normaliser_login(&ins.login)? != c.login {
            return Err(Error::Invalid("identifiant différent".into()));
        }
        let r = sqlx::query(
            "SELECT auth_sel, auth_hash, auth_m, auth_t, auth_p FROM comptes WHERE id = ?",
        )
        .bind(compte)
        .fetch_one(&self.pool)
        .await?;
        let params = KdfParams {
            m_cost: r.get("auth_m"),
            t_cost: r.get("auth_t"),
            p_cost: r.get("auth_p"),
        };
        let attendu: Vec<u8> = r.get("auth_hash");
        let calcule = self.hacher(ancienne, &r.get::<Vec<u8>, _>("auth_sel"), params)?;
        if !bool::from(calcule.as_slice().ct_eq(&attendu)) {
            return Err(Error::BadPassword);
        }
        let auth_sel = random_bytes::<SALT_LEN>()?;
        let auth_hash = self.hacher(&ins.connexion, &auth_sel, self.hachage)?;
        sqlx::query(
            "UPDATE comptes SET kdf_sel = ?, kdf_m = ?, kdf_t = ?, kdf_p = ?, auth_sel = ?,
                    auth_hash = ?, auth_m = ?, auth_t = ?, auth_p = ?, cle_nonce = ?, cle_enc = ?
             WHERE id = ?",
        )
        .bind(&ins.kdf.sel)
        .bind(ins.kdf.params.m_cost)
        .bind(ins.kdf.params.t_cost)
        .bind(ins.kdf.params.p_cost)
        .bind(&auth_sel[..])
        .bind(&auth_hash[..])
        .bind(self.hachage.m_cost)
        .bind(self.hachage.t_cost)
        .bind(self.hachage.p_cost)
        .bind(&ins.enveloppe.nonce)
        .bind(&ins.enveloppe.ciphertext)
        .bind(compte)
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM appareils WHERE compte_id = ? AND id <> ?")
            .bind(compte)
            .bind(garder.unwrap_or(0))
            .execute(&self.pool)
            .await?;
        self.noter(Some(compte), "mot_de_passe_change", "", maintenant)
            .await
    }

    /// Supprime un compte et sa base. Réservé à un administrateur ; le
    /// dernier administrateur ne peut pas se supprimer.
    pub async fn supprimer_compte(&self, admin: Id, compte: Id, maintenant: i64) -> Result<()> {
        if !self.compte(admin).await?.admin {
            return Err(Error::Invalid("réservé à un administrateur".into()));
        }
        let cible = self.compte(compte).await?;
        if cible.admin {
            let admins: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM comptes WHERE admin")
                .fetch_one(&self.pool)
                .await?;
            if admins <= 1 {
                return Err(Error::Invalid(
                    "impossible de supprimer le dernier administrateur".into(),
                ));
            }
        }
        sqlx::query("DELETE FROM comptes WHERE id = ?")
            .bind(compte)
            .execute(&self.pool)
            .await?;
        let base = verifier_nom_base(&cible.base)?;
        sqlx::query(&format!("DROP DATABASE IF EXISTS `{base}`"))
            .execute(&self.pool)
            .await?;
        self.noter(Some(admin), "compte_supprime", &cible.login, maintenant)
            .await
    }

    /// Un compte par son identifiant numérique.
    pub async fn compte(&self, id: Id) -> Result<Compte> {
        let r = sqlx::query("SELECT id, login, admin, base, cree_le FROM comptes WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| Error::NotFound(format!("compte {id}")))?;
        Ok(ligne_compte(&r))
    }

    /// Tous les comptes, par identifiant.
    pub async fn comptes(&self) -> Result<Vec<Compte>> {
        let rows =
            sqlx::query("SELECT id, login, admin, base, cree_le FROM comptes ORDER BY login")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.iter().map(ligne_compte).collect())
    }

    /// Ajoute une ligne au journal (sans secret).
    pub async fn noter(
        &self,
        compte: Option<Id>,
        evenement: &str,
        detail: &str,
        maintenant: i64,
    ) -> Result<()> {
        let detail: String = detail.chars().take(255).collect();
        sqlx::query(
            "INSERT INTO journal (quand, compte_id, evenement, detail) VALUES (?, ?, ?, ?)",
        )
        .bind(maintenant)
        .bind(compte)
        .bind(evenement)
        .bind(detail)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Dernières lignes du journal, la plus récente en premier.
    pub async fn journal(&self, limite: u32) -> Result<Vec<Evenement>> {
        let rows = sqlx::query(
            "SELECT quand, compte_id, evenement, detail FROM journal ORDER BY id DESC LIMIT ?",
        )
        .bind(limite)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| Evenement {
                quand: r.get("quand"),
                compte: r.get("compte_id"),
                evenement: r.get("evenement"),
                detail: r.get("detail"),
            })
            .collect())
    }

    /// Ferme les connexions.
    pub async fn fermer(&self) {
        self.pool.close().await;
    }

    fn hacher(&self, cle: &CleConnexion, sel: &[u8], params: KdfParams) -> Result<[u8; 32]> {
        let p = Params::new(params.m_cost, params.t_cost, params.p_cost, Some(32))
            .map_err(|e| Error::Crypto(format!("paramètres Argon2 : {e}")))?;
        let mut out = [0u8; 32];
        Argon2::new(Algorithm::Argon2id, Version::V0x13, p)
            .hash_password_into(cle.as_bytes(), sel, &mut out)
            .map_err(|e| Error::Crypto(format!("Argon2 : {e}")))?;
        Ok(out)
    }

    fn hmac(&self, contexte: &[u8], message: &[u8]) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.secret)
            .expect("HMAC accepte toute longueur de clé");
        mac.update(contexte);
        mac.update(message);
        mac.finalize().into_bytes().into()
    }
}

fn ligne_compte(r: &sqlx::mysql::MySqlRow) -> Compte {
    Compte {
        id: r.get("id"),
        login: r.get("login"),
        admin: r.get("admin"),
        base: r.get("base"),
        cree_le: r.get("cree_le"),
    }
}

fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Nom d'appareil affichable : espaces repliés, 1 à 128 caractères.
fn nom_appareil(nom: &str) -> Result<String> {
    let nom = nom.split_whitespace().collect::<Vec<_>>().join(" ");
    if nom.is_empty() || nom.chars().count() > NOM_APPAREIL_MAX {
        return Err(Error::Invalid(format!(
            "nom d'appareil de 1 à {NOM_APPAREIL_MAX} caractères"
        )));
    }
    Ok(nom)
}

/// Un nom de base (ou un préfixe) ne doit contenir que `a-z`, `0-9` et
/// `_` : il est placé tel quel dans `CREATE DATABASE`.
fn verifier_nom_base(nom: &str) -> Result<&str> {
    if nom.is_empty()
        || nom.len() > 48
        || !nom
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(Error::Invalid(format!("nom de base invalide : {nom}")));
    }
    Ok(nom)
}

#[cfg(test)]
mod tests;
