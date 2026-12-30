//! Backup into one file and back.
//!
//! A backup is a ZIP of the workspace folder. Everything private in it is
//! sealed, so it is as safe as the folder itself, and as useless without the
//! workspace key or the recovery key.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use uuid::Uuid;
use vault::Sha256;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{Error, Result};
use crate::keys::{KeyStore, MasterKey};
use crate::workspace::{HEADER, LOCK, MAX_FILE, Workspace};
use crate::zugferd::ZugferdPort;

/// Where the copies from before an update are, inside the workspace folder:
/// always writable, and never part of a backup.
const BEFORE_UPDATE: &str = "vor-update";
/// How many of them stay.
const COPIES: usize = 3;
/// This version of easy-bizz, as the state names it.
pub(crate) const APP: &str = env!("CARGO_PKG_VERSION");

/// A folder that is removed again unless it was moved into place.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn zip_error(e: ZipError) -> Error {
    match e {
        ZipError::Io(e) if e.kind() != io::ErrorKind::UnexpectedEof => Error::Io(e),
        e => Error::Damaged(format!("backup: {e}")),
    }
}

/// `path` with `suffix` after its whole name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    path.with_file_name(name)
}

/// The files of a workspace folder, relative, the header first.
fn files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut found = vec![PathBuf::from(HEADER)];
    let mut dirs = vec![PathBuf::new()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(root.join(&dir))? {
            let entry = entry?;
            let path = dir.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if path != Path::new(BEFORE_UPDATE) {
                    dirs.push(path);
                }
            } else if kind.is_file()
                && path != Path::new(LOCK)
                && path != Path::new(HEADER)
                && path.extension().is_none_or(|e| e != "tmp")
            {
                found.push(path);
            }
        }
    }
    Ok(found)
}

/// The name in the ZIP: with `/` on every system.
fn entry_name(path: &Path) -> String {
    let parts: Vec<_> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    parts.join("/")
}

fn open_backup(path: &Path) -> Result<ZipArchive<BufReader<File>>> {
    ZipArchive::new(BufReader::new(File::open(path)?))
        .map_err(|_| Error::Refused("Die Datei ist keine Sicherung oder unvollständig.".into()))
}

/// Writes the workspace folder `dir` into the file `path` and reads it back.
fn write_backup(dir: &Path, path: &Path) -> Result<()> {
    let files = files(dir)?;
    let mut zip = ZipWriter::new(BufWriter::new(File::create(path)?));
    for name in &files {
        let mut file = File::open(dir.join(name))?;
        // Sealed data does not compress.
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(file.metadata()?.len() >= u64::from(u32::MAX));
        zip.start_file(entry_name(name), options)
            .map_err(zip_error)?;
        io::copy(&mut file, &mut zip)?;
    }
    zip.finish()
        .map_err(zip_error)?
        .into_inner()
        .map_err(io::IntoInnerError::into_error)?
        .sync_all()?;

    let mut zip = open_backup(path)?;
    if zip.len() != files.len() {
        return Err(Error::Damaged("backup: files are missing".into()));
    }
    for i in 0..zip.len() {
        // Reading to the end checks the CRC.
        let mut entry = zip.by_index(i).map_err(zip_error)?;
        io::copy(&mut entry, &mut io::sink())?;
    }
    Ok(())
}

