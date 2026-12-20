//! Comptes du serveur RackLine, côté poste.
//!
//! Le mot de passe du compte ne quitte jamais le poste :
//!
//! 1. le poste dérive une clé maître avec Argon2id (sel et paramètres
//!    rendus par le serveur) ;
//! 2. il en tire deux clés avec HKDF-SHA256 : une clé de connexion, seule
//!    envoyée au serveur (qui la hache encore avant de la comparer), et une
//!    clé de chiffrement qui reste sur le poste ;
//! 3. les secrets du compte sont chiffrés par une clé de compte aléatoire,
//!    elle-même chiffrée (« enveloppe ») par la clé de chiffrement. Changer
//!    de mot de passe ne change que l'enveloppe.

use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::vault::{KEY_LEN, KdfParams, MasterKey, SALT_LEN, Sealed, hex_bytes, random_bytes};
use crate::{Error, Result};

/// AAD de l'enveloppe de la clé de compte.
pub const AAD_CLE_COMPTE: &[u8] = b"compte:cle";
/// Contexte HKDF de la clé de connexion.
const INFO_CONNEXION: &[u8] = b"rackline-compte-connexion-v1";
/// Contexte HKDF de la clé de chiffrement.
const INFO_CHIFFREMENT: &[u8] = b"rackline-compte-chiffrement-v1";
/// Longueur minimale d'un identifiant.
pub const LOGIN_MIN: usize = 3;
/// Longueur maximale d'un identifiant.
pub const LOGIN_MAX: usize = 64;
/// Longueur minimale du mot de passe d'un compte.
pub const MOT_DE_PASSE_MIN: usize = 10;

/// Sel et paramètres Argon2id d'un compte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kdf {
    #[serde(with = "hex_bytes")]
    pub sel: Vec<u8>,
    pub params: KdfParams,
}

impl Kdf {
    /// Nouveau sel aléatoire.
    pub fn nouveau(params: KdfParams) -> Result<Self> {
        Ok(Self {
            sel: random_bytes::<SALT_LEN>()?.to_vec(),
            params,
        })
    }
}

/// Clé de connexion : ce que le poste envoie au serveur à la place du mot
/// de passe. Effacée à la destruction, jamais affichée.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct CleConnexion([u8; KEY_LEN]);

impl std::fmt::Debug for CleConnexion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CleConnexion(***)")
    }
}

impl CleConnexion {
    /// Octets de la clé (vérification côté serveur).
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl From<CleConnexion> for String {
    fn from(c: CleConnexion) -> String {
        hex::encode(c.0)
    }
}

impl TryFrom<String> for CleConnexion {
    type Error = Error;

    fn try_from(s: String) -> Result<Self> {
        let mut bytes = hex::decode(&s).map_err(|_| Error::Invalid("clé de connexion".into()))?;
        let r = <[u8; KEY_LEN]>::try_from(bytes.as_slice())
            .map(Self)
            .map_err(|_| Error::Invalid("clé de connexion".into()));
        bytes.zeroize();
        r
    }
}

/// Clés dérivées du mot de passe sur le poste.
pub struct ClesPoste {
    pub connexion: CleConnexion,
    chiffrement: MasterKey,
}

impl std::fmt::Debug for ClesPoste {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClesPoste(***)")
    }
}

impl ClesPoste {
    /// Dérive les deux clés du mot de passe (Argon2id puis HKDF-SHA256).
    pub fn deriver(mot_de_passe: &[u8], kdf: &Kdf) -> Result<Self> {
        let maitre = MasterKey::derive(mot_de_passe, &kdf.sel, kdf.params)?;
        let hk = Hkdf::<Sha256>::new(None, maitre.as_bytes());
        let mut connexion = [0u8; KEY_LEN];
        let mut chiffrement = [0u8; KEY_LEN];
        hk.expand(INFO_CONNEXION, &mut connexion)
            .and_then(|_| hk.expand(INFO_CHIFFREMENT, &mut chiffrement))
            .map_err(|_| Error::Crypto("HKDF".into()))?;
        let cles = Self {
            connexion: CleConnexion(connexion),
            chiffrement: MasterKey::from_bytes(chiffrement),
        };
        connexion.zeroize();
        chiffrement.zeroize();
        Ok(cles)
    }

