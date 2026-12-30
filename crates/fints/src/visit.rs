//! One conversation with the bank.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use bank::{Statement, Transaction};
use chrono::{Datelike, NaiveDate};
use fints_client::jobs::{self, BankClient, Credentials, Format, Range, Resume, TanKind};
use fints_client::{
    AccountBalance, BankConfig, Pin, ProductId, SessionState, TanMedia, TanMediumName, TanMethod,
    UserId, jiff,
};

use crate::line::{ReadOnly, now};
use crate::{Error, Line};

/// Who asks which bank.
#[derive(Clone)]
pub struct Access {
    /// The bank code.
    pub bank: String,
    /// The user name for online banking.
    pub user: String,
    /// Its PIN.
    pub pin: String,
}

/// Neither user name nor PIN.
impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut access = f.debug_struct("Access");
        access.field("bank", &self.bank).finish_non_exhaustive()
    }
}

/// An account this access may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Without spaces.
    pub iban: String,
    /// What the bank calls it: `Geschäftsgirokonto`.
    pub name: Option<String>,
    /// Whose account it is.
    pub owner: Option<String>,
}

/// Where the visit is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The bank wants to know which device makes the TAN, by the name it has
    /// in online banking: [`Visit::device`].
    Device,
    /// A person has to approve: [`Visit::approved`] or [`Visit::tan`].
    Approve(Challenge),
    /// Signed in. These accounts can be read: [`Visit::read`].
    Accounts(Vec<Account>),
    /// What was read, a statement for each account.
    Read(Vec<Statement>),
}

/// What the bank asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    /// The bank's words, plain.
    pub words: String,
    /// How to answer.
    pub proof: Proof,
    /// The last TAN was wrong, and the bank takes another one.
    pub again: bool,
}

/// How a person approves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proof {
    /// In the bank's app. Then [`Visit::approved`] asks whether it is done.
    App {
        /// Wait this long before asking.
        wait: Duration,
        /// Whether to ask without a person saying so.
        by_itself: bool,
    },
    /// By typing a TAN.
    Tan {
        /// The picture to scan for it.
        picture: Option<Picture>,
    },
}

/// A picture of the bank: a QR code or a coloured matrix.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// `image/png`.
    pub mime: String,
    /// The file.
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}, {} bytes)", self.mime, self.bytes.len())
    }
}

enum Waiting {
    Device,
    SignIn(Resume<jobs::Opened>),
    Balance(Resume<Option<AccountBalance>>),
    Transactions(Resume<jobs::Statement>),
}

enum Answer<'a> {
    Tan(&'a str),
    Approved,
}

/// One account on the way.
struct Reading {
    account: jobs::AccountInfo,
    balance: Option<AccountBalance>,
}

/// One conversation with the bank. [`Visit::leave`] ends it politely.
pub struct Visit {
    client: BankClient,
    credentials: Credentials,
    memory: SessionState,
    dialog: Option<jobs::Dialog>,
    waiting: Option<Waiting>,
    /// It waits for the app, not for a TAN.
    in_app: bool,
    accounts: Vec<jobs::AccountInfo>,
    from: jiff::civil::Date,
    todo: VecDeque<jobs::AccountInfo>,
    reading: Option<Reading>,
    read: Vec<Statement>,
}

impl std::fmt::Debug for Visit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Visit").finish_non_exhaustive()
    }
}

