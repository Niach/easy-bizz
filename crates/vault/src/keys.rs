//! The `keys` port: one content key per space, wrapped per key holder's ekey.
//!
//! - Every space has one random 256-bit content key. Originals, document
//!   events and secrets of the space are sealed with it (AES-256-GCM).
//! - The content key is stored only wrapped, once per holder ([`Grant`]):
//!   the owner gets every space, a Steuerberater the spaces shared with them,
//!   optionally limited to a period.
//! - [`KeyWrap`] is the ekey. [`AeadKeyWrap`] is a symmetric stand-in
//!   (AES-256-GCM with a 256-bit key-encryption key); another ekey can
//!   implement the same trait later.
//!
//! A period limit is a policy filter of the vault, not cryptography: one
//! content key per space means a holder of the key could decrypt the space's
//! other periods. Per-period keys are a later step.

use std::collections::BTreeMap;
use std::fmt;

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::doctype::HolderRole;
use crate::error::{Error, Result};
use crate::model::SpaceId;

const VERSION: u8 = 1;
const NONCE: usize = 12;

/// A holder's id (the ekey's id).
pub type HolderId = String;

fn seal_with(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ct = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .expect("AES-GCM encryption does not fail for in-memory buffers");
    let mut out = Vec::with_capacity(1 + NONCE + ct.len());
    out.push(VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

fn open_with(key: &[u8; 32], sealed: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < 1 + NONCE || sealed[0] != VERSION {
        return Err(Error::Crypto("not a sealed v1 box".into()));
    }
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    cipher
        .decrypt(
            Nonce::from_slice(&sealed[1..=NONCE]),
            Payload {
                msg: &sealed[1 + NONCE..],
                aad,
            },
        )
        .map_err(|_| Error::Crypto("wrong key or tampered data".into()))
}

fn random_key() -> [u8; 32] {
    Aes256Gcm::generate_key(OsRng).into()
}

/// A space's content key. Never stored unwrapped; never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct ContentKey([u8; 32]);

impl ContentKey {
    /// A new random key.
    #[must_use]
    pub fn generate() -> Self {
        Self(random_key())
    }

    /// Encrypts and authenticates `plaintext`, bound to `aad`.
    #[must_use]
    pub fn seal(&self, plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
        seal_with(&self.0, plaintext, aad)
    }

    /// Opens what [`ContentKey::seal`] sealed with the same `aad`.
    pub fn open(&self, sealed: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        open_with(&self.0, sealed, aad)
    }
}

impl fmt::Debug for ContentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContentKey(…)")
    }
}

/// An ekey: wraps and unwraps content keys for one holder. An ekey that only
/// holds the recipient's public part (sharing with a Steuerberater) may fail
/// to unwrap.
pub trait KeyWrap: Send {
    /// The holder this ekey belongs to.
    fn holder(&self) -> &str;
    /// Wraps a space's content key for this holder.
    fn wrap(&self, key: &ContentKey, space: SpaceId) -> Result<Vec<u8>>;
    /// Unwraps a content key wrapped by [`KeyWrap::wrap`] for the same space.
    fn unwrap(&self, wrapped: &[u8], space: SpaceId) -> Result<ContentKey>;
}

/// A symmetric ekey stand-in: AES-256-GCM under a 256-bit key-encryption
/// key, the space id as associated data.
pub struct AeadKeyWrap {
    holder: HolderId,
    kek: [u8; 32],
}

impl AeadKeyWrap {
    /// A new random ekey for `holder`.
    #[must_use]
    pub fn generate(holder: impl Into<HolderId>) -> Self {
        Self::from_bytes(holder, random_key())
    }

    /// An ekey from its key bytes.
    #[must_use]
    pub fn from_bytes(holder: impl Into<HolderId>, kek: [u8; 32]) -> Self {
        Self {
            holder: holder.into(),
            kek,
        }
    }
}

impl fmt::Debug for AeadKeyWrap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AeadKeyWrap({})", self.holder)
    }
}

fn wrap_aad(space: SpaceId) -> Vec<u8> {
    [b"vault.keywrap.v1:".as_slice(), space.uuid().as_bytes()].concat()
}

impl KeyWrap for AeadKeyWrap {
    fn holder(&self) -> &str {
        &self.holder
    }