    /// Chiffre la clé de compte (création, changement de mot de passe).
    pub fn envelopper(&self, cle_compte: &MasterKey) -> Result<Sealed> {
        self.chiffrement.seal(cle_compte.as_bytes(), AAD_CLE_COMPTE)
    }

    /// Ouvre l'enveloppe rendue par le serveur après la connexion.
    pub fn ouvrir(&self, enveloppe: &Sealed) -> Result<MasterKey> {
        let clair = self
            .chiffrement
            .open(enveloppe, AAD_CLE_COMPTE)
            .map_err(|_| Error::BadPassword)?;
        let octets: [u8; KEY_LEN] = clair
            .as_slice()
            .try_into()
            .map_err(|_| Error::Crypto("clé de compte invalide".into()))?;
        Ok(MasterKey::from_bytes(octets))
    }
}

/// Ce que le poste envoie pour créer un compte ou changer son mot de
/// passe : rien qui permette de lire les secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inscription {
    pub login: String,
    pub kdf: Kdf,
    pub connexion: CleConnexion,
    pub enveloppe: Sealed,
}

impl Inscription {
    /// Nouveau compte : rend aussi la clé de compte, tirée au hasard.
    pub fn nouvelle(
        login: &str,
        mot_de_passe: &str,
        params: KdfParams,
    ) -> Result<(Self, MasterKey)> {
        let cle = MasterKey::random()?;
        let ins = Self::avec_cle(login, mot_de_passe, params, &cle)?;
        Ok((ins, cle))
    }

    /// Enveloppe une clé de compte existante sous un mot de passe :
    /// changement de mot de passe, ou reprise d'une base existante dont
    /// la clé maître devient la clé du compte.
    pub fn avec_cle(
        login: &str,
        mot_de_passe: &str,
        params: KdfParams,
        cle: &MasterKey,
    ) -> Result<Self> {
        let login = normaliser_login(login)?;
        verifier_mot_de_passe(mot_de_passe)?;
        let kdf = Kdf::nouveau(params)?;
        let cles = ClesPoste::deriver(mot_de_passe.as_bytes(), &kdf)?;
        Ok(Self {
            login,
            enveloppe: cles.envelopper(cle)?,
            connexion: cles.connexion.clone(),
            kdf,
        })
    }
}

/// Identifiant normalisé : minuscules, 3 à 64 caractères parmi `a-z`,
/// `0-9`, `.`, `_` et `-`.
pub fn normaliser_login(login: &str) -> Result<String> {
    let login = login.trim().to_lowercase();
    let n = login.chars().count();
    if !(LOGIN_MIN..=LOGIN_MAX).contains(&n) {
        return Err(Error::Invalid(format!(
            "identifiant de {LOGIN_MIN} à {LOGIN_MAX} caractères"
        )));
    }
    if !login
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        return Err(Error::Invalid(
            "identifiant : lettres, chiffres, « . », « _ » et « - » seulement".into(),
        ));
    }
    Ok(login)
}

