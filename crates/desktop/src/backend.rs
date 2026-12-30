//! What the screens need from the app core.
//!
//! The screens call a [`Backend`] and show what comes back; [`App`](crate::app::App)
//! is the one over a real workspace. Every method runs on a background
//! thread and may take its time. Values are raw (decimals, dates); the
//! screens format them.

use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use crate::lang::Language;

pub use updater::feed::page as release_page;
pub use updater::{News, Version, Why as UpdateProblem};

pub use easy_bizz_app::view;
pub use easy_bizz_app::{
    AccountInfo, Booking, BookingLine, ChartId, CheckResult, Company, Customer, Datev, Details,
    Direction, Draft, DraftLine, Error, ExportRecord, Extension, Fetched, FieldProblem, Filter,
    FindingLevel, Imported, InvoiceDetail, InvoiceId, InvoiceKind, InvoiceRow, IssueFormat, Letter,
    MailAccount, Month, Period, PostingRow, PostingState, Preview, Proposal, Reason, Sent,
    Settings, Side, SmtpAccount, Status, TaxFree, Verdict,
};
pub use easy_bizz_app::{
    Area, Kind, Other, Queue, Suggested, Suggestion, Value, iban_is_valid, parse_date,
};
pub use easy_bizz_app::{
    Ask, ClosingGap, ClosingRow, ClosingState, MAILBOX, Movement, Question, TILL, is_till_export,
};
pub use easy_bizz_app::{
    BankAccount, Certainty, OpenInvoice, PaidBy, Part, PaymentId, PaymentRow, PaymentState,
    StatementImport, Transaction, Why, same_name, usual_discount,
};
pub use easy_bizz_app::{
    BankProblem, Challenge, Login, LoginId, OfferedAccount, OnlineBank, Picture, Proof, all_banks,
    search_banks,
};

/// Something went wrong, said in the user's words: what happened, and if it
/// helps, what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserError {
    pub title: String,
    pub detail: String,
    /// What is wrong in a form, by field (`company.vat_id`).
    pub fields: Vec<FieldProblem>,
}

impl UserError {
    pub fn new(title: impl Into<String>) -> Self {
        UserError {
            title: title.into(),
            detail: String::new(),
            fields: Vec::new(),
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    /// A form with mistakes; the fields say which.
    pub fn fields(fields: Vec<FieldProblem>) -> Self {
        UserError {
            fields,
            ..UserError::new("Bitte prüfen Sie die markierten Angaben.")
        }
    }
}

impl From<Error> for UserError {
    fn from(e: Error) -> Self {
        match e {
            Error::Invalid(fields) => UserError::fields(fields),
            Error::KeyStore(detail) => {
                UserError::new("Der Schlüsselspeicher des Computers ist nicht erreichbar.")
                    .detail(detail)
            }
            Error::Damaged(detail) => {
                UserError::new("Die gespeicherten Daten sind beschädigt.").detail(detail)
            }
            Error::Io(e) => UserError::new("Eine Datei lässt sich nicht lesen oder schreiben.")
                .detail(io_text(&e)),
            Error::NoCopy(ref why) => UserError::new(e.to_string()).detail(match &**why {
                Error::Io(e) => io_text(e),
                other => other.to_string(),
            }),
            Error::Mail { text, original } => UserError::new(text).detail(original),
            e => UserError::new(e.to_string()),
        }
    }
}

/// The usual reasons in German, the rest as the system says it.
pub(crate) fn io_text(e: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::NotFound => "Die Datei oder der Ordner wurde nicht gefunden.".into(),
        K::PermissionDenied => "Dafür fehlt die Berechtigung.".into(),
        K::StorageFull => "Der Datenträger ist voll.".into(),
        K::ReadOnlyFilesystem => "Der Datenträger ist schreibgeschützt.".into(),
        K::IsADirectory => "Das ist ein Ordner, keine Datei.".into(),
        _ => e.to_string(),
    }
}

pub type Result<T> = std::result::Result<T, UserError>;

/// What opening the data led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// Open.
    Ready,
    /// There is no data yet: set up.
    New,
    /// The data is there, its key is not: ask for the recovery key, then
    /// [`Backend::unlock`].
    KeyNeeded,
}

/// One file of an import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFile {
    pub name: String,
    pub result: Imported,
}

/// A drawn page.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// Upright.
    pub png: Vec<u8>,
    /// The height of every page by its width.
    pub shapes: Vec<f32>,
}

