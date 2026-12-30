//! Reading the accounts straight from the bank, over FinTS and read only.
//!
//! The owner signs in and says which accounts. A [`BankVisit`] is one
//! conversation with the bank; it knows nothing of the workspace, which is
//! free while the bank or the owner takes time.
//!
//! What the bank refused is not tried again by itself: a wrong PIN a few
//! times locks the access. That holds after a restart too, and if the app
//! ended in the middle of a visit.

use std::sync::Arc;

use bank::Statement;
use chrono::{DateTime, Days, Local, NaiveDate, TimeDelta, Utc};
use fints::{Access, Error as Fault, Step, Visit};
pub use fints::{
    Account as OfferedAccount, Bank as OnlineBank, Challenge, Https, Line, NoAnswer, Picture,
    Proof, all as all_banks, search as search_banks,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{Error, FieldProblem, Result};
use crate::payments::{Bank, StatementImport};
use crate::workspace::Workspace;

/// Banks give the last 90 days without another approval.
const FIRST_DAYS: u64 = 89;
/// So far back again: a bank enters some payments late.
const OVERLAP: u64 = 10;
/// How long to leave a bank alone that did not answer.
const PAUSE: TimeDelta = TimeDelta::hours(1);

/// The id of a [`Login`].
pub type LoginId = Uuid;

/// One access to online banking, as it is kept. The PIN lies in the vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Kept {
    id: LoginId,
    bank: String,
    user: String,
    pub(crate) accounts: Vec<String>,
    /// What makes this computer known to the bank.
    memory: Option<String>,
    daily: bool,
    fetched: Option<DateTime<Utc>>,
    tried: Option<DateTime<Utc>>,
    problem: Option<BankProblem>,
    /// A visit is under way, or the app ended in the middle of one.
    visiting: bool,
}

/// Why nothing came from the bank.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BankProblem {
    /// User name or PIN are wrong. Only a PIN the owner enters is tried.
    Pin,
    /// The bank locked the access.
    Locked,
    /// The bank wants the owner to approve.
    Approval,
    /// The TAN was wrong, or the owner declined.
    Declined,
    /// The approval came too late.
    Expired,
    /// Later it may work, and is tried again by itself.
    Unreachable,
    /// The server is not the bank's.
    Untrusted,
    /// The bank does not know easy-bizz.
    Unregistered,
    /// No way to read accounts there.
    NotOffered,
    /// The bank said no, in its own words.
    Refused(String),
    /// Its answer cannot be read.
    Unreadable,
}

impl From<Fault> for BankProblem {
    fn from(e: Fault) -> Self {
        match e {
            Fault::PinRefused => Self::Pin,
            Fault::Locked => Self::Locked,
            Fault::TanRefused => Self::Declined,
            Fault::Expired | Fault::OutOfTurn => Self::Expired,
            Fault::Unreachable => Self::Unreachable,
            Fault::Untrusted => Self::Untrusted,
            Fault::Unregistered => Self::Unregistered,
            Fault::NotOffered => Self::NotOffered,
            Fault::Refused(words) => Self::Refused(words),
            Fault::Unreadable => Self::Unreadable,
        }
    }
}

/// An access to online banking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    /// Its id.
    pub id: LoginId,
    /// The bank's name.
    pub bank: String,
    /// The user name there.
    pub user: String,
    /// The accounts that are read, by IBAN.
    pub accounts: Vec<String>,
    /// Read once a day while the app is open.
    pub daily: bool,
    /// When it worked last.
    pub fetched: Option<DateTime<Utc>>,
    /// Why it did not, the last time.
    pub problem: Option<BankProblem>,
}

/// Where a [`BankVisit`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BankStep {
    /// The bank wants the name of the device that makes the TAN.
    Device,
    /// The owner has to approve.
    Approve(Challenge),
    /// Signed in for the first time: which of these belong here?
    Choose(Vec<OfferedAccount>),
    /// It is all there: [`Workspace::bank_visited`].
    Done,
}

/// One conversation with a bank. It has the PIN in it and is never stored.
pub struct BankVisit {
    login: Option<LoginId>,
    access: Access,
    memory: Option<String>,
    accounts: Vec<String>,
    from: NaiveDate,
    visit: Option<Visit>,
    read: Vec<Statement>,
}

impl std::fmt::Debug for BankVisit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut visit = f.debug_struct("BankVisit");
        visit.field("login", &self.login).finish_non_exhaustive()
    }
}

type Went = std::result::Result<BankStep, BankProblem>;

impl BankVisit {
    /// The bank's name.
    #[must_use]
    pub fn bank(&self) -> String {
        name(&self.access.bank)
    }

