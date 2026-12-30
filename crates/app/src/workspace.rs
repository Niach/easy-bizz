//! The workspace: one data folder, opened by one process.
//!
//! | file | what |
//! |---|---|
//! | `workspace.json` | format version, workspace id, the state key wrapped with the workspace key |
//! | `vault/` | the vault: sealed originals and the hash-chained event log |
//! | `state.bin` | settings, books, drafts and counters, sealed |
//! | `logo.bin` | the logo on invoices, if there is one, sealed |
//! | `readings.bin` | what the reader found in plain PDFs: suggestions, until the owner confirms them, sealed |
//! | `bank.bin` | bank accounts, their transactions and what they pay, sealed |
//! | `cursors.json` | where intake extensions stopped |
//! | `vor-update/` | copies from before an update, each a whole backup |
//! | `lock` | held while the workspace is open |
//!
//! The vault is written first, then the state. After a crash in between,
//! opening hands the filed invoices without a posting to accounting again;
//! posting ids derive from the document, so nothing is booked twice.

use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use accounting::handoff::{Accounting, Books};
use accounting::{Chart, Direction, Period, PersonalAccounts, PostingError, PostingRules};
use chrono::{Local, NaiveDate};
use intake::bundled::{self, UPLOAD};
use intake::{Intake, PutOutcome};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use vault::keys::{ContentKey, KeyWrap};
use vault::{
    Document, FieldValue, Fields, Money, Ports, Sha256, SpaceId, SpaceKind, TypeRegistry, Vault,
};

use crate::backup::{APP, copy_before_update};
use crate::check::{self, CheckResult};
use crate::error::{Error, FieldProblem, Result};
use crate::keys::{KeyStore, MasterKey};
use crate::payments::Bank;
use crate::reading::{Container, Reading, format_label, stored_profile};
use crate::readings::Readings;
use crate::reasons;
use crate::settings::Settings;
use crate::stages::{self, Posting};
use crate::state::{Desk, State, StateFile, write_atomic};
use crate::view::{
    Content, FileInfo, Filter, Imported, InvoiceDetail, InvoiceId, InvoiceKind, InvoiceRow, Status,
};
use crate::zugferd::{BundledZugferd, ZugferdPort};

pub(crate) const HEADER: &str = "workspace.json";
pub(crate) const VAULT: &str = "vault";
pub(crate) const LOCK: &str = "lock";
/// The source of invoices issued here. It goes through intake like any other.
pub(crate) const ISSUE: &str = "easybizz.issue";
/// The `source_ref` of a cancellation: this and the cancelled invoice's id.
pub(crate) const CANCEL: &str = "cancel:";
const ISSUE_MANIFEST: &str = r#"{
  "id": "easybizz.issue",
  "name": "Rechnung schreiben",
  "version": "0.1.0",
  "bundled": true,
  "produces": ["ausgangsrechnung"],
  "trigger": { "kind": "manual" },
  "sandbox": { "runtime": "native" }
}"#;
/// The folder format this version reads and writes.
const FORMAT: u32 = 1;
/// Why the chart of accounts stays as it is.
const CHART_FIXED: &str = "Der Kontenrahmen steht seit dem ersten Export fest.";
/// The largest file an import takes.
pub(crate) const MAX_FILE: u64 = 100 * 1024 * 1024;
/// The largest file taken as a logo.
const MAX_LOGO: u64 = 10 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Header {
    format: u32,
    pub id: SpaceId,
    /// The state key, wrapped with the workspace key (hex).
    state_key: String,
}

impl Header {
    /// The state key; [`Error::WrongKey`] if `key` is not this workspace's.
    pub fn state_key(&self, key: &MasterKey) -> Result<ContentKey> {
        let wrapped =
            hex::decode(&self.state_key).map_err(|e| Error::Damaged(format!("{HEADER}: {e}")))?;
        key.ekey()
            .unwrap(&wrapped, self.id)
            .map_err(|_| Error::WrongKey)
    }
}