/// Refuse un mot de passe de compte trop court : il protège des secrets
/// stockés sur un serveur exposé.
pub fn verifier_mot_de_passe(mot_de_passe: &str) -> Result<()> {
    if mot_de_passe.chars().count() < MOT_DE_PASSE_MIN {
        return Err(Error::Invalid(format!(
            "mot de passe de {MOT_DE_PASSE_MIN} caractères au moins"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> KdfParams {
        KdfParams::insecure_for_tests()
    }

    #[test]
    fn derivation_stable_et_separee() {
        let kdf = Kdf::nouveau(params()).unwrap();
        let a = ClesPoste::deriver(b"correct horse battery", &kdf).unwrap();
        let b = ClesPoste::deriver(b"correct horse battery", &kdf).unwrap();
        assert_eq!(a.connexion, b.connexion);
        // La clé de connexion n'est pas la clé de chiffrement.
        assert_ne!(a.connexion.as_bytes(), &a.chiffrement.expose_for_tests());
        let autre = ClesPoste::deriver(b"autre mot de passe", &kdf).unwrap();
        assert_ne!(a.connexion, autre.connexion);
        let autre_sel =
            ClesPoste::deriver(b"correct horse battery", &Kdf::nouveau(params()).unwrap()).unwrap();
        assert_ne!(a.connexion, autre_sel.connexion);
    }

    #[test]
    fn inscription_puis_ouverture() {
        let (ins, cle) = Inscription::nouvelle(" Hugo ", "mot-de-passe-long", params()).unwrap();
        assert_eq!(ins.login, "hugo");
        let cles = ClesPoste::deriver(b"mot-de-passe-long", &ins.kdf).unwrap();
        assert_eq!(cles.connexion, ins.connexion);
        let ouverte = cles.ouvrir(&ins.enveloppe).unwrap();
        assert_eq!(ouverte.expose_for_tests(), cle.expose_for_tests());
        // Un secret chiffré avec la clé de compte se relit après ouverture.
        let s = cle.seal_str("secret", b"t").unwrap();
        assert_eq!(&*ouverte.open_str(&s, b"t").unwrap(), "secret");
    }

    #[test]
    fn mauvais_mot_de_passe() {
        let (ins, _) = Inscription::nouvelle("hugo", "mot-de-passe-long", params()).unwrap();
        let cles = ClesPoste::deriver(b"mauvais-mot-de-passe", &ins.kdf).unwrap();
        assert_ne!(cles.connexion, ins.connexion);
        assert!(matches!(
            cles.ouvrir(&ins.enveloppe),
            Err(Error::BadPassword)
        ));
    }

    #[test]
    fn enveloppe_corrompue() {
        let kdf = Kdf::nouveau(params()).unwrap();
        let cles = ClesPoste::deriver(b"mot-de-passe-long", &kdf).unwrap();
        // Bonne clé, mais contenu de la mauvaise taille.
        let faux = cles.chiffrement.seal(b"court", AAD_CLE_COMPTE).unwrap();
        assert!(matches!(cles.ouvrir(&faux), Err(Error::Crypto(_))));
    }

    #[test]
    fn changement_de_mot_de_passe_garde_la_cle() {
        let (ins, cle) = Inscription::nouvelle("hugo", "ancien-mot-de-passe", params()).unwrap();
        let nouvelle =
            Inscription::avec_cle("hugo", "nouveau-mot-de-passe", params(), &cle).unwrap();
        assert_ne!(ins.kdf.sel, nouvelle.kdf.sel);
        let cles = ClesPoste::deriver(b"nouveau-mot-de-passe", &nouvelle.kdf).unwrap();
        assert_eq!(
            cles.ouvrir(&nouvelle.enveloppe).unwrap().expose_for_tests(),
            cle.expose_for_tests()
        );
    }

    #[test]
    fn logins() {
        assert_eq!(normaliser_login("  Hugo.H-1_ ").unwrap(), "hugo.h-1_");
        assert!(normaliser_login("ab").is_err());
        assert!(normaliser_login(&"a".repeat(65)).is_err());
        assert!(normaliser_login("hugo hennetin").is_err());
        assert!(normaliser_login("élodie").is_err());
        assert!(Inscription::nouvelle("x", "mot-de-passe-long", params()).is_err());
    }

    #[test]
    fn mot_de_passe_trop_court() {
        assert!(verifier_mot_de_passe("court").is_err());
        assert!(verifier_mot_de_passe("dix-caract").is_ok());
        assert!(Inscription::nouvelle("hugo", "court", params()).is_err());
    }

    #[test]
    fn serialisation_sans_fuite() {
        let (ins, _) = Inscription::nouvelle("hugo", "mot-de-passe-long", params()).unwrap();
        let json = serde_json::to_string(&ins).unwrap();
        let relu: Inscription = serde_json::from_str(&json).unwrap();
        assert_eq!(relu, ins);
        assert_eq!(format!("{:?}", ins.connexion), "CleConnexion(***)");
        let kdf = Kdf::nouveau(params()).unwrap();
        assert_eq!(
            format!("{:?}", ClesPoste::deriver(b"x", &kdf).unwrap()),
            "ClesPoste(***)"
        );
        assert!(CleConnexion::try_from("zz".to_string()).is_err());
        assert!(CleConnexion::try_from("abcd".to_string()).is_err());
    }

    #[test]
    fn cle_aleatoire() {
        let a = MasterKey::random().unwrap();
        let b = MasterKey::random().unwrap();
        assert_ne!(a.expose_for_tests(), b.expose_for_tests());
    }
}
