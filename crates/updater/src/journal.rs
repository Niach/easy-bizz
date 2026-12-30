//! What is going on with an update, across programs and restarts.

use serde::{Deserialize, Serialize};

use crate::Version;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// The program is being replaced.
    Replacing,
    /// The new one is in place. The old one is kept until the new one showed
    /// its window.
    Trying,
    /// The new one works.
    Done,
    /// The old one is back, or never left.
    Back(Why),
}

/// Why an update did not stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    /// It could not be put in place. It is tried again.
    Install,
    /// There was no room for the copy of the data. It is tried again.
    Room,
    /// The new version does not start.
    Start,
    /// The new version cannot open the data.
    Data,
}

impl Why {
    /// The version is at fault: it is not offered again.
    pub fn for_good(self) -> bool {
        matches!(self, Why::Start | Why::Data)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub from: Version,
    pub to: Version,
    pub phase: Phase,
}

/// What the person should hear, once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    Updated(Version),
    /// This version did not stay.
    Failed(Version, Why),
}
