//! Cursors: where an extension's last run stopped, so a re-sync resumes
//! after the last item instead of starting over.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use crate::error::Result;

/// Cursor storage, one opaque string per extension.
pub trait CursorStore: Send {
    /// The extension's cursor.
    fn get(&self, extension: &str) -> Result<Option<String>>;
    /// Stores the extension's cursor (durably, before returning).
    fn set(&mut self, extension: &str, cursor: &str) -> Result<()>;
}

/// Cursors in memory.
#[derive(Debug, Default)]
pub struct MemoryCursors {
    cursors: BTreeMap<String, String>,
}

impl CursorStore for MemoryCursors {
    fn get(&self, extension: &str) -> Result<Option<String>> {
        Ok(self.cursors.get(extension).cloned())
    }

    fn set(&mut self, extension: &str, cursor: &str) -> Result<()> {
        self.cursors.insert(extension.into(), cursor.into());
        Ok(())
    }
}

/// Cursors in one JSON file, replaced atomically on every write.
#[derive(Debug)]
pub struct FsCursors {
    path: PathBuf,
}

impl FsCursors {
    /// Cursors at `path` (created on the first write).
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn load(&self) -> Result<BTreeMap<String, String>> {
        match fs::read(&self.path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e.into()),
        }
    }
}

impl CursorStore for FsCursors {
    fn get(&self, extension: &str) -> Result<Option<String>> {
        Ok(self.load()?.remove(extension))
    }

    fn set(&mut self, extension: &str, cursor: &str) -> Result<()> {
        let mut all = self.load()?;
        all.insert(extension.into(), cursor.into());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(&all)?)?;
        f.sync_all()?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}
