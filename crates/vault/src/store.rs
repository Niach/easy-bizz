//! The `vault.store` port: content-addressed blobs.
//!
//! A blob's address is the SHA-256 of the bytes stored. The vault stores
//! originals sealed with the space's content key, so the store never sees
//! plaintext; the document keeps the SHA-256 of the original separately.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::model::{BlobId, Sha256};

/// Content-addressed blob storage.
pub trait BlobStore: Send {
    /// Stores `bytes` and returns their address. Storing the same bytes twice
    /// is a no-op.
    fn put(&mut self, bytes: &[u8]) -> Result<BlobId>;
    /// The bytes at an address, verified against it.
    fn get(&self, id: &BlobId) -> Result<Vec<u8>>;
    /// Whether a blob exists.
    fn contains(&self, id: &BlobId) -> bool;
    /// Removes a blob (after a confirmed deletion).
    fn remove(&mut self, id: &BlobId) -> Result<()>;
}

fn missing(id: &BlobId) -> Error {
    Error::Io(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("blob {id}"),
    ))
}

/// Blobs in memory.
#[derive(Debug, Default)]
pub struct MemoryBlobStore {
    blobs: BTreeMap<BlobId, Vec<u8>>,
}

impl BlobStore for MemoryBlobStore {
    fn put(&mut self, bytes: &[u8]) -> Result<BlobId> {
        let id = BlobId(Sha256::of(bytes));
        self.blobs.entry(id).or_insert_with(|| bytes.to_vec());
        Ok(id)
    }

    fn get(&self, id: &BlobId) -> Result<Vec<u8>> {
        self.blobs.get(id).cloned().ok_or_else(|| missing(id))
    }

    fn contains(&self, id: &BlobId) -> bool {
        self.blobs.contains_key(id)
    }

    fn remove(&mut self, id: &BlobId) -> Result<()> {
        self.blobs.remove(id);
        Ok(())
    }
}

/// Blobs as files: `<root>/<first two hex digits>/<rest>`, written to a
/// temporary file, synced, then renamed into place.
#[derive(Debug)]
pub struct FsBlobStore {
    root: PathBuf,
}

impl FsBlobStore {
    /// A store under `root` (created if missing).
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn path(&self, id: &BlobId) -> PathBuf {
        let hex = id.0.hex();
        self.root.join(&hex[..2]).join(&hex[2..])
    }

    /// The root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl BlobStore for FsBlobStore {
    fn put(&mut self, bytes: &[u8]) -> Result<BlobId> {
        let id = BlobId(Sha256::of(bytes));
        let path = self.path(&id);
        if path.exists() {
            return Ok(id);
        }
        let dir = path.parent().unwrap_or(&self.root);
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, &path)?;
        Ok(id)
    }

    fn get(&self, id: &BlobId) -> Result<Vec<u8>> {
        let bytes = fs::read(self.path(id)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => missing(id),
            _ => Error::Io(e),
        })?;
        if Sha256::of(&bytes) != id.0 {
            return Err(Error::Invalid(format!("blob {id} is corrupt")));
        }
        Ok(bytes)
    }

    fn contains(&self, id: &BlobId) -> bool {
        self.path(id).exists()
    }

    fn remove(&mut self, id: &BlobId) -> Result<()> {
        match fs::remove_file(self.path(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}
