//! Reading accounts at a bank over FinTS: balance and transactions, with the
//! bank's TAN dialogue.
//!
//! A [`Visit`] is one conversation with the bank. It goes on until the bank
//! wants something of a person ([`Step`]) and waits, without a thread and
//! without a clock of its own.
//!
//! Nothing here can move money: every message is taken apart before it
//! leaves, and one that does more than read is held back (`guard.rs`).
//!
//! A refused PIN is never sent twice by itself: see [`Error::may_repeat`].

#![warn(missing_docs)]

mod banks;
mod error;
mod guard;
mod line;
mod visit;

pub use banks::{Bank, all, bank, search};
pub use error::Error;
pub use line::{Https, Line, NoAnswer};
pub use visit::{Access, Account, Challenge, Picture, Proof, Step, Visit};
