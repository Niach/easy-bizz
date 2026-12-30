use std::fs::{self, File};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use crate::feed::{Feed, SIGNATURE, SUMS};
use crate::files::{Files, Ready, TRIES};
use crate::helper::{HELP, Mode};
use crate::journal::{News, Phase};
use crate::place::Place;
use crate::run::spawn;
use crate::{Result, Trouble, Version, trust};

/// The app's side: looks for a new version and keeps it ready.
pub struct Updater {
    files: Files,
    place: Place,
    own: Version,
    feed: Feed,
    keys: Vec<String>,
    /// Held during a look, so there is one at a time.
    looking: Mutex<()>,
}

/// What a look found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// This is the newest version.
    Nothing,
    /// It is downloaded and verified.
    Ready(Version),
    /// There is one, and the person has to install it.
    ByHand(Version),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub own: Version,
    /// It looks and installs by itself.
    pub on: bool,
    /// What is ready to install.
    pub ready: Option<Version>,
}

/// What a start of the app does.
pub enum StartUp {
    /// It opens its window. The lock says so as long as it is held.
    Open(Option<File>),
    /// It ends: the helper installs an update, or is about to, and opens the
    /// app then.
    Leave,
}

impl Updater {
    pub fn new(files: Files, place: Place, own: Version, feed: Feed, keys: Vec<String>) -> Self {
        Updater {
            files,
            place,
            own,
            feed,
            keys,
            looking: Mutex::new(()),
        }
    }

    pub fn status(&self) -> Status {
        Status {
            own: self.own,
            on: self.files.settings().on,
            ready: self.ready().map(|r| r.version),
        }
    }

    pub fn set_on(&self, on: bool) -> Result<()> {
        let mut settings = self.files.settings();
        settings.on = on;
        Ok(self.files.set_settings(&settings)?)
    }

    fn ready(&self) -> Option<Ready> {
        let skipped = self.files.settings().skipped;
        self.files.ready().filter(|r| {
            // Only ever forward.
            r.version > self.own
                && !skipped.contains(&r.version)
                && self.place.file(r.version).as_ref() == Some(&r.file)
        })
    }

    /// Looks for a newer version and downloads it. It may take minutes.
    pub fn look(&self) -> Result<Found> {
        let _one = self.looking.lock().unwrap_or_else(PoisonError::into_inner);
        let skipped = self.files.settings().skipped;
        let mut newer = self.feed.newer(self.own)?;
        newer.retain(|r| !skipped.contains(&r.version) && r.has(SUMS));
        let ready = self.ready();
        if ready.is_none()
            || !newer
                .iter()
                .any(|r| Some(r.version) == ready.as_ref().map(|r| r.version))
        {
            // Of an older version, or taken back by us.
            self.files.drop_ready()?;
        }
        if self.place == Place::ByHand {
            return Ok(newer
                .first()
                .map_or(Found::Nothing, |r| Found::ByHand(r.version)));
        }
        // The newest that is signed with a key this version knows. After a
        // change of the key that may be one on the way there.
        let mut trouble = None;
        for release in newer {
            let Some(name) = self.place.file(release.version).filter(|n| release.has(n)) else {
                continue;
            };
            if let Some(ready) = ready.as_ref().filter(|r| r.version == release.version) {
                if self.files.verified(&self.keys, ready).is_ok() {
                    return Ok(if ready.tries < TRIES {
                        Found::Ready(ready.version)
                    } else {
                        Found::ByHand(ready.version)
                    });
                }
                self.files.drop_ready()?;
            }
            match self.fetch(&release, &name) {
                Ok(()) => return Ok(Found::Ready(release.version)),
                Err(e @ Trouble::Untrusted(_)) => trouble = trouble.or(Some(e)),
                Err(e) => return Err(e),
            }
        }
        trouble.map_or(Ok(Found::Nothing), Err)
    }

    fn fetch(&self, release: &crate::feed::Release, name: &str) -> Result<()> {
        // Before anything large is fetched.
        let sums = self.feed.read(release, SUMS)?;
        let signature = self.feed.read(release, SIGNATURE)?;
        trust::check(&self.keys, sums.as_bytes(), &signature)?;
        let wanted = trust::sum_of(&sums, name)
            .ok_or_else(|| Trouble::Untrusted(format!("no checksum of {name}")))?;

        let folder = self.files.loading();
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let done = (|| {
            let sum = self.feed.download(release, name, &folder.join(name))?;
            if sum != wanted {
                return Err(Trouble::Untrusted(format!("{name} is damaged")));
            }
            fs::write(folder.join(SUMS), &sums)?;
            fs::write(folder.join(SIGNATURE), &signature)?;
            self.files.drop_ready()?;
            fs::rename(&folder, self.files.ready_folder())?;
            Ok(self.files.set_ready(&Ready {
                version: release.version,
                file: name.into(),
                tries: 0,
            })?)
        })();
        if done.is_err() {
            let _ = fs::remove_dir_all(&folder);
        }
        done
    }