impl Visit {
    /// Signs in. `product` is the number easy-bizz is registered with.
    ///
    /// `memory` is what the last visit left ([`Visit::memory`]): with it the
    /// bank knows this computer again and mostly wants no approval.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn start(
        access: &Access,
        memory: Option<&str>,
        product: &str,
        line: Arc<dyn Line>,
    ) -> Result<(Self, Step), Error> {
        let config = crate::banks::config(&access.bank).ok_or(Error::NotOffered)?;
        Self::at(config, access, memory, product, line)
    }

    pub(crate) fn at(
        config: BankConfig,
        access: &Access,
        memory: Option<&str>,
        product: &str,
        line: Arc<dyn Line>,
    ) -> Result<(Self, Step), Error> {
        let user = UserId::new(access.user.trim());
        let new = SessionState::new(&config.blz, &user);
        // What an older version left behind is not worth an error.
        let known = memory
            .and_then(|m| SessionState::from_json(m).ok())
            .filter(|m| m.blz == config.blz && m.user_id == user);
        let mut visit = Self {
            client: BankClient::new(config, ProductId::new(product))
                .with_transport(Arc::new(ReadOnly(line))),
            credentials: Credentials::new(user, Pin::new(access.pin.as_str())),
            memory: known.unwrap_or(new),
            dialog: None,
            waiting: None,
            in_app: false,
            accounts: Vec::new(),
            from: jiff::civil::Date::MIN,
            todo: VecDeque::new(),
            reading: None,
            read: Vec::new(),
        };
        if visit.memory.tan_method.is_none() || !visit.memory.can_skip_sync() {
            let (client, who) = (&visit.client, &visit.credentials);
            let learned = now(jobs::synchronise(client, who, &visit.memory))?;
            visit.memory = learned.value;
            visit.choose_method();
        }
        if visit.needs_device() {
            visit.waiting = Some(Waiting::Device);
            return Ok((visit, Step::Device));
        }
        let step = visit.sign_in()?;
        Ok((visit, step))
    }

    /// Of the ways to approve that the person has, the one with the least
    /// work: the app, a picture to scan, a TAN to type.
    fn choose_method(&mut self) {
        let allowed = &self.memory.allowed_security_functions;
        let ease = |m: &TanMethod| {
            let name = format!("{} {}", m.name, m.zka_name.as_deref().unwrap_or("")).to_uppercase();
            match () {
                () if m.is_decoupled => 3,
                () if ["QR", "PHOTO", "MS1", "MATRIX"]
                    .iter()
                    .any(|w| name.contains(w)) =>
                {
                    2
                }
                // A flickering picture: only its text is shown here.
                () if name.contains("OPT") => 0,
                () => 1,
            }
        };
        let methods = self.memory.tan_methods();
        let own = methods
            .iter()
            .filter(|m| allowed.contains(&m.security_function));
        if let Some(best) = own.max_by_key(|m| ease(m)) {
            self.memory.tan_method = Some(best.security_function.clone());
        }
    }

    fn needs_device(&self) -> bool {
        let chosen = self.memory.tan_method.as_ref();
        let methods = self.memory.tan_methods();
        let method = methods
            .iter()
            .find(|m| Some(&m.security_function) == chosen);
        self.memory.tan_medium.is_none() && method.is_some_and(|m| m.needs_tan_medium)
    }

    fn sign_in(&mut self) -> Result<Step, Error> {
        let (client, who) = (&self.client, &self.credentials);
        let (dialog, step) = now(jobs::open(client, who, &self.memory))?;
        self.dialog = Some(dialog);
        self.signed_in(step)
    }

    /// The name of the device that makes the TAN.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn device(&mut self, name: &str) -> Result<Step, Error> {
        match self.waiting.take() {
            Some(Waiting::Device) => {
                self.memory.tan_medium = Some(TanMediumName::new(name.trim()));
                self.sign_in()
            }
            other => {
                self.waiting = other;
                Err(Error::OutOfTurn)
            }
        }
    }

    /// The TAN a person typed.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn tan(&mut self, tan: &str) -> Result<Step, Error> {
        self.answer(&Answer::Tan(tan.trim()))
    }

    /// Asks the bank whether the person has approved in the app. If not yet,
    /// the step is the same [`Step::Approve`] again.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn approved(&mut self) -> Result<Step, Error> {
        self.answer(&Answer::Approved)
    }

    fn answer(&mut self, answer: &Answer<'_>) -> Result<Step, Error> {
        // What does not fit changes nothing: the bank still waits.
        if self.in_app != matches!(answer, Answer::Approved) {
            return Err(Error::OutOfTurn);
        }
        let dialog = self.dialog.as_mut().ok_or(Error::OutOfTurn)?;
        macro_rules! go_on {
            ($resume:expr) => {
                match answer {
                    Answer::Tan(tan) => now(dialog.submit_tan($resume, tan)),
                    Answer::Approved => now(dialog.poll($resume)),
                }?
            };
        }
        match self.waiting.take() {
            Some(Waiting::SignIn(resume)) => {
                let step = go_on!(resume);
                self.signed_in(step)
            }
            Some(Waiting::Balance(resume)) => {
                let step = go_on!(resume);
                match self.balance(step)? {
                    Some(step) => Ok(step),
                    None => self.go_on(),
                }
            }
            Some(Waiting::Transactions(resume)) => {
                let step = go_on!(resume);
                match self.transactions(step)? {
                    Some(step) => Ok(step),
                    None => self.go_on(),
                }
            }
            other => {
                self.waiting = other;
                Err(Error::OutOfTurn)
            }
        }
    }

    /// Reads these accounts, transactions from `from` on or as far back as
    /// the bank keeps them.
    ///
    /// # Errors
    /// See [`Error`].
    pub fn read(&mut self, ibans: &[String], from: NaiveDate) -> Result<Step, Error> {
        if self.dialog.is_none() || self.waiting.is_some() {
            return Err(Error::OutOfTurn);
        }
        let day = |d: NaiveDate| {
            let (month, day) = (d.month().try_into().ok()?, d.day().try_into().ok()?);
            jiff::civil::Date::new(d.year().try_into().ok()?, month, day).ok()
        };
        self.from = day(from).ok_or(Error::OutOfTurn)?;
        self.read.clear();
        self.reading = None;
        self.todo.clear();
        for iban in ibans {
            let account = self
                .accounts
                .iter()
                .find(|a| iban_of(a) == Some(iban.clone()));
            self.todo
                .push_back(account.ok_or(Error::NotOffered)?.clone());
        }
        self.go_on()
    }

    /// As far as it goes without a person.
    fn go_on(&mut self) -> Result<Step, Error> {
        loop {
            let dialog = self.dialog.as_mut().ok_or(Error::OutOfTurn)?;
            if let Some(reading) = &self.reading {
                let account = address(&reading.account)?;
                let range = Range::new(self.from, self.client.today());
                let step = now(jobs::transactions(dialog, &account, range, Format::Auto))?;
                if let Some(step) = self.transactions(step)? {
                    return Ok(step);
                }
            } else if let Some(account) = self.todo.pop_front() {
                let address = address(&account)?;
                self.reading = Some(Reading {
                    account,
                    balance: None,
                });
                let step = now(jobs::balance(dialog, &address))?;
                if let Some(step) = self.balance(step)? {
                    return Ok(step);
                }
            } else {
                return Ok(Step::Read(std::mem::take(&mut self.read)));
            }
        }
    }

    fn signed_in(&mut self, step: jobs::Step<jobs::Opened>) -> Result<Step, Error> {
        match step {
            jobs::Step::Done(done) => {
                self.accounts = done.value.accounts;
                let readable = self.accounts.iter().filter_map(|a| {
                    Some(Account {
                        iban: iban_of(a)?,
                        name: a.product_name.clone().filter(|n| !n.trim().is_empty()),
                        owner: owner(a),
                    })
                });
                Ok(Step::Accounts(readable.collect()))
            }
            jobs::Step::NeedTan(c, resume) => {
                self.waiting = Some(Waiting::SignIn(resume));
                Ok(self.ask(c))
            }
            _ => Err(Error::Unreadable),
        }
    }

    fn ask(&mut self, c: jobs::TanChallenge) -> Step {
        let challenge = challenge(c);
        self.in_app = matches!(challenge.proof, Proof::App { .. });
        Step::Approve(challenge)
    }

    fn balance(&mut self, step: jobs::Step<Option<AccountBalance>>) -> Result<Option<Step>, Error> {
        match step {
            jobs::Step::Done(done) => {
                let reading = self.reading.as_mut().ok_or(Error::OutOfTurn)?;
                reading.balance = done.value;
                Ok(None)
            }
            jobs::Step::NeedTan(c, resume) => {
                self.waiting = Some(Waiting::Balance(resume));
                Ok(Some(self.ask(c)))
            }
            _ => Err(Error::Unreadable),
        }
    }

    fn transactions(&mut self, step: jobs::Step<jobs::Statement>) -> Result<Option<Step>, Error> {
        match step {
            jobs::Step::Done(done) => {
                let reading = self.reading.take().ok_or(Error::OutOfTurn)?;
                let statement = statement(reading, done.value.booked)?;
                self.read.push(statement);
                Ok(None)
            }
            jobs::Step::NeedTan(c, resume) => {
                self.waiting = Some(Waiting::Transactions(resume));
                Ok(Some(self.ask(c)))
            }
            _ => Err(Error::Unreadable),
        }
    }

    /// What the next visit should know: how the bank calls this computer,
    /// what it offers, which device makes the TAN. Neither PIN nor TAN, but
    /// the user name and the accounts: keep it sealed.
    #[must_use]
    pub fn memory(&self) -> Option<String> {
        let mut memory = match &self.dialog {
            Some(dialog) => dialog.session_state(),
            None => self.memory.clone(),
        };
        memory.tan_method = memory.tan_method.or(self.memory.tan_method.clone());
        memory.tan_medium = memory.tan_medium.or(self.memory.tan_medium.clone());
        memory.to_json().ok()
    }

    /// Says goodbye to the bank and gives back [`Visit::memory`].
    pub fn leave(mut self) -> Option<String> {
        let memory = self.memory();
        if let Some(dialog) = self.dialog.take() {
            now(dialog.end()).ok();
        }
        memory
    }
}

