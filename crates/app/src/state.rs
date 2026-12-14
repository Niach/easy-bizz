//! The workspace's own state next to the vault: settings and books, in one
//! file sealed with the state key, replaced atomically on every save.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use accounting::handoff::BooksSnapshot;
use serde::{Deserialize, Serialize};
use vault::keys::ContentKey;

use crate::drafts::{Counters, Customer, Draft};
use crate::error::{Error, Result};
use crate::export::ExportRecord;
use crate::extensions::Added;
use crate::settings::Settings;
use crate::view::InvoiceId;

/// What a workspace remembers besides its documents.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct State {
    pub settings: Settings,
    pub books: BooksSnapshot,
    #[serde(default)]
    pub desk: Desk,
}

/// What lies on the desk: work in progress and records of the workspace.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Desk {
    pub drafts: Vec<Draft>,
    pub counters: Counters,
    /// The customers of issued invoices, by name.
    pub customers: Vec<Customer>,
    /// Documents the owner set aside: kept, but not invoices to handle.
    pub set_aside: BTreeSet<InvoiceId>,
    pub exports: Vec<ExportRecord>,
    /// The optional extensions the owner added.
    pub extensions: Vec<Added>,
}

/// Writes a file so that a crash leaves the old or the new one, never half.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    // The rename itself must reach the disk. Windows cannot open a folder.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// The sealed state file.
pub(crate) struct StateFile {
    path: PathBuf,
    key: ContentKey,
    aad: Vec<u8>,
}

impl StateFile {
    pub fn new(dir: &Path, workspace: &str, key: ContentKey) -> Self {
        Self {
            path: dir.join("state.bin"),
            key,
            aad: format!("easybizz.state.v1:{workspace}").into_bytes(),
        }
    }

    pub fn load(&self) -> Result<State> {
        let sealed = fs::read(&self.path)?;
        let json = self
            .key
            .open(&sealed, &self.aad)
            .map_err(|e| Error::Damaged(e.to_string()))?;
        serde_json::from_slice(&json).map_err(|e| Error::Damaged(e.to_string()))
    }

    pub fn save(&self, state: &State) -> Result<()> {
        let json = serde_json::to_vec(state).map_err(|e| Error::Damaged(e.to_string()))?;
        Ok(write_atomic(&self.path, &self.key.seal(&json, &self.aad))?)
    }
}