/// An open workspace. `Send`, so the shell may move it to a worker thread;
/// commands take `&mut self` and finish with everything on disk.
pub struct Workspace {
    pub(crate) dir: PathBuf,
    key: MasterKey,
    pub(crate) space: SpaceId,
    pub(crate) intake: Intake,
    pub(crate) accounting: Accounting,
    pub(crate) settings: Settings,
    pub(crate) desk: Desk,
    pub(crate) state: StateFile,
    pub(crate) readings: Readings,
    pub(crate) bank: Bank,
    pub(crate) zugferd: Arc<dyn ZugferdPort>,
    /// Check results by SHA-256: an original never changes.
    checks: Mutex<BTreeMap<Sha256, CheckResult>>,
    /// The amounts due read from files, for documents stored without one.
    dues: Mutex<BTreeMap<Sha256, Option<Decimal>>>,
    /// The daily closings read from their originals.
    pub(crate) closings: Mutex<BTreeMap<vault::Guid, accounting::CashClosing>>,
    _lock: File,
}

/// Prepares the validator, which takes a moment the first time. Call it on a
/// background thread when the shell starts.
pub fn warm_up() {
    for profile in &pack_de::pack().profiles {
        // A broken profile shows up in the check that needs it.
        let _ = bundled::validator().validator(&profile.id);
    }
}

