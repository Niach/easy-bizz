//! easy-bizz updates itself.
//!
//! - [`feed`]: which releases there are, and the files of one. It asks the
//!   release page and nothing else, and says nothing about the computer.
//! - [`trust`]: a file counts only if a release key signed its checksum.
//! - [`Updater`]: the app's side. It keeps a verified release ready.
//! - [`Helper`]: the old program, started once more when the app is closed. It
//!   installs the release, tries it, and goes back if it does not work.
//! - [`place`]: how the program lies on this computer, and how it is replaced.
//!
//! What was going on is in one file, the [`journal::Journal`]: whatever stops the
//! computer in between, the next start knows how to go on.

mod app;
pub mod feed;
mod files;
mod helper;
pub mod journal;
pub mod place;
mod run;
pub mod trust;
mod version;

pub use app::{Found, StartUp, Status, Updater};
pub use files::Files;
pub use helper::{HELP, Helper, Mode, PROBE, Patience, Program, STARTED};
pub use journal::{News, Why};
pub use place::Place;
pub use version::Version;

/// Why there is no update now. Nothing of it touches the installed program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// The release page does not answer.
    Offline(String),
    /// A file is not what was released: not signed by us, or damaged.
    Untrusted(String),
    /// Writing to this computer's disk.
    Disk(String),
}

impl From<std::io::Error> for Trouble {
    fn from(e: std::io::Error) -> Self {
        Trouble::Disk(e.to_string())
    }
}

pub type Result<T, E = Trouble> = std::result::Result<T, E>;
