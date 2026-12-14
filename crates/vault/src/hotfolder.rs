//! The `fs/hotfolder` port: files dropped into a directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::Result;

/// A file found in a hot folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotfolderItem {
    /// Its path.
    pub path: PathBuf,
    /// Its file name.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Last modification.
    pub modified: SystemTime,
}

impl HotfolderItem {
    /// Reads the file.
    pub fn read(&self) -> Result<Vec<u8>> {
        Ok(fs::read(&self.path)?)
    }
}

/// A source of dropped files.
pub trait Hotfolder {
    /// The files ready to take, oldest first (then by name).
    fn scan(&self) -> Result<Vec<HotfolderItem>>;
}

/// A directory, not recursive. Skips hidden files and files still being
/// written (`.tmp`, `.part`, `.crdownload`, `~` suffix).
#[derive(Debug, Clone)]
pub struct FsHotfolder {
    dir: PathBuf,
}

impl FsHotfolder {
    /// Watches `dir`.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

fn in_progress(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || name.ends_with('~')
        || [".tmp", ".part", ".crdownload"]
            .iter()
            .any(|s| lower.ends_with(s))
}

impl Hotfolder for FsHotfolder {
    fn scan(&self) -> Result<Vec<HotfolderItem>> {
        let mut items = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !meta.is_file() || in_progress(&name) {
                continue;
            }
            items.push(HotfolderItem {
                path: entry.path(),
                name,
                size: meta.len(),
                modified: meta.modified()?,
            });
        }
        items.sort_by(|a, b| (a.modified, &a.name).cmp(&(b.modified, &b.name)));
        Ok(items)
    }
}