fn lock(dir: &Path) -> Result<File> {
    let f = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(TryLockError::WouldBlock) => Err(Error::InUse),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

pub(crate) fn string(fields: &Fields, name: &str) -> Option<String> {
    match fields.get(name)? {
        FieldValue::String(s) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// Supplier and number of a received invoice: no two have the same.
pub(crate) fn number_key(doc_type: &str, fields: &Fields) -> Option<(String, String)> {
    let text = |name| Some(string(fields, name)?.trim().to_lowercase());
    (doc_type == "eingangsrechnung")
        .then(|| Some((text("seller_name")?, text("invoice_number")?)))
        .flatten()
}

pub(crate) fn date(fields: &Fields, name: &str) -> Option<chrono::NaiveDate> {
    match fields.get(name)? {
        FieldValue::Date(d) => Some(*d),
        _ => None,
    }
}

pub(crate) fn money<'a>(fields: &'a Fields, name: &str) -> Option<&'a Money> {
    match fields.get(name)? {
        FieldValue::Money(m) => Some(m),
        _ => None,
    }
}

fn amount(fields: &Fields, name: &str) -> Option<Decimal> {
    money(fields, name).map(|m| m.amount)
}

/// Received or issued; `None` for a document that is not an invoice.
pub(crate) fn direction(d: &Document) -> Option<Direction> {
    match d.doc_type.as_str() {
        "eingangsrechnung" => Some(Direction::Incoming),
        "ausgangsrechnung" => Some(Direction::Outgoing),
        _ => None,
    }
}

fn container(d: &Document) -> Container {
    if d.media_type == Container::Pdf.media_type() {
        Container::Pdf
    } else {
        Container::Xml
    }
}

/// Whether the stored file is an e-invoice in format terms.
fn is_e_invoice(d: &Document) -> bool {
    stored_profile(&d.fields).is_some_and(|p| p.is_e_invoice_under_14_ustg())
}

impl Workspace {
    /// Whether `dir` holds a workspace.
    #[must_use]
    pub fn exists(dir: &Path) -> bool {
        dir.join(HEADER).is_file()
    }

    /// Creates a workspace in `dir` (created if missing) and keeps its new
    /// key in `keys`.
    pub fn create(dir: &Path, keys: &dyn KeyStore) -> Result<Self> {
        Self::create_with(dir, keys, Arc::new(BundledZugferd))
    }

    /// [`Workspace::create`] with another ZUGFeRD implementation.
    pub fn create_with(
        dir: &Path,
        keys: &dyn KeyStore,
        zugferd: Arc<dyn ZugferdPort>,
    ) -> Result<Self> {
        if Self::exists(dir) || dir.join(VAULT).exists() {
            return Err(Error::Exists(dir.into()));
        }
        fs::create_dir_all(dir)?;
        let lock = lock(dir)?;
        let id = SpaceId::new();
        let name = id.to_string();
        let key = match keys.load(&name)? {
            Some(key) => key,
            None => {
                let key = MasterKey::generate()?;
                keys.save(&name, &key)?;
                // Data sealed with a key the store lost would be gone.
                if keys.load(&name)?.as_ref() != Some(&key) {
                    return Err(Error::KeyStore("the key was not kept".into()));
                }
                key
            }
        };
        let mut vault = Vault::create(
            TypeRegistry::builtin(),
            Ports::fs(&dir.join(VAULT))?,
            Box::new(key.ekey()),
            "Inhaber",
        )?;
        let space = vault.create_business_space("", &[])?;
        let state_key = ContentKey::generate();
        let header = Header {
            format: FORMAT,
            id,
            state_key: hex::encode(key.ekey().wrap(&state_key, id)?),
        };
        let settings = Settings::default();
        let chart = Chart::load(settings.datev.chart);
        let books = Books::new(
            chart,
            PostingRules::default(),
            PersonalAccounts::new(chart.sachkontenlaenge),
        );
        let ws = Self::assemble(
            dir,
            key,
            space,
            vault,
            books,
            settings,
            Desk::default(),
            StateFile::new(dir, &name, state_key),
            zugferd,
            lock,
        )?;
        ws.save()?;
        // Last: the folder is a workspace from here on.
        let json = serde_json::to_vec_pretty(&header).map_err(|e| Error::Damaged(e.to_string()))?;
        write_atomic(&dir.join(HEADER), &json)?;
        Ok(ws)
    }

    /// Opens the workspace in `dir` with its key from `keys`.
    ///
    /// [`Error::KeyMissing`] on another computer: ask for the recovery key
    /// and call [`Workspace::open_with_recovery_key`].
    pub fn open(dir: &Path, keys: &dyn KeyStore) -> Result<Self> {
        Self::open_with(dir, keys, Arc::new(BundledZugferd))
    }

    /// [`Workspace::open`] with another ZUGFeRD implementation.
    pub fn open_with(
        dir: &Path,
        keys: &dyn KeyStore,
        zugferd: Arc<dyn ZugferdPort>,
    ) -> Result<Self> {
        let header = Self::header(dir)?;
        let key = keys
            .load(&header.id.to_string())?
            .ok_or(Error::KeyMissing)?;
        Self::open_header(dir, &header, key, zugferd, true)
    }

    /// Opens the workspace with a recovery key and keeps the key in `keys`.
    pub fn open_with_recovery_key(
        dir: &Path,
        keys: &dyn KeyStore,
        recovery_key: &str,
        zugferd: Arc<dyn ZugferdPort>,
    ) -> Result<Self> {
        let header = Self::header(dir)?;
        let key = MasterKey::from_recovery(recovery_key)?;
        let ws = Self::open_header(dir, &header, key, zugferd, true)?;
        keys.save(&header.id.to_string(), &ws.key)?;
        Ok(ws)
    }

    fn header(dir: &Path) -> Result<Header> {
        let bytes = match fs::read(dir.join(HEADER)) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::NotFound(dir.into()));
            }
            Err(e) => return Err(e.into()),
        };
        Self::parse_header(&bytes)
    }

    pub(crate) fn parse_header(bytes: &[u8]) -> Result<Header> {
        #[derive(Deserialize)]
        struct Version {
            format: u32,
        }
        let damaged = |e: serde_json::Error| Error::Damaged(format!("{HEADER}: {e}"));
        let v: Version = serde_json::from_slice(bytes).map_err(damaged)?;
        if v.format > FORMAT {
            return Err(Error::NewerFormat);
        }
        serde_json::from_slice(bytes).map_err(damaged)
    }

    /// `copy`: keep one of the folder if another version wrote it last.
    pub(crate) fn open_header(
        dir: &Path,
        header: &Header,
        key: MasterKey,
        zugferd: Arc<dyn ZugferdPort>,
        copy: bool,
    ) -> Result<Self> {
        let lock = lock(dir)?;
        let state_key = header.state_key(&key)?;
        let file = StateFile::new(dir, &header.id.to_string(), state_key);
        let mut state = file.load()?;
        if state.app.as_deref() != Some(APP) {
            if copy {
                copy_before_update(dir)?;
            }
            // At once: if opening fails after this, the next try must not
            // push the good copy out.
            state.app = Some(APP.into());
            file.save(&state)?;
        }
        let vault = Vault::open(
            TypeRegistry::builtin(),
            Ports::fs(&dir.join(VAULT))?,
            Box::new(key.ekey()),
        )?;
        let space = vault
            .spaces()
            .find(|s| s.kind == SpaceKind::Business)
            .map(|s| s.id)
            .ok_or_else(|| Error::Damaged("no business space".into()))?;
        let mut ws = Self::assemble(
            dir,
            key,
            space,
            vault,
            Books::restore(Chart::load(state.settings.datev.chart), state.books),
            state.settings,
            state.desk,
            file,
            zugferd,
            lock,
        )?;
        ws.load_extensions()?;
        ws.catch_up()?;
        Ok(ws)
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(
        dir: &Path,
        key: MasterKey,
        space: SpaceId,
        vault: Vault,
        books: Books,
        settings: Settings,
        desk: Desk,
        state: StateFile,
        zugferd: Arc<dyn ZugferdPort>,
        lock: File,
    ) -> Result<Self> {
        let accounting = Accounting::new(books);
        let mut intake = Intake::new(vault, stages::pipeline(&zugferd))
            .with_cursors(Box::new(intake::cursor::FsCursors::new(
                dir.join("cursors.json"),
            )))
            .with_posting(Box::new(Posting {
                accounting: accounting.clone(),
                zugferd: zugferd.clone(),
            }));
        bundled::install(&mut intake, space)?;
        let issue = intake::Manifest::parse(ISSUE_MANIFEST, intake.vault().types())?;
        intake.install(issue, space)?;
        let readings = state.readings();
        let bank = state.bank()?;
        Ok(Self {
            dir: dir.into(),
            key,
            space,
            intake,
            accounting,
            settings,
            desk,
            state,
            readings,
            bank,
            zugferd,
            checks: Mutex::default(),
            dues: Mutex::default(),
            closings: Mutex::default(),
            _lock: lock,
        })
    }

    /// Books what a crash left filed but not booked.
    fn catch_up(&mut self) -> Result<()> {
        // The company profile is written to the vault after the state.
        self.sync_profile()?;
        let open: Vec<InvoiceId> = {
            let books = self.accounting.books();
            self.vault()
                .documents()
                .filter(|d| d.inbox.is_none() && direction(d).is_some())
                .filter(|d| books.postings_of(d.guid).is_empty())
                .map(|d| d.guid)
                .collect()
        };
        for id in &open {
            self.hand_over(*id)?;
        }
        let closings = self.book_lost_closings()?;
        if closings || !open.is_empty() {
            self.save()?;
        }
        Ok(())
    }

    pub(crate) fn save(&self) -> Result<()> {
        self.state.save(&State {
            app: Some(APP.into()),
            settings: self.settings.clone(),
            books: self.accounting.books().snapshot(),
            desk: self.desk.clone(),
        })
    }

    pub(crate) fn vault(&self) -> &Vault {
        self.intake.vault()
    }

    /// The data folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The recovery key to write down or print. It opens the data on any
    /// computer: whoever has it and the folder can read everything.
    #[must_use]
    pub fn recovery_key(&self) -> String {
        self.key.recovery()
    }

    // ---- settings --------------------------------------------------------

    /// The settings.
    #[must_use]
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Stores the settings; [`Error::Invalid`] names every wrong field.
    pub fn set_settings(&mut self, mut settings: Settings) -> Result<()> {
        let problems = settings.check();
        if !problems.is_empty() {
            return Err(Error::Invalid(problems));
        }
        let chart = Chart::load(settings.datev.chart);
        let old_books = {
            let mut books = self.accounting.books();
            let old = books.clone();
            books.change_chart(chart).map_err(|e| match e {
                PostingError::Locked(_) => {
                    Error::Invalid(vec![FieldProblem::new("datev.chart", CHART_FIXED)])
                }
                e => Error::Damaged(e.to_string()),
            })?;
            let revenue = chart.roles.small_business;
            books.rules.small_business_revenue = settings.company.small_business.then_some(revenue);
            old
        };
        let old = std::mem::replace(&mut self.settings, settings);
        if let Err(e) = self.save() {
            self.settings = old;
            *self.accounting.books() = old_books;
            return Err(e);
        }
        self.sync_profile()
    }

    /// Whether a month was handed over, so the chart of accounts can no
    /// longer change.
    #[must_use]
    pub fn chart_fixed(&self) -> bool {
        self.accounting.books().ledger.has_lock()
    }

    /// The vault recognises our invoices by the company's name and VAT id.
    fn sync_profile(&mut self) -> Result<()> {
        let c = &self.settings.company;
        let vat_ids: Vec<&str> = [c.vat_id.as_str()]
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect();
        let same = self
            .vault()
            .space(self.space)
            .is_some_and(|s| s.name == c.name && s.vat_ids == vat_ids);
        if !same {
            self.intake
                .vault_mut()
                .set_space_profile(self.space, &c.name, &vat_ids)?;
        }
        Ok(())
    }

    /// The logo at the head of new invoice PDFs, as a PNG.
    pub fn logo(&self) -> Result<Option<Vec<u8>>> {
        self.state.logo()
    }

    /// Takes a PNG or JPEG file as the logo of the invoices issued from now
    /// on. The file stays where it is. [`Error::Refused`] if it is no such
    /// picture or too large.
    pub fn set_logo(&mut self, path: &Path) -> Result<()> {
        if fs::metadata(path)?.len() > MAX_LOGO {
            return Err(Error::Refused(
                "Das Bild ist zu groß. Ein Logo darf höchstens 10 MB haben.".into(),
            ));
        }
        let logo = ::zugferd::logo(&fs::read(path)?, u32::MAX).map_err(|_| {
            Error::Refused(
                "Dieses Bild lässt sich nicht verwenden. Bitte wählen Sie eine PNG- oder JPEG-Datei."
                    .into(),
            )
        })?;
        self.state.save_logo(&logo)
    }

    /// New invoices carry the company's name at their head again.
    pub fn remove_logo(&mut self) -> Result<()> {
        self.state.remove_logo()
    }

    // ---- import ----------------------------------------------------------

    /// Imports a file from disk. The file stays where it is.
    pub fn import_file(&mut self, path: &Path) -> Result<Imported> {
        if fs::metadata(path)?.len() > MAX_FILE {
            return Ok(Imported::Unreadable {
                reason: "Die Datei ist größer als 100 MB.".into(),
            });
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.import_bytes(&name, fs::read(path)?)
    }

    /// Imports a file's bytes through intake: archived unchanged, checked,
    /// assigned and, when the rules are sure, booked.
    pub fn import_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<Imported> {
        let reading = match Reading::of(&bytes, self.zugferd.as_ref()) {
            Ok(r) => r,
            Err(p) => return Ok(Imported::Unreadable { reason: p.text }),
        };
        // Also when another source put the same file.
        let sha = Sha256::of(&bytes);
        if let Some(d) = self.vault().documents().find(|d| d.sha256 == sha) {
            return Ok(Imported::AlreadyThere { id: d.guid });
        }
        let outcome = self.intake.put(
            UPLOAD,
            intake::Put {
                source_ref: format!("sha256:{sha}"),
                original: bytes,
                doc_type: None,
                fields: Fields::new(),
                media_type: reading.container.media_type().into(),
                filename: Some(name.into()).filter(|n: &String| !n.is_empty()),
                posting: None,
            },
        )?;
        let id = match outcome {
            PutOutcome::Filed { guid, .. } | PutOutcome::Inbox { guid, .. } => guid,
            PutOutcome::Existing { guid } => return Ok(Imported::AlreadyThere { id: guid }),
            PutOutcome::Rejected { reason } => return Ok(Imported::Unreadable { reason }),
        };
        self.save()?;
        let d = self.document(id)?;
        Ok(if is_e_invoice(d) {
            Imported::EInvoice { id }
        } else {
            Imported::NotEInvoice {
                id,
                reason: d.inbox.clone().unwrap_or_default(),
            }
        })
    }

    // ---- reading ---------------------------------------------------------

    pub(crate) fn document(&self, id: InvoiceId) -> Result<&Document> {
        self.vault()
            .document(id)
            .filter(|d| direction(d).is_some())
            .ok_or(Error::NoInvoice)
    }

    pub(crate) fn row(&self, d: &Document, books: &Books) -> Option<InvoiceRow> {
        let direction = direction(d)?;
        let f = &d.fields;
        let postings = books.postings_of(d.guid);
        let status = if self.desk.set_aside.contains(&d.guid) {
            Status::SetAside
        } else if d.inbox.is_some() {
            Status::Review
        } else if postings.is_empty() {
            Status::Filed
        } else if postings
            .iter()
            .all(|p| books.ledger.is_locked(Period::of(p.date)))
        {
            Status::Locked
        } else {
            Status::Booked
        };
        let amount_due = self.amount_due(d);
        let mut rest = amount_due.map(|a| a.abs());
        let mut paid = self.desk.paid.get(&d.guid).copied();
        if let (Some(rest), Some((settled, day))) = (&mut rest, self.settled(d.guid)) {
            *rest = (*rest - settled).max(Decimal::ZERO);
            if rest.is_zero() {
                paid = paid.or(Some(day));
            }
        }
        if paid.is_some() {
            rest = rest.map(|_| Decimal::ZERO);
        }
        let mut row = InvoiceRow {
            id: d.guid,
            direction,
            kind: InvoiceKind::of(&string(f, "type_code").unwrap_or_default()),
            number: string(f, "invoice_number"),
            date: date(f, "invoice_date"),
            due_date: date(f, "due_date"),
            partner: string(
                f,
                match direction {
                    Direction::Incoming => "seller_name",
                    Direction::Outgoing => "buyer_name",
                },
            ),
            net: amount(f, "net_total"),
            vat: amount(f, "vat_total"),
            gross: amount(f, "gross_total"),
            amount_due,
            currency: money(f, "gross_total").map(|m| m.currency.clone()),
            e_invoice: is_e_invoice(d),
            format: stored_profile(f).map(|p| format_label(&p, container(d))),
            status,
            cancelled_by: self.cancelled_by(d.guid),
            cancels: d
                .provenance
                .source_ref
                .as_deref()
                .filter(|_| d.provenance.source == ISSUE)
                .and_then(|r| r.strip_prefix(CANCEL)?.parse().ok()),
            duplicate_of: self.first_copy(d),
            paid,
            open: false,
            rest,
            suggested: self.suggested(d).map(Box::new),
            file_name: d.provenance.original_name.clone(),
            received_at: d.provenance.received_at,
        };
        row.open = paid.is_none() && row.payable();
        Some(row)
    }

    fn amount_due(&self, d: &Document) -> Option<Decimal> {
        let gross = amount(&d.fields, "gross_total")?;
        // Earlier versions did not store it.
        let due = amount(&d.fields, "amount_due").or_else(|| self.due_in_file(d));
        Some(due.unwrap_or(gross))
    }

    fn due_in_file(&self, d: &Document) -> Option<Decimal> {
        *self
            .dues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(d.sha256)
            .or_insert_with(|| {
                let original = self.vault().original(d.guid).ok()?;
                let reading = Reading::of(&original, self.zugferd.as_ref()).ok()?;
                Some(reading.invoice?.totals.amount_due)
            })
    }

    /// The invoice `d` seems to be a copy of, while it waits.
    fn first_copy(&self, d: &Document) -> Option<InvoiceId> {
        d.inbox.as_ref()?;
        let of = number_key(&d.doc_type, &d.fields);
        let same = self.vault().documents().filter(|o| {
            o.sha256 == d.sha256
                || (of.is_some()
                    && of == number_key(&o.doc_type, &o.fields)
                    && !self.desk.set_aside.contains(&o.guid))
        });
        // What is booked is the first one, whenever it came.
        let first = same.min_by_key(|o| (o.inbox.is_some(), o.provenance.received_at))?;
        Some(first.guid).filter(|id| *id != d.guid)
    }

    pub(crate) fn cancelled_by(&self, id: InvoiceId) -> Option<InvoiceId> {
        self.vault().find_by_source(ISSUE, &format!("{CANCEL}{id}"))
    }

    /// The invoices that match, newest first.
    #[must_use]
    pub fn invoices(&self, filter: &Filter) -> Vec<InvoiceRow> {
        let books = self.accounting.books();
        let mut rows: Vec<InvoiceRow> = self
            .vault()
            .documents()
            .filter_map(|d| self.row(d, &books))
            .filter(|r| filter.matches(r))
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse((r.day(), r.received_at)));
        rows
    }

    /// One invoice in full, checked.
    pub fn invoice(&self, id: InvoiceId) -> Result<InvoiceDetail> {
        let d = self.document(id)?;
        let original = self.vault().original(id)?;
        let reading = Reading::of(&original, self.zugferd.as_ref())
            .map_err(|p| Error::Damaged(p.original))?;
        let check = self
            .checks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(d.sha256)
            .or_insert_with(|| check::check(&reading))
            .clone();
        let books = self.accounting.books();
        let row = self.row(d, &books).ok_or(Error::NoInvoice)?;
        let mut why = match (&d.inbox, books.reviews.get(&id.uuid())) {
            (None, _) => Vec::new(),
            (Some(_), Some(review)) => review.reasons.iter().map(reasons::german).collect(),
            (Some(text), None) => vec![reasons::inbox(text)],
        };
        // Comes first, whatever else is the matter with the file.
        if let Some(first) = row.duplicate_of {
            let twice = if self.document(first)?.sha256 == d.sha256 {
                reasons::DUPLICATE.into()
            } else {
                let text = |s: &Option<String>| s.clone().unwrap_or_default();
                reasons::same_number(&text(&row.partner), &text(&row.number))
            };
            let twice = reasons::inbox(&twice);
            why.retain(|r| *r != twice);
            why.insert(0, twice);
        }
        Ok(InvoiceDetail {
            row,
            reasons: why,
            check,
            content: reading.invoice.as_ref().map(Content::from),
            file: FileInfo {
                name: file_name(d),
                media_type: d.media_type.clone(),
                size: d.size,
                sha256: d.sha256.hex(),
                keep_until: self.vault().keep_until(id)?,
            },
        })
    }

    /// Notes the day an invoice was paid; `None` makes it open again. Only a
    /// note for the owner: it books nothing.
    pub fn set_paid(&mut self, id: InvoiceId, day: Option<NaiveDate>) -> Result<()> {
        let row = self.row(self.document(id)?, &self.accounting.books());
        let Some(day) = day else {
            if self.settled(id).is_some() {
                return Err(Error::Refused(
                    "Die Rechnung ist über Ihr Bankkonto bezahlt. Bitte die Zuordnung der Zahlung aufheben."
                        .into(),
                ));
            }
            self.desk.paid.remove(&id);
            return self.save();
        };
        if !row.is_some_and(|r| r.payable()) {
            return Err(Error::Refused(
                "Bei dieser Rechnung ist nichts zu bezahlen.".into(),
            ));
        }
        if day > Local::now().date_naive() {
            return Err(Error::Invalid(vec![FieldProblem::new(
                "paid",
                "Der Tag liegt in der Zukunft.",
            )]));
        }
        self.desk.paid.insert(id, day);
        self.save()
    }

    /// The archived original, byte for byte, checked against its SHA-256.
    pub fn original(&self, id: InvoiceId) -> Result<Vec<u8>> {
        self.document(id)?;
        Ok(self.vault().original(id)?)
    }

    /// Writes the archived original to `path`.
    pub fn export_original(&self, id: InvoiceId, path: &Path) -> Result<()> {
        Ok(write_atomic(path, &self.original(id)?)?)
    }
}