    fn wrap(&self, key: &ContentKey, space: SpaceId) -> Result<Vec<u8>> {
        Ok(seal_with(&self.kek, &key.0, &wrap_aad(space)))
    }

    fn unwrap(&self, wrapped: &[u8], space: SpaceId) -> Result<ContentKey> {
        let raw = open_with(&self.kek, wrapped, &wrap_aad(space))?;
        let arr: [u8; 32] = raw
            .try_into()
            .map_err(|_| Error::Crypto("wrapped key is not 256 bits".into()))?;
        Ok(ContentKey(arr))
    }
}

/// A person or office holding an ekey.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyHolder {
    /// The ekey's id.
    pub id: HolderId,
    /// Owner or Steuerberater.
    pub role: HolderRole,
    /// Display name.
    pub name: String,
}

/// An inclusive date range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Period {
    /// First day.
    pub from: NaiveDate,
    /// Last day.
    pub to: NaiveDate,
}

impl Period {
    /// Whether `date` lies in the period.
    #[must_use]
    pub fn contains(&self, date: NaiveDate) -> bool {
        self.from <= date && date <= self.to
    }
}

/// A space's content key, wrapped for one holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The holder.
    pub holder: HolderId,
    /// Their role.
    pub role: HolderRole,
    /// Only documents dated in this period (Steuerberater); `None` = all.
    pub period: Option<Period>,
    /// The wrapped content key.
    #[serde(with = "hexbytes")]
    pub wrapped: Vec<u8>,
}

/// The wrapped keys of every space, and the spaces' sealed secrets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keyring {
    grants: BTreeMap<SpaceId, Vec<Grant>>,
    secrets: BTreeMap<(SpaceId, String), Vec<u8>>,
}

impl Keyring {
    /// Adds or replaces the holder's grant on a space.
    pub fn grant(&mut self, space: SpaceId, grant: Grant) {
        let list = self.grants.entry(space).or_default();
        list.retain(|g| g.holder != grant.holder);
        list.push(grant);
    }

    /// Removes the holder's grant on a space.
    pub fn revoke(&mut self, space: SpaceId, holder: &str) {
        if let Some(list) = self.grants.get_mut(&space) {
            list.retain(|g| g.holder != holder);
        }
    }

    /// The holder's grant on a space.
    #[must_use]
    pub fn grant_of(&self, space: SpaceId, holder: &str) -> Option<&Grant> {
        self.grants.get(&space)?.iter().find(|g| g.holder == holder)
    }

    /// Every grant of a space.
    #[must_use]
    pub fn grants(&self, space: SpaceId) -> &[Grant] {
        self.grants.get(&space).map_or(&[], Vec::as_slice)
    }

    /// The spaces the holder has a grant on.
    pub fn spaces_of<'a>(&'a self, holder: &'a str) -> impl Iterator<Item = SpaceId> + 'a {
        self.grants
            .iter()
            .filter(move |(_, gs)| gs.iter().any(|g| g.holder == holder))
            .map(|(s, _)| *s)
    }

    /// Unwraps the space's content key with the holder's ekey.
    pub fn open_space(&self, space: SpaceId, ekey: &dyn KeyWrap) -> Result<ContentKey> {
        let g = self
            .grant_of(space, ekey.holder())
            .ok_or(Error::NoAccess(space))?;
        ekey.unwrap(&g.wrapped, space)
    }

    /// Stores a credential secret sealed with the space's content key
    /// (already sealed by the caller).
    pub fn put_secret(&mut self, space: SpaceId, slot: &str, sealed: Vec<u8>) {
        self.secrets.insert((space, slot.to_string()), sealed);
    }

    /// The sealed secret of a slot.
    #[must_use]
    pub fn sealed_secret(&self, space: SpaceId, slot: &str) -> Option<&[u8]> {
        self.secrets
            .get(&(space, slot.to_string()))
            .map(Vec::as_slice)
    }
}

/// The associated data a secret is sealed with.
#[must_use]
pub fn secret_aad(space: SpaceId, slot: &str) -> Vec<u8> {
    format!("vault.secret.v1:{space}:{slot}").into_bytes()
}

pub(crate) mod hexbytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        hex::decode(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}
