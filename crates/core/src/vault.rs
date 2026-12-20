//! Coffre chiffré.
//!
//! - Le mot de passe maître est dérivé en clé de 256 bits avec Argon2id.
//! - Chaque secret est chiffré côté client avec XChaCha20-Poly1305 (nonce
//!   aléatoire de 192 bits, jamais réutilisé) avant d'être écrit en base.
//! - Une valeur de vérification permet de savoir si le mot de passe saisi
//!   est le bon sans stocker de hash du mot de passe.
//! - Les clés et les clairs sont effacés de la mémoire (`zeroize`).

use std::time::{Duration, Instant};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{Error, Result};

/// Taille de la clé maître (octets).
pub const KEY_LEN: usize = 32;
/// Taille du nonce XChaCha20 (octets).
pub const NONCE_LEN: usize = 24;
/// Taille du sel Argon2 (octets).
pub const SALT_LEN: usize = 16;

/// Texte chiffré pour vérifier le mot de passe maître.
const CHECK_PLAINTEXT: &[u8] = b"rackline-vault-check-v1";

/// Paramètres Argon2id, stockés à côté du sel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    /// Mémoire en Kio.
    pub m_cost: u32,
    /// Nombre de passes.
    pub t_cost: u32,
    /// Parallélisme.
    pub p_cost: u32,
}

impl Default for KdfParams {
    /// 64 Mio, 3 passes, 1 voie : recommandation OWASP pour Argon2id.
    fn default() -> Self {
        Self {
            m_cost: 64 * 1024,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

impl KdfParams {
    /// Paramètres légers, réservés aux tests.
    #[doc(hidden)]
    pub fn insecure_for_tests() -> Self {
        Self {
            m_cost: 8,
            t_cost: 1,
            p_cost: 1,
        }
    }
}

/// Clé maître dérivée du mot de passe. Effacée à la destruction.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct MasterKey([u8; KEY_LEN]);

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey(***)")
    }
}

impl MasterKey {
    /// Dérive la clé avec Argon2id.
    pub fn derive(password: &[u8], salt: &[u8], params: KdfParams) -> Result<Self> {
        let p = Params::new(params.m_cost, params.t_cost, params.p_cost, Some(KEY_LEN))
            .map_err(|e| Error::Crypto(format!("paramètres Argon2 : {e}")))?;
        let mut key = [0u8; KEY_LEN];
        Argon2::new(Algorithm::Argon2id, Version::V0x13, p)
            .hash_password_into(password, salt, &mut key)
            .map_err(|e| Error::Crypto(format!("Argon2 : {e}")))?;
        Ok(Self(key))
    }

    /// Octets de la clé, pour comparer deux clés dans les tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn expose_for_tests(&self) -> [u8; KEY_LEN] {
        self.0
    }

    /// Clé tirée de 32 octets déjà secrets (clé de compte, sortie HKDF).
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    /// Nouvelle clé aléatoire (clé de compte du serveur RackLine).
    pub fn random() -> Result<Self> {
        Ok(Self(random_bytes::<KEY_LEN>()?))
    }

    /// Octets de la clé, pour la dérivation (HKDF) et l'enveloppe de la
    /// clé de compte. Ne jamais les journaliser.
    pub(crate) fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new_from_slice(&self.0).expect("clé de 32 octets")
    }

    /// Chiffre un secret. `aad` lie le chiffré à son contexte (table, nom...)
    /// pour qu'on ne puisse pas le recopier ailleurs.
    pub fn seal(&self, plaintext: &[u8], aad: &[u8]) -> Result<Sealed> {
        let nonce = random_bytes::<NONCE_LEN>()?;
        let ciphertext = self
            .cipher()
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| Error::Crypto("chiffrement impossible".into()))?;
        Ok(Sealed {
            nonce: nonce.to_vec(),
            ciphertext,
        })
    }

    /// Déchiffre un secret ; le clair est effacé quand il sort de portée.
    pub fn open(&self, sealed: &Sealed, aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let nonce: [u8; NONCE_LEN] = sealed
            .nonce
            .as_slice()
            .try_into()
            .map_err(|_| Error::Crypto("nonce invalide".into()))?;
        self.cipher()
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &sealed.ciphertext,
                    aad,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| Error::Crypto("déchiffrement impossible (clé ou donnée invalide)".into()))
    }

    /// Chiffre une chaîne UTF-8.
    pub fn seal_str(&self, plaintext: &str, aad: &[u8]) -> Result<Sealed> {
        self.seal(plaintext.as_bytes(), aad)
    }

    /// Déchiffre une chaîne UTF-8.
    pub fn open_str(&self, sealed: &Sealed, aad: &[u8]) -> Result<Zeroizing<String>> {
        let bytes = self.open(sealed, aad)?;
        let s =
            std::str::from_utf8(&bytes).map_err(|_| Error::Crypto("secret non UTF-8".into()))?;
        Ok(Zeroizing::new(s.to_owned()))
    }
}

