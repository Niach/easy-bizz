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

/// The app core as the screens see it.
pub trait Backend: Send + Sync + 'static {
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
