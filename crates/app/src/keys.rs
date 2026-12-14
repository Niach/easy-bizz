//! The workspace key: one 256-bit key opens a workspace's vault and state.
//!
//! In production it lives in the operating system's key store
//! ([`OsKeyStore`]: Secret Service, Keychain, Credential Manager); the data
//! folder never holds it. The owner can write it down as a recovery key
//! ([`MasterKey::recovery`]) and open the folder with it on another computer.

use std::fmt;

use vault::Sha256;
use vault::keys::AeadKeyWrap;

use crate::error::{Error, Result};

/// The holder id of the owner's key in the vault.
pub(crate) const OWNER: &str = "owner";

/// Crockford's base 32: no I, L, O or U, so a written key reads back.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Checksum bytes after the 32 key bytes: 35 bytes are exactly 56 characters.
const CHECK: usize = 3;

/// The key of a workspace. Never printed by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct MasterKey([u8; 32]);

impl MasterKey {
    /// A new random key from the operating system.
    pub fn generate() -> Result<Self> {
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(|e| Error::KeyStore(e.to_string()))?;
        Ok(Self(key))
    }

    /// A key from its bytes.
    #[must_use]
    pub fn from_bytes(key: [u8; 32]) -> Self {
        Self(key)
    }

    /// The recovery key to write down: 14 groups of four letters and digits,
    /// the last characters a checksum against typing errors.
    #[must_use]
    pub fn recovery(&self) -> String {
        let mut bytes = self.0.to_vec();
        bytes.extend_from_slice(&Sha256::of(&self.0).0[..CHECK]);
        let mut out = String::new();
        let (mut acc, mut bits) = (0u32, 0);
        let mut n = 0;
        for b in bytes {
            acc = (acc << 8) | u32::from(b);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                if n > 0 && n % 4 == 0 {
                    out.push('-');
                }
                out.push(char::from(ALPHABET[(acc >> bits) as usize & 31]));
                n += 1;
            }
            acc &= (1 << bits) - 1;
        }
        out
    }

    /// Reads a recovery key back; case, spaces and dashes do not matter, and
    /// O/I/L read as 0/1/1.
    pub fn from_recovery(text: &str) -> Result<Self> {
        let mut bytes = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let v = ALPHABET
                .iter()
                .position(|a| char::from(*a) == c)
                .ok_or(Error::RecoveryKey)?;
            acc = (acc << 5) | u32::try_from(v).unwrap_or(0);
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                bytes.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        let key: [u8; 32] = bytes
            .get(..32)
            .and_then(|k| k.try_into().ok())
            .ok_or(Error::RecoveryKey)?;
        if bytes[32..] != Sha256::of(&key).0[..CHECK] {
            return Err(Error::RecoveryKey);
        }
        Ok(Self(key))
    }

    pub(crate) fn ekey(&self) -> AeadKeyWrap {
        AeadKeyWrap::from_bytes(OWNER, self.0)
    }
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKey(…)")
    }
}

/// The `keys` port: where workspace keys are kept, by workspace id.
pub trait KeyStore: Send {
    /// The key of a workspace, if this computer has it.
    fn load(&self, workspace: &str) -> Result<Option<MasterKey>>;
    /// Keeps the key of a workspace.
    fn save(&self, workspace: &str, key: &MasterKey) -> Result<()>;
}

/// The operating system's key store: Secret Service on Linux, the Keychain on
/// macOS, the Credential Manager on Windows.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsKeyStore;

impl OsKeyStore {
    fn entry(workspace: &str) -> Result<keyring::Entry> {
        keyring::Entry::new("easy-bizz", workspace).map_err(|e| Error::KeyStore(e.to_string()))
    }
}

impl KeyStore for OsKeyStore {
    fn load(&self, workspace: &str) -> Result<Option<MasterKey>> {
        match Self::entry(workspace)?.get_password() {
            Ok(text) => MasterKey::from_recovery(&text).map(Some),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(Error::KeyStore(e.to_string())),
        }
    }

    fn save(&self, workspace: &str, key: &MasterKey) -> Result<()> {
        Self::entry(workspace)?
            .set_password(&key.recovery())
            .map_err(|e| Error::KeyStore(e.to_string()))
    }
}

/// One fixed key for every workspace, for tests and demos. Never for real
/// data: it protects nothing.
#[derive(Debug, Clone)]
pub struct FixedKeyStore(pub MasterKey);

impl FixedKeyStore {
    /// A store that always answers `key`.
    #[must_use]
    pub fn new(key: [u8; 32]) -> Self {
        Self(MasterKey(key))
    }
}

impl KeyStore for FixedKeyStore {
    fn load(&self, _: &str) -> Result<Option<MasterKey>> {
        Ok(Some(self.0.clone()))
    }

    fn save(&self, _: &str, _: &MasterKey) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_key_round_trips_and_catches_typing_errors() {
        for seed in 0..64u8 {
            let key = MasterKey(std::array::from_fn(|i| {
                seed.wrapping_mul(31).wrapping_add(i as u8 * 7)
            }));
            let text = key.recovery();
            assert_eq!(text.len(), 56 + 13, "{text}");
            assert_eq!(MasterKey::from_recovery(&text).unwrap(), key);
            let sloppy = text.to_lowercase().replace('-', " ").replace('0', "o");
            assert_eq!(MasterKey::from_recovery(&sloppy).unwrap(), key);
            let first = if text.starts_with('7') { "8" } else { "7" };
            let wrong = format!("{first}{}", &text[1..]);
            assert!(MasterKey::from_recovery(&wrong).is_err());
        }
        for bad in ["", "ABCD", "ÄÖÜ", &"0".repeat(200)] {
            assert!(MasterKey::from_recovery(bad).is_err(), "{bad}");
        }
        let key = MasterKey::generate().unwrap();
        assert_ne!(key, MasterKey::generate().unwrap());
        assert_eq!(format!("{key:?}"), "MasterKey(…)");
    }
}
