use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use crate::files::Files;
use crate::journal::{Journal, Phase, Why};
use crate::place::Place;
use crate::run::{run, spawn, stop};
use crate::{Trouble, Version};

/// The argument that makes the program the helper; the [`Mode`] follows.
pub const HELP: &str = "update";
/// The argument of the app when the helper opens it.
pub const STARTED: &str = "started";
/// The argument that asks the program, without a window, whether it works:
/// see [`Program`].
pub const PROBE: &str = "update-probe";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The person closed the app: nothing shows, and nothing opens.
    Quiet,
    /// The person waits for the app.
    Show,
    /// The first start of an installed version.
    First,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Quiet => "quiet",
            Mode::Show => "show",
            Mode::First => "first",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        [Mode::Quiet, Mode::Show, Mode::First]
            .into_iter()
            .find(|m| m.word() == word)
    }
}

/// The questions to a program ([`PROBE`]), and its answers as an exit code.
pub struct Program;

impl Program {
    /// Is it this version? The version follows.
    pub const VERSION: &str = "version";
    /// Does it open the data?
    pub const DATA: &str = "data";
    /// Brings the data back as it was before the version that follows.
    pub const RESTORE: &str = "restore";

    pub const YES: u8 = 0;
    /// Not with this version.
    pub const NO: u8 = 20;
    /// Nothing the version could help: the key or the drive is missing.
    pub const UNKNOWN: u8 = 21;
    /// There is no room for the copy before the update.
    pub const NO_ROOM: u8 = 22;
}

/// How long everything may take.
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    /// The app that was closed, to end.
    pub leave: Duration,
    /// The new program to answer at all: a virus scanner reads it first.
    pub answer: Duration,
    /// To copy and open the data.
    pub data: Duration,
    /// To show the window.
    pub window: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Patience {
            leave: Duration::from_secs(60),
            answer: Duration::from_secs(120),
            data: Duration::from_secs(1800),
            window: Duration::from_secs(180),
        }
    }
}

/// Installs what is ready while the app is closed.
pub struct Helper {
    files: Files,
    place: Place,
    own: Version,
    keys: Vec<String>,
    patience: Patience,
}

impl Helper {
    /// `own` is the version of this program. `None` if no app asked for it.
    pub fn new(files: Files, own: Version, keys: Vec<String>) -> Option<Self> {
        let place = files.place()?;
        Some(Helper {
            files,
            place,
            own,
            keys,
            patience: Patience::default(),
        })
    }

    pub fn with_patience(mut self, patience: Patience) -> Self {
        self.patience = patience;
        self
    }

    /// Somebody opened the app and waits.
    pub fn wanted(&self) -> bool {
        self.files.wanted()
    }

    /// Does all of it. When it returns, the app is open again if somebody
    /// waits for it.
    pub fn run(&self, mode: Mode) {
        let one = match self.files.helping() {
            Ok(Some(one)) => one,
            // Another one is at it, and opens the app.
            _ => {
                let _ = self.files.set_wanted(mode != Mode::Quiet);
                return;
            }
        };
        let show = match mode {
            Mode::First => true,
            _ => {
                let Ok(Some(alone)) = self.files.replacing(self.patience.leave) else {
                    // It was opened again, and stays as it is.
                    return;
                };
                self.install();
                let wanted = self.wanted();
                let _ = self.files.set_wanted(false);
                drop(alone);
                mode == Mode::Show || wanted
            }
        };
        if show {
            self.open();
        }
        drop(one);
        // Opened in this very moment.
        if !show && self.wanted() {
            let _ = self.files.set_wanted(false);
            let _ = self.start();
        }
    }

    fn note(&self, to: Version, phase: Phase) {
        let journal = Journal {
            from: self.own,
            to,
            phase,
        };
        if let Err(e) = self.files.set_journal(Some(&journal)) {
            eprintln!("update: {e}");
        }
    }