/// Where a conversation with the bank is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BankTalk {
    /// It wants the name of the device that makes the TAN.
    Device,
    /// The person has to approve.
    Approve(Challenge),
    /// Which of these accounts belong here?
    Choose(Vec<OfferedAccount>),
    /// It is over, and this came of it.
    Done(StatementImport),
    /// It is over, and nothing came.
    Failed(BankProblem),
}

/// The app core as the screens see it.
/// What is known about new versions of easy-bizz.
#[derive(Debug, Clone, PartialEq)]
pub struct Updates {
    pub own: Version,
    /// It looks for them and installs them by itself.
    pub on: bool,
    /// Downloaded, and installed when easy-bizz is closed.
    pub ready: Option<Version>,
    pub last: Option<(DateTime<Utc>, LastLook)>,
}

impl Updates {
    /// A version that easy-bizz cannot install here.
    pub fn by_hand(&self) -> Option<Version> {
        match self.last {
            Some((_, LastLook::Fine(by_hand))) => by_hand,
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastLook {
    /// With a version the person has to install.
    Fine(Option<Version>),
    Offline,
    /// It was not signed by us, or damaged.
    Untrusted,
    /// It could not be written.
    Disk,
}

pub trait Backend: Send + Sync + 'static {
    /// `None` if this program does not look for new versions.
    fn updates(&self) -> Option<Updates>;
    /// Looks for a new version and downloads it. It may take minutes.
    fn look_for_update(&self) -> Result<()>;
    fn set_updates(&self, on: bool) -> Result<()>;
    /// The window is there and answers: a new version stays. How the last
    /// update went, once.
    fn settled_in(&self) -> Option<News>;
    /// Something is going on that should end before the app does.
    fn is_busy(&self) -> bool;
    /// The bank waits for the person.
    fn talks_to_bank(&self) -> bool;
    /// Installs the version that is ready as soon as the app has ended, and
    /// opens it again.
    fn update_and_reopen(&self) -> Result<()>;
    /// The app ends.
    fn ends(&self);

    /// Remembers the app's language on this computer.
    fn keep_language(&self, language: Language) -> Result<()>;

    /// Opens the data this computer worked with last.
    fn start(&self) -> Result<Start>;
    /// Sets up new data for this company.
    fn create(&self, company: &Company) -> Result<()>;
    /// Opens a data folder and remembers it.
    fn open_folder(&self, folder: &Path) -> Result<Start>;
    /// Opens a backup as new data beside the present one, which stays.
    fn restore(&self, backup: &Path) -> Result<Start>;
    /// The answer to [`Start::KeyNeeded`].
    fn unlock(&self, recovery_key: &str) -> Result<()>;
    /// No recovery key at hand: back to what was open, or to the start.
    fn forget_locked(&self) -> Result<Start>;
    fn recovery_key(&self) -> Result<String>;
    fn backup(&self, file: &Path) -> Result<()>;
    fn last_backup(&self) -> Result<Option<DateTime<Utc>>>;
    /// Since when there is a document that is in no backup.
    fn unsaved_since(&self) -> Result<Option<DateTime<Utc>>>;
    /// Where the data is.
    fn folder(&self) -> Result<PathBuf>;

    fn settings(&self) -> Result<Settings>;
    fn save_settings(&self, settings: &Settings) -> Result<()>;
    /// A month was handed over: the chart of accounts stays.
    fn chart_fixed(&self) -> Result<bool>;
    /// The logo on invoice PDFs, as a PNG.
    fn logo(&self) -> Result<Option<Vec<u8>>>;
    /// Takes a PNG or JPEG file as the logo of new invoices.
    fn set_logo(&self, file: &Path) -> Result<()>;
    fn remove_logo(&self) -> Result<()>;
    /// The number the next invoice gets.
    fn next_number(&self) -> Result<String>;
    fn set_next_number(&self, next: u32) -> Result<()>;

    fn invoices(&self, filter: &Filter) -> Result<Vec<InvoiceRow>>;
    fn invoice(&self, id: InvoiceId) -> Result<InvoiceDetail>;
    /// Notes the day an invoice was paid; `None` makes it open again.
    fn set_paid(&self, id: InvoiceId, day: Option<NaiveDate>) -> Result<()>;
    /// Takes in files, each on its own: one that cannot be read does not
    /// stop the others.
    fn import(&self, files: &[PathBuf]) -> Result<Vec<ImportedFile>>;
    /// A copy of the archived file for another program to show.
    fn view_copy(&self, id: InvoiceId) -> Result<PathBuf>;
    fn save_copy(&self, id: InvoiceId, file: &Path) -> Result<()>;

    fn customers(&self) -> Result<Vec<Customer>>;
    /// The last saved first.
    fn drafts(&self) -> Result<Vec<Draft>>;
    /// A nil id makes a new one; the id it has then.
    fn save_draft(&self, draft: &Draft) -> Result<Uuid>;
    fn delete_draft(&self, id: Uuid) -> Result<()>;
    /// The invoice it would be, without the rules: fast enough for typing.
    fn preview(&self, draft: &Draft) -> Result<Preview>;
    /// Every rule.
    fn check_draft(&self, draft: &Draft) -> Result<Vec<FieldProblem>>;
    fn issue(&self, draft: Uuid) -> Result<InvoiceId>;
    /// The id of the cancellation invoice.
    fn cancel(&self, id: InvoiceId) -> Result<InvoiceId>;

    /// Newest first.
    fn months(&self) -> Result<Vec<Month>>;
    fn postings(&self, month: Period) -> Result<Vec<PostingRow>>;
    fn accounts(&self, direction: Direction) -> Result<Vec<AccountInfo>>;
    fn proposal(&self, id: InvoiceId) -> Result<Proposal>;
    /// Books an invoice, or corrects its booking. Returns how many waiting
    /// invoices of the same supplier were booked along with it.
    fn book(&self, id: InvoiceId, booking: &Booking) -> Result<usize>;
    fn set_aside(&self, id: InvoiceId) -> Result<()>;

    /// Reads the next plain PDF that waits. `false` if all are read. It may
    /// take seconds; everything else goes on meanwhile.
    fn read_next(&self) -> Result<bool>;
    /// The plain PDFs that wait: read, to sort out, to confirm.
    fn queue(&self) -> Result<Queue>;
    /// What a plain PDF seems to say, once it is read.
    fn suggestion(&self, id: InvoiceId) -> Result<Option<Suggestion>>;
    /// A page of a PDF, the first is 0.
    fn page(&self, id: InvoiceId, page: usize) -> Result<Page>;
    /// Takes over what the person confirmed about a plain PDF, and books it
    /// if accounting has no question.
    fn confirm_details(&self, id: InvoiceId, details: &Details) -> Result<Status>;
    /// Puts some aside; the others are looked at one by one.
    fn sort_out(&self, aside: &[InvoiceId], keep: &[InvoiceId]) -> Result<()>;
    /// Takes back what was put aside.
    fn take_back(&self, ids: &[InvoiceId]) -> Result<()>;
    fn export_blockers(&self, month: Period) -> Result<Vec<String>>;
    fn export_datev(&self, month: Period, folder: &Path) -> Result<ExportRecord>;

    /// There is something to show of a bank account.
    fn has_bank(&self) -> Result<bool>;
    fn bank_accounts(&self) -> Result<Vec<BankAccount>>;
    /// Takes in statement files. An account that is not known is only
    /// reported, unless it is in `accept`.
    fn import_statements(&self, files: &[PathBuf], accept: &[String]) -> Result<StatementImport>;
    fn statement_folder(&self) -> Result<Option<PathBuf>>;
    /// Takes statement files from this folder from now on.
    fn set_statement_folder(&self, folder: Option<&Path>) -> Result<()>;
    /// Takes in what is new in the folder.
    fn read_statement_folder(&self, accept: &[String]) -> Result<StatementImport>;
    /// The folder's files of this account are not wanted.
    fn decline_account(&self, iban: &str) -> Result<()>;
    /// Takes an account off, with its open payments; what was settled stays.
    fn remove_account(&self, iban: &str) -> Result<()>;
    /// Whether accounts can be read straight from the bank in this program.
    fn has_online_banking(&self) -> bool;
    /// The accesses to online banking.
    fn bank_logins(&self) -> Result<Vec<Login>>;
    /// Signs in with a new access.
    fn sign_in_at_bank(&self, bank: &str, user: &str, pin: &str) -> Result<BankTalk>;
    /// Reads the accounts of an access. `pin` is one that was typed now.
    fn read_bank(&self, login: LoginId, pin: Option<&str>) -> Result<BankTalk>;
    /// The name of the device that makes the TAN.
    fn name_tan_device(&self, name: &str) -> Result<BankTalk>;
    /// The TAN the person typed.
    fn send_tan(&self, tan: &str) -> Result<BankTalk>;
    /// Waits a moment for the approval in the bank's app.
    fn await_approval(&self) -> Result<BankTalk>;
    /// Reads these accounts, from now on too.
    fn choose_accounts(&self, ibans: Vec<String>) -> Result<BankTalk>;
    /// Ends the conversation.
    fn leave_bank(&self) -> Result<()>;
    /// Reads the accounts that are due, as far as it goes without a person.
    fn read_banks_due(&self) -> Result<Vec<(Login, BankTalk)>>;
    /// Reads once a day by itself, or not.
    fn set_bank_daily(&self, login: LoginId, daily: bool) -> Result<()>;
    /// All payments, the newest first, with suggestions.
    fn payments(&self) -> Result<Vec<PaymentRow>>;
    /// What a payment can be put to.
    fn to_settle_with(&self, payment: PaymentId) -> Result<Vec<OpenInvoice<InvoiceId>>>;
    /// The payment pays these invoices.
    fn settle(&self, payment: PaymentId, parts: Vec<Part<InvoiceId>>) -> Result<()>;
    /// Confirms suggestions as they were on show, all or none.
    fn settle_as_suggested(&self, shown: &[(PaymentId, Vec<Part<InvoiceId>>)]) -> Result<()>;
    /// The payment belongs to no invoice; with `always` none of this partner
    /// does. How many payments it was.
    fn settle_as_other(&self, payment: PaymentId, always: bool) -> Result<usize>;
    /// Takes back what was said about a payment.
    fn unsettle(&self, payment: PaymentId) -> Result<()>;
    /// The payments of an invoice, the oldest first.
    fn paid_by(&self, invoice: InvoiceId) -> Result<Vec<PaidBy>>;

    /// The daily closings of the till, newest first.
    fn closings(&self, month: Option<Period>) -> Result<Vec<ClosingRow>>;
    fn closing(&self, id: InvoiceId) -> Result<ClosingRow>;
    /// Closing numbers that are missing between two others.
    fn closing_gaps(&self) -> Result<Vec<ClosingGap>>;
    /// The accounts the parts of a closing can go to.
    fn closing_accounts(&self) -> Result<Vec<AccountInfo>>;
    /// Books a waiting closing with these answers, and with `remember` the
    /// others that ask the same. How many it was.
    fn confirm_closing(
        &self,
        id: InvoiceId,
        answers: &[(Ask, u32)],
        remember: bool,
    ) -> Result<usize>;
    /// The closing is not booked here.
    fn set_closing_aside(&self, id: InvoiceId) -> Result<()>;
    /// Takes the booking back; the closing waits again.
    fn reopen_closing(&self, id: InvoiceId) -> Result<()>;
    /// Reads these exports of a till once.
    fn read_closings(&self, files: &[PathBuf]) -> Result<Fetched>;
    /// Reads the exports in this folder from now on, closings from the day
    /// `from` on; without a folder it stops.
    fn set_till_folder(&self, folder: Option<&Path>, from: Option<NaiveDate>) -> Result<()>;

    /// The optional extensions, added or not.
    fn extensions(&self) -> Result<Vec<Extension>>;
    fn add_extension(&self, id: &str) -> Result<()>;
    fn remove_extension(&self, id: &str) -> Result<()>;
    /// An empty password keeps the one stored for the same account.
    fn set_mail_account(&self, id: &str, account: &MailAccount, password: &str) -> Result<()>;
    /// Runs an extension now. It may take minutes; everything else goes on
    /// meanwhile.
    fn fetch(&self, id: &str) -> Result<Fetched>;
    /// Runs the extensions whose time has come.
    fn fetch_due(&self) -> Result<Vec<Fetched>>;

    /// The account invoices are sent from, once there is one.
    fn smtp_account(&self) -> Result<Option<SmtpAccount>>;
    /// Signs in with the account, then keeps it. An empty password means the
    /// one stored for the same account.
    fn set_smtp_account(&self, account: &SmtpAccount, password: &str) -> Result<()>;
    fn remove_smtp_account(&self) -> Result<()>;
    /// Where the invoice's customer gets mail, as far as known.
    fn customer_email(&self, id: InvoiceId) -> Result<Option<String>>;
    fn last_sent(&self, id: InvoiceId) -> Result<Option<Sent>>;
    /// Mails an issued invoice. It may take a minute.
    fn send(&self, id: InvoiceId, letter: &Letter) -> Result<Sent>;
}