/// Before this version changes anything in a folder another one wrote: a copy
/// of all of it, in the form of a backup. Without one the folder stays as it
/// is, and the older version can still open it.
pub(crate) fn copy_before_update(dir: &Path) -> Result<()> {
    let copies = dir.join(BEFORE_UPDATE);
    let now = Utc::now().format("%Y%m%d-%H%M%S");
    let copy = copies.join(format!("{now}-vor-{APP}.zip"));
    let tmp = beside(&copy, ".tmp");
    let copied = fs::create_dir_all(&copies)
        .map_err(Error::from)
        .and_then(|()| write_backup(dir, &tmp))
        .and_then(|()| Ok(fs::rename(&tmp, &copy)?));
    if let Err(e) = copied {
        let _ = fs::remove_file(&tmp);
        return Err(Error::NoCopy(Box::new(e)));
    }
    // The names sort by time. An old copy that stays is no reason to stop.
    let mut old: Vec<PathBuf> = fs::read_dir(&copies)?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "zip"))
        .collect();
    old.sort();
    for path in old.iter().rev().skip(COPIES) {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

impl Workspace {
    /// Checks that the data is whole: the log's hash chain, every original
    /// against its fingerprint, and the logo.
    pub fn verify(&self) -> Result<()> {
        let vault = self.vault();
        vault.verify_log()?;
        self.logo()?;
        for d in vault.documents() {
            if Sha256::of(&vault.original(d.guid)?) != d.sha256 {
                return Err(Error::Damaged(format!("document {}", d.guid)));
            }
        }
        Ok(())
    }

    /// Writes everything into one file. It is read back before it takes its
    /// name, so an older backup at `path` is only replaced by a good one.
    ///
    /// Opening it on another computer needs the [recovery
    /// key](Workspace::recovery_key), which is not in it.
    pub fn backup(&mut self, path: &Path) -> Result<()> {
        let now = Utc::now();
        self.verify()?;
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        fs::create_dir_all(parent)?;
        if fs::canonicalize(parent)?.starts_with(fs::canonicalize(&self.dir)?) {
            return Err(Error::Refused(
                "Die Sicherung darf nicht im Datenordner selbst liegen.".into(),
            ));
        }
        let tmp = beside(path, ".tmp");
        let written = write_backup(&self.dir, &tmp);
        if let Err(e) = written.and_then(|()| Ok(fs::rename(&tmp, path)?)) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        // Only now: a backup that failed must not count as one.
        self.desk.backed_up = Some(now);
        self.save()
    }

    /// When the last backup was made.
    #[must_use]
    pub fn last_backup(&self) -> Option<DateTime<Utc>> {
        self.desk.backed_up
    }

    /// Since when there is a document that is in no backup; `None` if every
    /// one is.
    #[must_use]
    pub fn unsaved_since(&self) -> Option<DateTime<Utc>> {
        let arrived = self.vault().documents().map(|d| d.provenance.received_at);
        arrived
            .filter(|at| self.desk.backed_up.is_none_or(|b| b < *at))
            .min()
    }

    /// Restores a backup into `dir`, which must be new or empty, and opens
    /// it. The result is checked before it appears there.
    ///
    /// The key comes from `recovery_key` if given, else from `keys`
    /// ([`Error::KeyMissing`]: ask for the recovery key), and is kept in
    /// `keys`.
    pub fn restore(
        backup: &Path,
        dir: &Path,
        keys: &dyn KeyStore,
        recovery_key: Option<&str>,
        zugferd: Arc<dyn ZugferdPort>,
    ) -> Result<Self> {
        let mut ws = Self::unpack(backup, dir, keys, recovery_key, zugferd)?;
        // What came out of a backup is in one.
        ws.desk.backed_up = Some(Utc::now());
        ws.save()?;
        Ok(ws)
    }

    /// Brings the data in `dir` back as it was before the version `app`
    /// opened it, from the copy that version made. What is there now stays in
    /// a folder beside it; its path is returned.
    pub fn undo_update(
        dir: &Path,
        app: &str,
        keys: &dyn KeyStore,
        zugferd: Arc<dyn ZugferdPort>,
    ) -> Result<PathBuf> {
        let ending = format!("-vor-{app}.zip");
        let copy = fs::read_dir(dir.join(BEFORE_UPDATE))?
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.to_string_lossy().ends_with(&ending))
            // The names sort by time.
            .max()
            .ok_or_else(|| Error::NotFound(dir.join(BEFORE_UPDATE)))?;
        let now = Utc::now().format("%Y%m%d-%H%M%S");
        let new = beside(dir, &format!(".zurueck-{now}"));
        let aside = beside(dir, &format!("-nach-{app}-{now}"));
        // Closed again: an open folder cannot be moved on Windows.
        drop(Self::unpack(&copy, &new, keys, None, zugferd)?);
        fs::rename(dir, &aside)?;
        if let Err(e) = fs::rename(&new, dir) {
            fs::rename(&aside, dir)?;
            return Err(e.into());
        }
        // They belong to the data that goes on.
        let _ = fs::rename(aside.join(BEFORE_UPDATE), dir.join(BEFORE_UPDATE));
        Ok(aside)
    }

    fn unpack(
        backup: &Path,
        dir: &Path,
        keys: &dyn KeyStore,
        recovery_key: Option<&str>,
        zugferd: Arc<dyn ZugferdPort>,
    ) -> Result<Self> {
        match fs::read_dir(dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return Err(Error::Exists(dir.into()));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut zip = open_backup(backup)?;
        let header = {
            let entry = zip.by_name(HEADER).map_err(|_| {
                Error::Refused("Die Datei ist keine Sicherung von easy-bizz.".into())
            })?;
            let mut bytes = Vec::new();
            entry.take(MAX_FILE).read_to_end(&mut bytes)?;
            Self::parse_header(&bytes)?
        };
        let name = header.id.to_string();
        let key = match recovery_key {
            Some(text) => MasterKey::from_recovery(text)?,
            None => keys.load(&name)?.ok_or(Error::KeyMissing)?,
        };
        header.state_key(&key)?;

        // Beside the target, so that moving it there is one step.
        let dir = std::path::absolute(dir)?;
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = TempDir(beside(&dir, &format!(".restore-{}", Uuid::new_v4())));
        fs::create_dir(&tmp.0)?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(zip_error)?;
            let name = PathBuf::from(entry.name().map_err(zip_error)?.as_ref());
            // Never outside the folder, whatever the file says.
            if !entry.is_file() || !name.components().all(|c| matches!(c, Component::Normal(_))) {
                return Err(Error::Damaged("backup: unexpected entry".into()));
            }
            let to = tmp.0.join(name);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create_new(&to)?;
            io::copy(&mut entry, &mut out).map_err(|e| Error::Damaged(format!("backup: {e}")))?;
            out.sync_all()?;
        }
        Self::open_header(&tmp.0, &header, key.clone(), zugferd.clone(), false)?.verify()?;

        // An empty target folder is in the way on Windows.
        if dir.exists() {
            fs::remove_dir(&dir)?;
        }
        fs::rename(&tmp.0, &dir)?;
        let ws = Self::open_header(&dir, &header, key.clone(), zugferd, false)?;
        keys.save(&name, &key)?;
        Ok(ws)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::FixedKeyStore;
    use crate::state::State;
    use crate::view::Filter;
    use crate::zugferd::BundledZugferd;

    const PDF: &[u8] = b"%PDF-1.4\nsynthetic\n%%EOF\n";

    fn keys() -> FixedKeyStore {
        FixedKeyStore::new([7; 32])
    }

    fn copies(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(dir.join("vor-update")) else {
            return Vec::new();
        };
        let mut all: Vec<_> = entries.map(|e| e.unwrap().path()).collect();
        all.sort();
        all
    }

    /// Writes the state as 0.1.1 did, without the version.
    fn as_before(dir: &Path) {
        let ws = Workspace::open(dir, &keys()).unwrap();
        let state = ws.state.load().unwrap();
        ws.state.save(&State { app: None, ..state }).unwrap();
    }

    #[test]
    fn an_update_keeps_a_copy_of_everything_first() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("daten");
        let mut ws = Workspace::create(&dir, &keys()).unwrap();
        ws.import_bytes("a.pdf", PDF.to_vec()).unwrap();
        drop(ws);
        // The version that made it needs none.
        drop(Workspace::open(&dir, &keys()).unwrap());
        assert!(copies(&dir).is_empty());

        as_before(&dir);
        let log = fs::read(dir.join("state.bin")).unwrap();
        let mut ws = Workspace::open(&dir, &keys()).unwrap();
        let kept = copies(&dir);
        assert_eq!(kept.len(), 1);
        ws.import_bytes("b.pdf", [PDF, b"b"].concat()).unwrap();
        // A backup by hand holds none of them.
        let by_hand = home.path().join("sicherung.zip");
        ws.backup(&by_hand).unwrap();
        let names = fs::read(&by_hand).unwrap();
        assert!(!names.windows(10).any(|w| w == b"vor-update"));
        drop(ws);
        drop(Workspace::open(&dir, &keys()).unwrap());
        assert_eq!(copies(&dir), kept);

        // It opens like any backup and has what was there before the update.
        let back = home.path().join("zurueck");
        let zugferd = Arc::new(BundledZugferd);
        let ws = Workspace::restore(&kept[0], &back, &keys(), None, zugferd).unwrap();
        assert_eq!(ws.invoices(&Filter::default()).len(), 1);
        assert!(copies(&back).is_empty());
        drop(ws);
        let bytes = fs::read(&kept[0]).unwrap();
        assert!(bytes.windows(log.len()).any(|w| w == log));
    }

    #[test]
    fn without_a_copy_nothing_changes() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("daten");
        drop(Workspace::create(&dir, &keys()).unwrap());
        as_before(&dir);
        let before = fs::read(dir.join("state.bin")).unwrap();
        // Something is in the way of the folder.
        fs::write(dir.join("vor-update"), b"").unwrap();
        let Err(Error::NoCopy(_)) = Workspace::open(&dir, &keys()) else {
            panic!("it must not open");
        };
        assert_eq!(fs::read(dir.join("state.bin")).unwrap(), before);
        fs::remove_file(dir.join("vor-update")).unwrap();
        assert!(Workspace::open(&dir, &keys()).is_ok());
        assert_eq!(copies(&dir).len(), 1);
    }

    #[test]
    fn an_update_can_be_undone() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("daten");
        let mut ws = Workspace::create(&dir, &keys()).unwrap();
        ws.import_bytes("a.pdf", PDF.to_vec()).unwrap();
        drop(ws);
        let zugferd = || Arc::new(BundledZugferd);
        // Without a copy nothing moves.
        assert!(Workspace::undo_update(&dir, APP, &keys(), zugferd()).is_err());

        as_before(&dir);
        let mut ws = Workspace::open(&dir, &keys()).unwrap();
        ws.import_bytes("b.pdf", [PDF, b"b"].concat()).unwrap();
        drop(ws);
        fs::write(dir.join("state.bin"), b"what no version reads").unwrap();
        assert!(Workspace::open(&dir, &keys()).is_err());

        assert!(Workspace::undo_update(&dir, "9.9.9", &keys(), zugferd()).is_err());
        let aside = Workspace::undo_update(&dir, APP, &keys(), zugferd()).unwrap();
        let ws = Workspace::open(&dir, &keys()).unwrap();
        assert_eq!(ws.invoices(&Filter::default()).len(), 1);
        // It is no backup of the person's, and nothing is thrown away.
        assert_eq!(ws.last_backup(), None);
        assert_eq!(copies(&dir).len(), 1);
        assert!(aside.join("state.bin").exists());
    }
}