    /// No app runs, and none starts.
    fn install(&self) {
        let Some(mut ready) = self.files.ready() else {
            return;
        };
        if ready.version <= self.own || self.place.file(ready.version).as_ref() != Some(&ready.file)
        {
            let _ = self.files.drop_ready();
            return;
        }
        let file = match self.files.verified(&self.keys, &ready) {
            Ok(file) => file,
            Err(e) => {
                // The app fetches it again.
                eprintln!("update: {e:?}");
                let _ = self.files.drop_ready();
                return;
            }
        };
        let to = ready.version;
        ready.tries += 1;
        if self.files.set_ready(&ready).is_err() {
            return;
        }
        self.note(to, Phase::Replacing);
        if let Err(e) = self.place.replace(&file, &self.files.other()) {
            eprintln!("update: {e:?}");
            self.note(to, Phase::Back(Why::Install));
            return;
        }
        self.note(to, Phase::Trying);
        match self.works(to) {
            Ok(()) => {
                let _ = self.files.drop_ready();
            }
            Err(why) => self.back(to, why),
        }
    }

    fn ask(&self, words: &[&str], most: Duration) -> Option<u8> {
        let mut program = Command::new(self.place.program()?);
        match run(program.arg(PROBE).args(words), most) {
            Ok(ended) => u8::try_from(ended?.code()?).ok(),
            Err(e) => {
                eprintln!("update: {e}");
                None
            }
        }
    }

    /// Whether the new version starts and opens the data, which it copies
    /// before.
    fn works(&self, to: Version) -> Result<(), Why> {
        let version = [Program::VERSION, &to.to_string()];
        if self.ask(&version, self.patience.answer) != Some(Program::YES) {
            return Err(Why::Start);
        }
        match self.ask(&[Program::DATA], self.patience.data) {
            Some(Program::YES | Program::UNKNOWN) => Ok(()),
            Some(Program::NO_ROOM) => Err(Why::Room),
            _ => Err(Why::Data),
        }
    }

    /// The old version again, with the data it can open.
    fn back(&self, to: Version, why: Why) {
        if let Err(e) = self.place.back(&self.files.other(), Some(self.own)) {
            // Then the new one stays, and the next start tries once more.
            eprintln!("update: {e:?}");
            return;
        }
        if self.ask(&[Program::DATA], self.patience.data) == Some(Program::NO) {
            let restore = [Program::RESTORE, &to.to_string()];
            self.ask(&restore, self.patience.data);
        }
        if why.for_good() {
            let mut settings = self.files.settings();
            settings.skipped.push(to);
            let _ = self.files.set_settings(&settings);
            let _ = self.files.drop_ready();
        }
        self.note(to, Phase::Back(why));
    }

    fn start(&self) -> Result<Child, Trouble> {
        let program: PathBuf = self
            .place
            .program()
            .ok_or_else(|| Trouble::Disk("no program".into()))?;
        Ok(spawn(Command::new(program).arg(STARTED))?)
    }

    /// Opens the app. A new version is watched until it showed its window.
    fn open(&self) {
        let trying = |j: &Journal| j.phase == Phase::Trying || j.phase == Phase::Replacing;
        let Some(to) = self.files.journal().filter(trying).map(|j| j.to) else {
            let _ = self.start();
            return;
        };
        let from = Instant::now();
        let failed = match self.start() {
            Err(e) => {
                eprintln!("update: {e:?}");
                true
            }
            Ok(mut app) => loop {
                // It says so itself.
                if !self.files.journal().is_some_and(|j| trying(&j)) {
                    return;
                }
                match app.try_wait() {
                    // The person closed it.
                    Ok(Some(status)) if status.success() => return,
                    Ok(Some(_)) => break true,
                    _ if from.elapsed() >= self.patience.window => {
                        stop(&mut app);
                        break true;
                    }
                    _ => std::thread::sleep(Duration::from_millis(100)),
                }
            },
        };
        if failed && let Ok(Some(alone)) = self.files.replacing(self.patience.leave) {
            self.back(to, Why::Start);
            drop(alone);
            let _ = self.start();
        }
    }
}
