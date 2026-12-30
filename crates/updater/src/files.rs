use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::feed::{SIGNATURE, SUMS};
use crate::journal::Journal;
use crate::place::Place;
use crate::{Result, Trouble, Version, trust};

/// Where the updater keeps its things: a folder of its own beside the data,
/// and one file with the settings. All of the folder can be thrown away.
#[derive(Debug, Clone)]
pub struct Files {
    pub folder: PathBuf,
    pub settings: PathBuf,
}

/// A release that is downloaded and verified.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Ready {
    pub version: Version,
    pub file: String,
    /// How often it was tried to install it.
    pub tries: u32,
}

/// After this many the person has to do it.
pub(crate) const TRIES: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub on: bool,
    /// Versions that did not work here.
    pub skipped: Vec<Version>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            on: true,
            skipped: Vec::new(),
        }
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// All of it or nothing.
fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("tmp");
    let mut file = File::create(&new)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(new, path)
}

fn gone(done: io::Result<()>) -> io::Result<()> {
    match done {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl Files {
    fn at(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// Where a download grows.
    pub(crate) fn loading(&self) -> PathBuf {
        self.at("load")
    }

    pub(crate) fn ready_folder(&self) -> PathBuf {
        self.at("ready")
    }

    /// The program that is not installed: the old one, kept for going back.
    pub(crate) fn other(&self) -> PathBuf {
        self.at("other")
    }

    pub(crate) fn settings(&self) -> Settings {
        read(&self.settings).unwrap_or_default()
    }

    pub(crate) fn set_settings(&self, settings: &Settings) -> io::Result<()> {
        write(&self.settings, settings)
    }

    pub fn journal(&self) -> Option<Journal> {
        read(&self.at("journal.json"))
    }

    pub(crate) fn set_journal(&self, journal: Option<&Journal>) -> io::Result<()> {
        match journal {
            Some(journal) => write(&self.at("journal.json"), journal),
            None => gone(fs::remove_file(self.at("journal.json"))),
        }
    }

    pub(crate) fn place(&self) -> Option<Place> {
        read(&self.at("place.json"))
    }

    pub(crate) fn set_place(&self, place: &Place) -> io::Result<()> {
        write(&self.at("place.json"), place)
    }

    pub(crate) fn ready(&self) -> Option<Ready> {
        read(&self.ready_folder().join("ready.json"))
    }

    pub(crate) fn set_ready(&self, ready: &Ready) -> io::Result<()> {
        write(&self.ready_folder().join("ready.json"), ready)
    }

    pub(crate) fn drop_ready(&self) -> io::Result<()> {
        // First what makes it count.
        gone(fs::remove_file(self.ready_folder().join("ready.json")))?;
        gone(fs::remove_dir_all(self.ready_folder()))
    }

    /// The file of the release that is ready, once more checked against the
    /// signature: it lay on the disk for a while.
    pub(crate) fn verified(&self, keys: &[String], ready: &Ready) -> Result<PathBuf> {
        let folder = self.ready_folder();
        let sums = fs::read_to_string(folder.join(SUMS))?;
        trust::check(
            keys,
            sums.as_bytes(),
            &fs::read_to_string(folder.join(SIGNATURE))?,
        )?;
        let file = folder.join(&ready.file);
        let wanted = trust::sum_of(&sums, &ready.file);
        if wanted != Some(trust::sum(&file)?) {
            return Err(Trouble::Untrusted(format!("{} is damaged", ready.file)));
        }
        Ok(file)
    }

    /// Somebody opened the app during an update and waits for it.
    pub(crate) fn set_wanted(&self, wanted: bool) -> io::Result<()> {
        if !wanted {
            return gone(fs::remove_file(self.at("wanted")));
        }
        fs::create_dir_all(&self.folder)?;
        fs::write(self.at("wanted"), "")
    }

    pub(crate) fn wanted(&self) -> bool {
        self.at("wanted").exists()
    }

    fn lock_file(&self, name: &str) -> io::Result<File> {
        fs::create_dir_all(&self.folder)?;
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        options.open(self.at(name))
    }

    /// Held by every running app. `None` while the program is replaced.
    pub(crate) fn running(&self) -> io::Result<Option<File>> {
        let file = self.lock_file("running.lock")?;
        match file.try_lock_shared() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// Held while the program is replaced: no app runs then. `None` if one
    /// still does after `patience`.
    pub(crate) fn replacing(&self, patience: Duration) -> io::Result<Option<File>> {
        self.exclusive("running.lock", patience)
    }

    /// Held by the one helper there is.
    pub(crate) fn helping(&self) -> io::Result<Option<File>> {
        self.exclusive("helper.lock", Duration::ZERO)
    }

    fn exclusive(&self, name: &str, patience: Duration) -> io::Result<Option<File>> {
        let file = self.lock_file(name)?;
        let from = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::Error(e)) => return Err(e),
                Err(TryLockError::WouldBlock) if from.elapsed() >= patience => return Ok(None),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}