    /// The access it belongs to; none while it is new.
    #[must_use]
    pub fn login(&self) -> Option<LoginId> {
        self.login
    }

    /// Signs in. `product` is the number easy-bizz is registered with.
    ///
    /// # Errors
    /// See [`BankProblem`].
    pub fn start(&mut self, product: &str, line: Arc<dyn Line>) -> Went {
        let started = Visit::start(&self.access, self.memory.as_deref(), product, line);
        let (visit, step) = started?;
        self.visit = Some(visit);
        self.go_on(Ok(step))
    }

    /// The name of the device that makes the TAN.
    ///
    /// # Errors
    /// See [`BankProblem`].
    pub fn device(&mut self, name: &str) -> Went {
        let step = self.visit()?.device(name);
        self.go_on(step)
    }

    /// The TAN the owner typed.
    ///
    /// # Errors
    /// See [`BankProblem`].
    pub fn tan(&mut self, tan: &str) -> Went {
        let step = self.visit()?.tan(tan);
        self.go_on(step)
    }

    /// Asks whether the owner has approved in the bank's app.
    ///
    /// # Errors
    /// See [`BankProblem`].
    pub fn approved(&mut self) -> Went {
        let step = self.visit()?.approved();
        self.go_on(step)
    }

    /// Reads these accounts, from now on too.
    ///
    /// # Errors
    /// See [`BankProblem`].
    pub fn choose(&mut self, accounts: Vec<String>) -> Went {
        self.accounts = accounts;
        let (accounts, from) = (self.accounts.clone(), self.from);
        let step = self.visit()?.read(&accounts, from);
        self.go_on(step)
    }

    /// Says goodbye to the bank.
    pub fn leave(&mut self) {
        if let Some(visit) = self.visit.take() {
            self.memory = visit.leave().or(self.memory.take());
        }
    }

    fn visit(&mut self) -> std::result::Result<&mut Visit, BankProblem> {
        self.visit.as_mut().ok_or(BankProblem::Expired)
    }

    fn go_on(&mut self, step: std::result::Result<Step, Fault>) -> Went {
        Ok(match step? {
            Step::Device => BankStep::Device,
            Step::Approve(challenge) => BankStep::Approve(challenge),
            Step::Accounts(offered) if self.accounts.is_empty() => BankStep::Choose(offered),
            Step::Accounts(_) => return self.choose(self.accounts.clone()),
            Step::Read(read) => {
                self.read = read;
                self.leave();
                BankStep::Done
            }
        })
    }
}

fn name(bank: &str) -> String {
    fints::bank(bank).map_or_else(|| bank.to_owned(), |b| b.name)
}

fn slot(id: LoginId) -> String {
    format!("easybizz.bank.fints/{id}/pin")
}

impl Kept {
    /// May it be tried without the owner?
    fn is_due(&self, now: DateTime<Utc>) -> bool {
        let day = |t: DateTime<Utc>| t.with_timezone(&Local).date_naive();
        let rested = match (&self.problem, self.tried) {
            (_, None) => true,
            (Some(BankProblem::Unreachable), Some(t)) => now - t >= PAUSE,
            (None, Some(t)) => day(t) != day(now),
            (Some(_), _) => false,
        };
        self.daily && !self.visiting && !self.accounts.is_empty() && rested
    }
}

impl Bank {
    /// From where on the accounts have to be read: all of them have what is
    /// before.
    fn unread_from(&self, accounts: &[String], today: NaiveDate) -> NaiveDate {
        let first = today - Days::new(FIRST_DAYS);
        let known = |iban: &String| {
            let last = self.last_day(iban)?;
            Some((last - Days::new(OVERLAP)).min(today))
        };
        let from = accounts.iter().map(|a| known(a).unwrap_or(first)).min();
        // Further back the bank may want an approval, but nothing is left out.
        from.unwrap_or(first)
    }

    fn kept(&mut self, id: LoginId) -> Result<&mut Kept> {
        let found = self.logins.iter_mut().find(|l| l.id == id);
        found.ok_or_else(|| Error::Refused("Diesen Bankzugang gibt es nicht mehr.".into()))
    }
}

impl Workspace {
    /// The accesses to online banking.
    #[must_use]
    pub fn bank_logins(&self) -> Vec<Login> {
        let login = |l: &Kept| Login {
            id: l.id,
            bank: name(&l.bank),
            user: l.user.clone(),
            accounts: l.accounts.clone(),
            daily: l.daily,
            fetched: l.fetched,
            // The app ended while the bank was asked.
            problem: match (&l.problem, l.visiting) {
                (None, true) => Some(BankProblem::Approval),
                (problem, _) => problem.clone(),
            },
        };
        self.bank.logins.iter().map(login).collect()
    }