/// Secret chiffré : nonce + chiffré (tag Poly1305 inclus).
///
/// Sérialisé sous la forme texte `nonce:chiffré` en hexadécimal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Sealed {
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

impl Sealed {
    /// Forme texte `nonce:chiffré` en hexadécimal, pour le fichier local.
    pub fn to_hex(&self) -> String {
        format!(
            "{}:{}",
            hex::encode(&self.nonce),
            hex::encode(&self.ciphertext)
        )
    }

    /// Relit la forme texte produite par [`Sealed::to_hex`].
    pub fn from_hex(s: &str) -> Result<Self> {
        let (n, c) = s
            .split_once(':')
            .ok_or_else(|| Error::Crypto("format nonce:chiffré attendu".into()))?;
        let bad = |_| Error::Crypto("hexadécimal invalide".into());
        Ok(Self {
            nonce: hex::decode(n).map_err(bad)?,
            ciphertext: hex::decode(c).map_err(bad)?,
        })
    }
}

impl From<Sealed> for String {
    fn from(s: Sealed) -> String {
        s.to_hex()
    }
}

impl TryFrom<String> for Sealed {
    type Error = Error;

    fn try_from(s: String) -> Result<Self> {
        Sealed::from_hex(&s)
    }
}

/// Métadonnées du coffre (table `vault_meta` ou fichier local) : de quoi
/// dériver la clé et vérifier le mot de passe, sans jamais le stocker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultMeta {
    #[serde(with = "hex_bytes")]
    pub salt: Vec<u8>,
    pub params: KdfParams,
    /// Valeur connue chiffrée avec la clé maître.
    pub check: Sealed,
}

impl VaultMeta {
    /// Crée un nouveau coffre pour ce mot de passe.
    pub fn create(password: &[u8], params: KdfParams) -> Result<(Self, MasterKey)> {
        let salt = random_bytes::<SALT_LEN>()?.to_vec();
        let key = MasterKey::derive(password, &salt, params)?;
        let check = key.seal(CHECK_PLAINTEXT, b"vault_meta")?;
        Ok((
            Self {
                salt,
                params,
                check,
            },
            key,
        ))
    }

    /// Vérifie le mot de passe et rend la clé maître.
    pub fn unlock(&self, password: &[u8]) -> Result<MasterKey> {
        let key = MasterKey::derive(password, &self.salt, self.params)?;
        match key.open(&self.check, b"vault_meta") {
            Ok(v) if v.as_slice() == CHECK_PLAINTEXT => Ok(key),
            _ => Err(Error::BadPassword),
        }
    }
}

/// État du coffre en cours d'utilisation, avec verrouillage automatique.
#[derive(Debug)]
pub struct Vault {
    key: Option<MasterKey>,
    last_activity: Instant,
    lock_after: Option<Duration>,
}

impl Vault {
    /// Coffre verrouillé. `lock_after_minutes = 0` désactive le verrouillage
    /// automatique.
    pub fn new(lock_after_minutes: u32) -> Self {
        Self {
            key: None,
            last_activity: Instant::now(),
            lock_after: (lock_after_minutes > 0)
                .then(|| Duration::from_secs(u64::from(lock_after_minutes) * 60)),
        }
    }

    /// Déverrouille avec le mot de passe maître.
    pub fn unlock(&mut self, meta: &VaultMeta, password: &[u8]) -> Result<()> {
        self.key = Some(meta.unlock(password)?);
        self.last_activity = Instant::now();
        Ok(())
    }

    /// Déverrouille avec une clé déjà dérivée.
    pub fn unlock_with_key(&mut self, key: MasterKey) {
        self.key = Some(key);
        self.last_activity = Instant::now();
    }

    /// Verrouille : la clé est effacée de la mémoire.
    pub fn lock(&mut self) {
        self.key = None;
    }

    /// Verrouille si le délai d'inactivité est dépassé. Rend `true` si le
    /// coffre vient d'être verrouillé.
    pub fn check_idle(&mut self) -> bool {
        if let (Some(_), Some(limit)) = (&self.key, self.lock_after)
            && self.last_activity.elapsed() >= limit
        {
            self.lock();
            return true;
        }
        false
    }

    /// Le coffre est-il ouvert ?
    pub fn is_unlocked(&self) -> bool {
        self.key.is_some()
    }