    /// The new version showed its window and answered: it stays.
    pub fn confirm(&self) {
        if let Some(mut journal) = self.files.journal()
            && journal.to == self.own
            && matches!(journal.phase, Phase::Trying | Phase::Replacing)
        {
            journal.phase = Phase::Done;
            if let Err(e) = self.files.set_journal(Some(&journal)) {
                eprintln!("update: {e}");
            }
        }
    }

    /// How the last update went, once.
    pub fn news(&self) -> Option<News> {
        let journal = self.files.journal()?;
        let news = match journal.phase {
            Phase::Done => News::Updated(journal.to),
            Phase::Back(why) => News::Failed(journal.to, why),
            Phase::Trying | Phase::Replacing => return None,
        };
        let _ = self.files.set_journal(None);
        Some(news)
    }

    /// Starts the helper. It waits until this program has ended.
    pub fn hand_over(&self, mode: Mode) -> Result<()> {
        let other = self.files.other();
        let helper = if mode == Mode::First {
            self.place.kept(&other)
        } else {
            self.ready()
                .ok_or_else(|| Trouble::Disk("no update is ready".into()))?;
            self.place.keep(&other)?
        };
        let helper = helper.ok_or_else(|| Trouble::Disk("no program to update with".into()))?;
        self.files.set_place(&self.place)?;
        let mut command = Command::new(helper);
        spawn(command.arg(HELP).arg(mode.word()))?;
        Ok(())
    }

    /// When the window closes: installs what is ready, if it may.
    pub fn at_close(&self) {
        let ready = self.ready().is_some_and(|r| r.tries < TRIES);
        if ready
            && self.files.settings().on
            && let Err(e) = self.hand_over(Mode::Quiet)
        {
            eprintln!("update: {e:?}");
        }
    }

    /// Before the window opens. `started`: by the helper, so this is no moment
    /// for the next update.
    pub fn at_start(&self, started: bool) -> StartUp {
        let running = match self.files.running() {
            Ok(Some(running)) => running,
            Ok(None) => {
                // The helper is at work, and opens the app after it. It may
                // have ended just now.
                let _ = self.files.set_wanted(true);
                match self.files.running() {
                    Ok(None) => return StartUp::Leave,
                    Ok(Some(running)) => running,
                    Err(_) => return StartUp::Open(None),
                }
            }
            // A folder one cannot write to is no reason not to work.
            Err(e) => {
                eprintln!("update: {e}");
                return StartUp::Open(None);
            }
        };
        let _ = self.files.set_wanted(false);
        let journal = self.files.journal();
        let trying = journal.is_some_and(|j| {
            matches!(j.phase, Phase::Trying | Phase::Replacing) && j.to == self.own
        });
        if started {
            return StartUp::Open(Some(running));
        }
        if trying {
            // Another window beside one that is being watched.
            let watched = !matches!(self.files.helping(), Ok(Some(_)));
            if watched || self.hand_over(Mode::First).is_err() {
                return StartUp::Open(Some(running));
            }
            return StartUp::Leave;
        }
        if journal.is_some_and(|j| matches!(j.phase, Phase::Trying | Phase::Replacing)) {
            // It was stopped before anything changed, or somebody installed
            // another version by hand.
            let _ = self.files.set_journal(None);
        }
        let install = self.files.settings().on && self.ready().is_some_and(|r| r.tries < TRIES);
        if install && self.hand_over(Mode::Show).is_ok() {
            return StartUp::Leave;
        }
        StartUp::Open(Some(running))
    }

    /// Throws away what the last update left, once the new version works.
    pub fn tidy(&self) {
        let trying = self
            .files
            .journal()
            .is_some_and(|j| matches!(j.phase, Phase::Trying | Phase::Replacing));
        if !trying && matches!(self.files.helping(), Ok(Some(_))) {
            let _ = fs::remove_dir_all(self.files.other());
            let _ = fs::remove_dir_all(self.files.loading());
        }
    }
}