    /// A visit with an access that is new, or with one there is already, to
    /// choose the accounts again. Nothing is stored before it worked.
    pub fn new_bank_visit(&self, bank: &str, user: &str, pin: &str) -> Result<BankVisit> {
        let (user, mut problems) = (user.trim(), Vec::new());
        if fints::bank(bank).is_none() {
            let text = match bank.trim() {
                "" => "Bitte wählen Sie Ihre Bank aus.",
                _ => "Bank nicht gefunden. Prüfen Sie die Bankleitzahl.",
            };
            problems.push(FieldProblem::new("bank", text));
        }
        if user.is_empty() {
            problems.push(FieldProblem::new("user", "Der Anmeldename fehlt."));
        }
        if pin.is_empty() {
            problems.push(FieldProblem::new("pin", "Die PIN fehlt."));
        }
        if !problems.is_empty() {
            return Err(Error::Invalid(problems));
        }
        let known = self.bank.logins.iter();
        let known = known.clone().find(|l| l.bank == bank && l.user == user);
        let today = Local::now().date_naive();
        Ok(BankVisit {
            login: known.map(|l| l.id),
            access: Access {
                bank: bank.into(),
                user: user.into(),
                pin: pin.into(),
            },
            memory: known.and_then(|l| l.memory.clone()),
            accounts: Vec::new(),
            from: self.bank.unread_from(&[], today),
            visit: None,
            read: Vec::new(),
        })
    }

    /// Another visit with an access there is. `pin` is one the owner typed
    /// now; without it the stored one is used, unless the bank refused it.
    pub fn bank_visit(&mut self, id: LoginId, pin: Option<&str>) -> Result<BankVisit> {
        let mut bank = self.bank.clone();
        let login = bank.kept(id)?;
        if pin.is_none() && matches!(login.problem, Some(BankProblem::Pin | BankProblem::Locked)) {
            return Err(Error::Invalid(vec![FieldProblem::new(
                "pin",
                "Die PIN fehlt.",
            )]));
        }
        let stored = || -> Result<String> {
            let secret = self.vault().secret(self.space, &slot(id))?;
            let secret = secret.and_then(|s| String::from_utf8(s).ok());
            let secret = secret.filter(|s| !s.is_empty());
            secret.ok_or_else(|| Error::Invalid(vec![FieldProblem::new("pin", "Die PIN fehlt.")]))
        };
        let pin = match pin {
            Some("") => {
                let missing = FieldProblem::new("pin", "Die PIN fehlt.");
                return Err(Error::Invalid(vec![missing]));
            }
            Some(typed) => typed.to_owned(),
            None => stored()?,
        };
        login.visiting = true;
        login.tried = Some(Utc::now());
        let visit = BankVisit {
            login: Some(id),
            access: Access {
                bank: login.bank.clone(),
                user: login.user.clone(),
                pin,
            },
            memory: login.memory.clone(),
            accounts: login.accounts.clone(),
            from: NaiveDate::MIN,
            visit: None,
            read: Vec::new(),
        };
        let from = bank.unread_from(&visit.accounts, Local::now().date_naive());
        // Before the bank is asked: see the head of this file.
        self.keep_bank(bank)?;
        Ok(BankVisit { from, ..visit })
    }

    /// The accesses that are to be read now, without the owner.
    #[must_use]
    pub fn banks_due(&self) -> Vec<LoginId> {
        let now = Utc::now();
        let due = self.bank.logins.iter().filter(|l| l.is_due(now));
        due.map(|l| l.id).collect()
    }

    /// Keeps what a visit brought that is [`BankStep::Done`].
    pub fn bank_visited(&mut self, mut visit: BankVisit) -> Result<StatementImport> {
        visit.leave();
        let mut bank = self.bank.clone();
        let now = Utc::now();
        let id = visit.login.unwrap_or_else(Uuid::new_v4);
        let mut done = StatementImport::default();
        for statement in std::mem::take(&mut visit.read) {
            bank.declined.remove(&statement.iban);
            let (new, known) = bank.add(statement);
            done.new += new;
            done.known += known;
        }
        // An account is read with one access only.
        for other in bank.logins.iter_mut().filter(|l| l.id != id) {
            other.accounts.retain(|a| !visit.accounts.contains(a));
        }
        let new = Kept {
            id,
            bank: visit.access.bank.clone(),
            user: visit.access.user.clone(),
            accounts: visit.accounts.clone(),
            memory: visit.memory.clone(),
            daily: true,
            fetched: Some(now),
            tried: Some(now),
            problem: None,
            visiting: false,
        };
        // The PIN first: an access without one would ask for it, a PIN
        // without an access is overwritten or goes with the workspace.
        let (space, pin) = (self.space, visit.access.pin.as_bytes());
        let vault = self.intake.vault_mut();
        vault.set_secret(space, &slot(id), pin)?;
        match bank.logins.iter_mut().find(|l| l.id == id) {
            Some(known) => {
                let daily = known.daily;
                *known = Kept { daily, ..new };
            }
            None => bank.logins.push(new),
        }
        self.keep_bank(bank)?;
        self.drop_empty_logins()?;
        Ok(done)
    }