    /// Clé maître ; compte comme une activité.
    pub fn key(&mut self) -> Result<&MasterKey> {
        self.check_idle();
        self.last_activity = Instant::now();
        self.key.as_ref().ok_or(Error::Locked)
    }
}

/// Octets aléatoires du système.
pub fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| Error::Crypto(format!("aléa système : {e}")))?;
    Ok(b)
}

pub(crate) mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        hex::decode(s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> KdfParams {
        KdfParams::insecure_for_tests()
    }

    #[test]
    fn create_then_unlock() {
        let (meta, key) = VaultMeta::create(b"correct horse", params()).unwrap();
        let again = meta.unlock(b"correct horse").unwrap();
        assert_eq!(key.0, again.0);
        assert!(matches!(meta.unlock(b"mauvais"), Err(Error::BadPassword)));
    }

    #[test]
    fn seal_open_with_aad() {
        let (_, key) = VaultMeta::create(b"pw", params()).unwrap();
        let s = key.seal_str("hunter2", b"credentials:1").unwrap();
        assert_ne!(s.ciphertext, b"hunter2");
        assert_eq!(s.nonce.len(), NONCE_LEN);
        assert_eq!(
            key.open_str(&s, b"credentials:1").unwrap().as_str(),
            "hunter2"
        );
        assert!(key.open(&s, b"credentials:2").is_err());
    }

    #[test]
    fn nonces_differ() {
        let (_, key) = VaultMeta::create(b"pw", params()).unwrap();
        let a = key.seal(b"x", b"").unwrap();
        let b = key.seal(b"x", b"").unwrap();
        assert_ne!(a.nonce, b.nonce);
    }

    #[test]
    fn tampered_ciphertext_fails() {
        let (_, key) = VaultMeta::create(b"pw", params()).unwrap();
        let mut s = key.seal(b"secret", b"").unwrap();
        s.ciphertext[0] ^= 1;
        assert!(key.open(&s, b"").is_err());
    }

    #[test]
    fn hex_roundtrip() {
        let (_, key) = VaultMeta::create(b"pw", params()).unwrap();
        let s = key.seal(b"secret", b"").unwrap();
        assert_eq!(Sealed::from_hex(&s.to_hex()).unwrap(), s);
    }

    #[test]
    fn vault_lock_cycle() {
        let (meta, _) = VaultMeta::create(b"pw", params()).unwrap();
        let mut v = Vault::new(0);
        assert!(matches!(v.key(), Err(Error::Locked)));
        v.unlock(&meta, b"pw").unwrap();
        assert!(v.key().is_ok());
        assert!(!v.check_idle());
        v.lock();
        assert!(!v.is_unlocked());
    }

    #[test]
    fn debug_hides_key() {
        let (_, key) = VaultMeta::create(b"pw", params()).unwrap();
        assert_eq!(format!("{key:?}"), "MasterKey(***)");
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    #[test]
    fn vault_idle_lock_and_key_unlock() {
        let (_, key) = VaultMeta::create(b"pw", KdfParams::insecure_for_tests()).unwrap();
        let mut v = Vault::new(15);
        assert_eq!(v.lock_after, Some(Duration::from_secs(900)));
        v.unlock_with_key(key);
        assert!(v.is_unlocked());
        v.lock_after = Some(Duration::ZERO);
        assert!(v.check_idle());
        assert!(!v.is_unlocked());
        assert!(!v.check_idle());
    }

    #[test]
    fn bad_inputs() {
        let (_, key) = VaultMeta::create(b"pw", KdfParams::insecure_for_tests()).unwrap();
        assert!(Sealed::from_hex("pas-de-deux-points").is_err());
        assert!(Sealed::from_hex("zz:00").is_err());
        assert!(Sealed::try_from("00:zz".to_owned()).is_err());
        let bad_nonce = Sealed {
            nonce: vec![0; 3],
            ciphertext: vec![0; 20],
        };
        assert!(key.open(&bad_nonce, b"").is_err());
        let not_utf8 = key.seal(&[0xff, 0xfe], b"").unwrap();
        assert!(key.open_str(&not_utf8, b"").is_err());
        let bad = KdfParams {
            m_cost: 1,
            t_cost: 0,
            p_cost: 0,
        };
        assert!(MasterKey::derive(b"pw", b"saltsaltsalt", bad).is_err());
        assert!(MasterKey::derive(b"pw", b"x", KdfParams::insecure_for_tests()).is_err());
        assert_eq!(KdfParams::default().m_cost, 65536);
        let s: String = key.seal(b"a", b"").unwrap().into();
        assert!(s.contains(':'));
    }
}