fn iban_of(account: &jobs::AccountInfo) -> Option<String> {
    let iban = account.iban.as_ref()?.as_str();
    let letters = iban.chars().filter(char::is_ascii_alphanumeric);
    let iban = letters.collect::<String>().to_uppercase();
    (!iban.is_empty()).then_some(iban)
}

fn owner(account: &jobs::AccountInfo) -> Option<String> {
    let owner = account.owner.iter().map(|o| o.trim());
    let owner = owner.filter(|o| !o.is_empty()).collect::<Vec<_>>();
    (!owner.is_empty()).then(|| owner.join(" "))
}

fn address(account: &jobs::AccountInfo) -> Result<fints_client::Account, Error> {
    account.account().map_err(Error::from)
}

fn statement(reading: Reading, booked: Vec<fints_client::Transaction>) -> Result<Statement, Error> {
    let day = |d: jiff::civil::Date| {
        let (month, day) = (d.month().unsigned_abs(), d.day().unsigned_abs());
        NaiveDate::from_ymd_opt(d.year().into(), month.into(), day.into()).ok_or(Error::Unreadable)
    };
    let Reading { account, balance } = reading;
    let iban = iban_of(&account).ok_or(Error::Unreadable)?;
    let balance = match balance {
        Some(b) => match b.date {
            Some(date) => Some((day(date)?, b.amount, b.currency.as_str().to_owned())),
            None => None,
        },
        None => None,
    };
    let currency = match (&balance, &account.currency) {
        (Some((_, _, currency)), _) => currency.clone(),
        (None, Some(currency)) => currency.as_str().to_owned(),
        (None, None) => booked
            .first()
            .map_or("EUR", |t| t.currency.as_str())
            .to_owned(),
    };
    let own = iban.clone();
    let transactions = booked.into_iter().map(|t| {
        // The same words as in a statement file, so that the same payment
        // is not taken for two.
        let purpose = t.purpose.as_deref().unwrap_or("");
        let mut reference = purpose.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(id) = t
            .end_to_end_id
            .filter(|id| !reference.contains(id.as_str()))
        {
            reference = format!("{reference} {id}").trim().to_owned();
        }
        let first = match t.amount.is_sign_negative() {
            true => t.ultimate_creditor,
            false => t.ultimate_debtor,
        };
        let partner = t.applicant_iban.map(|i| {
            let letters = i.as_str().chars().filter(char::is_ascii_alphanumeric);
            letters.collect::<String>().to_uppercase()
        });
        Ok(Transaction {
            date: day(t.date)?,
            amount: t.amount,
            currency: t.currency.as_str().to_owned(),
            name: first
                .or(t.applicant_name)
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty()),
            iban: partner.filter(|i| !i.is_empty() && *i != own),
            reference,
            kind: t.posting_text.filter(|k| !k.trim().is_empty()),
        })
    });
    Ok(Statement {
        owner: owner(&account),
        currency,
        balance: balance.map(|(date, amount, _)| (date, amount)),
        transactions: transactions.collect::<Result<_, Error>>()?,
        iban,
    })
}