    /// Notes that a visit led to nothing. What is there stays.
    pub fn bank_visit_failed(&mut self, visit: &BankVisit, problem: &BankProblem) -> Result<()> {
        let Some(id) = visit.login else {
            return Ok(());
        };
        let mut bank = self.bank.clone();
        let login = bank.kept(id)?;
        login.visiting = false;
        login.tried = Some(Utc::now());
        login.memory = visit.memory.clone().or(login.memory.take());
        // The stored PIN is still the refused one, however far a new one got.
        let stop = |p: &BankProblem| matches!(p, BankProblem::Pin | BankProblem::Locked);
        if !login.problem.as_ref().is_some_and(stop) || stop(problem) {
            login.problem = Some(problem.clone());
        }
        self.keep_bank(bank)
    }

    /// Reads once a day from now on, or only when the owner says so.
    pub fn set_bank_daily(&mut self, id: LoginId, daily: bool) -> Result<()> {
        let mut bank = self.bank.clone();
        bank.kept(id)?.daily = daily;
        self.keep_bank(bank)
    }

    /// Forgets the accesses that no account is read with, and their PINs.
    pub(crate) fn drop_empty_logins(&mut self) -> Result<()> {
        let mut bank = self.bank.clone();
        let empty = |l: &Kept| l.accounts.is_empty();
        let gone: Vec<_> = bank.logins.iter().filter(|l| empty(l)).collect();
        let gone: Vec<LoginId> = gone.iter().map(|l| l.id).collect();
        if gone.is_empty() {
            return Ok(());
        }
        let space = self.space;
        for id in gone {
            let vault = self.intake.vault_mut();
            vault.set_secret(space, &slot(id), b"")?;
        }
        bank.logins.retain(|l| !l.accounts.is_empty());
        self.keep_bank(bank)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept() -> Kept {
        Kept {
            id: Uuid::nil(),
            bank: "10050000".into(),
            user: "laden".into(),
            accounts: vec!["DE1".into()],
            memory: None,
            daily: true,
            fetched: None,
            tried: None,
            problem: None,
            visiting: false,
        }
    }

    #[test]
    fn only_a_silent_bank_is_asked_again() {
        let now = Utc::now();
        let ago = |hours| Some(now - TimeDelta::hours(hours));
        let due = |change: fn(&mut Kept), tried| {
            let mut login = Kept { tried, ..kept() };
            change(&mut login);
            login.is_due(now)
        };
        assert!(due(|_| {}, None));
        assert!(due(|_| {}, ago(24)));
        assert!(!due(|_| {}, ago(0)));
        assert!(!due(|l| l.daily = false, ago(48)));
        assert!(!due(|l| l.visiting = true, ago(48)));
        let unreachable = |l: &mut Kept| l.problem = Some(BankProblem::Unreachable);
        assert!(!due(unreachable, ago(0)));
        assert!(due(unreachable, ago(2)));
        for problem in [
            |l: &mut Kept| l.problem = Some(BankProblem::Pin),
            |l: &mut Kept| l.problem = Some(BankProblem::Locked),
            |l: &mut Kept| l.problem = Some(BankProblem::Approval),
            |l: &mut Kept| l.problem = Some(BankProblem::Refused("Nein".into())),
        ] {
            assert!(!due(problem, ago(480)));
        }
    }

    #[test]
    fn the_days_before_are_not_read_again() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        let mut bank = Bank::default();
        let accounts = ["DE1".to_owned(), "DE2".to_owned()];
        assert_eq!(bank.unread_from(&accounts, today).to_string(), "2026-10-02");
        for (iban, day) in [("DE1", 20), ("DE2", 28)] {
            bank.add(Statement {
                iban: iban.into(),
                owner: None,
                currency: "EUR".into(),
                balance: NaiveDate::from_ymd_opt(2026, 12, day).map(|d| (d, 1.into())),
                transactions: Vec::new(),
            });
        }
        assert_eq!(bank.unread_from(&accounts, today).to_string(), "2026-12-10");
    }
}