/// The name to export a document under.
pub(crate) fn file_name(d: &Document) -> String {
    if let Some(n) = &d.provenance.original_name {
        return n.clone();
    }
    let number: String = string(&d.fields, "invoice_number")
        .unwrap_or_else(|| d.guid.to_string())
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let ext = match container(d) {
        Container::Pdf => "pdf",
        Container::Xml => "xml",
    };
    format!("{number}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FixedKeyStore;

    /// Documents stored before the amount due was still say it.
    #[test]
    fn the_amount_due_is_read_from_the_file_when_it_was_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(dir.path(), &FixedKeyStore::new([7; 32])).unwrap();
        let xml = include_str!(
            "../../pack-de/fixtures/kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml"
        );
        let xml = xml.replace(
            "<ram:DuePayableAmount>336.9<",
            "<ram:TotalPrepaidAmount>300</ram:TotalPrepaidAmount><ram:DuePayableAmount>36.9<",
        );
        let id = ws.import_bytes("a.xml", xml.into()).unwrap().id().unwrap();
        let mut d = ws.document(id).unwrap().clone();
        let stored = d.fields.remove("amount_due");
        assert!(stored.is_some());
        assert_eq!(ws.amount_due(&d), Some(Decimal::new(369, 1)));
        d.fields.remove("gross_total");
        assert_eq!(ws.amount_due(&d), None);
    }
}