fn challenge(c: jobs::TanChallenge) -> Challenge {
    let words = c.challenge.as_str();
    Challenge {
        words: match c.challenge_markup {
            true => plain(words),
            false => words.trim().to_owned(),
        },
        again: c.rejected.is_some(),
        proof: match c.kind {
            TanKind::Decoupled {
                first_wait,
                next_wait,
                polls_done,
                auto_polling_allowed,
                ..
            } => {
                let wait = if polls_done == 0 {
                    first_wait
                } else {
                    next_wait
                };
                Proof::App {
                    wait: wait.unwrap_or_default().max(Duration::from_secs(2)),
                    by_itself: auto_polling_allowed != Some(false),
                }
            }
            TanKind::Typed { media } => Proof::Tan {
                picture: match media {
                    Some(TanMedia::Image { mime_type, data }) => Some(Picture {
                        mime: mime_type,
                        bytes: data,
                    }),
                    _ => None,
                },
            },
        },
    }
}

/// The bank's words without its few tags.
fn plain(words: &str) -> String {
    let mut plain = String::new();
    let mut rest = words;
    while let Some(start) = rest.find('<') {
        plain.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            rest = &rest[start..];
            break;
        };
        let tag = rest[start + 1..start + end]
            .trim_matches('/')
            .to_lowercase();
        if ["br", "p", "li", "ul", "ol"].contains(&tag.trim()) {
            plain.push('\n');
        }
        rest = &rest[start + end + 1..];
    }
    plain.push_str(rest);
    let lines = plain.lines().map(str::trim).filter(|l| !l.is_empty());
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests;
