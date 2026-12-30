//! Who may release easy-bizz.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};

use crate::{Result, Trouble};

/// The release keys (minisign). A file needs the signature of ONE of them.
///
/// The private half of the first is a secret of the release workflow and
/// nowhere else. A second key goes in here before the first is retired: the
/// release that brings it is still signed with the old one, the releases after
/// it with the new one (packaging/README.md).
pub const KEYS: &[&str] = &["RWQwNVZkbbFZxP+y4Xj4E5axcdl47RUJgNehtXlfYe3a7K6LWQjlVy6R"];

/// The keys this build trusts. A build for tests names its own instead.
pub fn keys() -> Vec<String> {
    match option_env!("EASY_BIZZ_UPDATE_TEST_KEY") {
        Some(key) if !key.trim().is_empty() => vec![key.trim().into()],
        _ => KEYS.iter().map(|k| (*k).into()).collect(),
    }
}

/// Whether one of `keys` signed `data`.
pub fn check(keys: &[String], data: &[u8], signature: &str) -> Result<()> {
    let wrong = |e: &dyn std::fmt::Display| Trouble::Untrusted(format!("signature: {e}"));
    let signature = Signature::decode(signature).map_err(|e| wrong(&e))?;
    let signed = keys.iter().any(|key| {
        PublicKey::from_base64(key).is_ok_and(|key| key.verify(data, &signature, false).is_ok())
    });
    signed
        .then_some(())
        .ok_or_else(|| wrong(&"not one of ours"))
}

/// The checksum of the file `name` in a `SHA256SUMS.txt`.
pub fn sum_of(sums: &str, name: &str) -> Option<String> {
    let mut found = sums.lines().filter_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start_matches([' ', '*']);
        let sum = sum.to_ascii_lowercase();
        let whole = sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
        (whole && file == name).then_some(sum)
    });
    // Named twice, it is not clear which one counts.
    found.next().filter(|_| found.next().is_none())
}

pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The checksum of a file on the disk.
pub fn sum(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hex(&hash.finalize())),
            n => hash.update(&buffer[..n]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_in_the_program_are_keys() {
        assert!(!KEYS.is_empty());
        for key in KEYS {
            PublicKey::from_base64(key).unwrap();
        }
    }

    #[test]
    fn a_checksum_belongs_to_exactly_one_name() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        let sums = format!("{a}  x-1.exe\n{b} *y-1.exe\nshort  z-1.exe\n{a}  w\n{b}  w\n");
        assert_eq!(sum_of(&sums, "x-1.exe"), Some(a));
        assert_eq!(sum_of(&sums, "y-1.exe"), Some(b.to_lowercase()));
        for none in ["z-1.exe", "w", "x-1", "1.exe"] {
            assert_eq!(sum_of(&sums, none), None, "{none}");
        }
    }
}
