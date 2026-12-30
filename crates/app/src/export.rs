//! The DATEV export of a month: the Buchungsstapel and the master data as
//! EXTF files and the documents as Beleg-ZIP, validated, then the month is
//! locked (festgeschrieben).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use accounting::{Party, Period};
use chrono::{DateTime, Local, NaiveDateTime, Utc};
use datev::{DocumentFile, PackageSettings};
use serde::{Deserialize, Serialize};
use vault::Guid;

use crate::closings::{ClosingRow, ClosingState, is_closing, text};
use crate::error::{Error, Result};
use crate::reading::Reading;
use crate::state::write_atomic;
use crate::view::{Direction, InvoiceRow, Status};
use crate::workspace::{Workspace, direction};

/// An export that was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportRecord {
    /// The month.
    pub month: Period,
    /// When.
    pub at: DateTime<Utc>,
    /// The files written.
    pub files: Vec<PathBuf>,
    /// How many postings.
    pub postings: usize,
    /// How many documents.
    pub documents: usize,
    /// What was adapted to fit DATEV's format, or deserves a look.
    pub warnings: Vec<String>,
}

/// A month of the books.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Month {
    /// The month.
    pub month: Period,
    /// How many postings.
    pub postings: usize,
    /// The invoices of the month that still wait for the owner; they must be
    /// booked or set aside before the export.
    pub open: Vec<InvoiceRow>,
    /// The same for the daily closings of a till.
    pub open_closings: Vec<ClosingRow>,
    /// When it was locked, in local time.
    pub locked_at: Option<NaiveDateTime>,
    /// The last export.
    pub export: Option<ExportRecord>,
}

const NO_NUMBERS: &str = "In den Einstellungen fehlen die Beraternummer und die Mandantennummer. Ihr Steuerberater kennt sie.";
const NO_POSTINGS: &str = "In diesem Monat gibt es keine Buchungen.";

fn datev_error(e: &datev::ExportError) -> Error {
    Error::Refused(format!("Der DATEV-Export ist nicht möglich: {e}"))
}

/// Refuses a file DATEV would refuse.
fn require_ok(what: &str, report: &datev::Report) -> Result<()> {
    let errors: Vec<String> = report.errors().map(ToString::to_string).collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::Refused(format!(
            "Die Prüfung der DATEV-Datei {what} hat Fehler gefunden: {}",
            errors.join("; ")
        )))
    }
}

impl Workspace {
    /// The months with postings or waiting invoices, newest first.
    #[must_use]
    pub fn months(&self) -> Vec<Month> {
        let waiting = self.invoices(&crate::Filter {
            status: Some(Status::Review),
            ..Default::default()
        });
        let mut closings = self.closings(None);
        closings.retain(|c| c.state == ClosingState::Waiting);
        let day = |r: &InvoiceRow| r.date.unwrap_or_else(|| r.received_at.date_naive());
        let books = self.accounting.books();
        let months: BTreeSet<Period> = books
            .ledger
            .batches()
            .map(|b| b.period())
            .chain(waiting.iter().map(|r| Period::of(day(r))))
            .chain(closings.iter().map(|c| Period::of(c.date)))
            .collect();
        months
            .into_iter()
            .rev()
            .map(|month| {
                let batch = books.ledger.batch(month);
                Month {
                    month,
                    postings: batch.map_or(0, |b| b.postings().len()),
                    open: waiting
                        .iter()
                        .filter(|r| month.contains(day(r)))
                        .cloned()
                        .collect(),
                    open_closings: closings
                        .iter()
                        .filter(|c| month.contains(c.date))
                        .cloned()
                        .collect(),
                    locked_at: batch.and_then(|b| b.locked_at()),
                    export: self
                        .desk
                        .exports
                        .iter()
                        .rfind(|e| e.month == month)
                        .cloned(),
                }
            })
            .collect()
    }

    /// What must be done before a month can be exported, as German sentences;
    /// empty if nothing.
    #[must_use]
    pub fn export_blockers(&self, month: Period) -> Vec<String> {
        let mut out = Vec::new();
        let d = &self.settings.datev;
        if d.consultant.is_none() || d.client.is_none() {
            out.push(NO_NUMBERS.into());
        }
        let m = self.months().into_iter().find(|m| m.month == month);
        if m.as_ref().is_none_or(|m| m.postings == 0) {
            out.push(NO_POSTINGS.into());
        }
        // Nothing waits for a month that is locked already.
        let m = m.filter(|m| m.locked_at.is_none());
        let count = |open: fn(&Month) -> usize| m.as_ref().map_or(0, open);
        match count(|m| m.open_closings.len()) {
            0 => {}
            1 => out.push("Ein Tagesabschluss dieses Monats wartet noch auf Ihre Prüfung.".into()),
            n => out.push(format!(
                "{n} Tagesabschlüsse dieses Monats warten noch auf Ihre Prüfung."
            )),
        }
        match count(|m| m.open.len()) {
            0 => {}
            1 => out.push("Eine Rechnung dieses Monats wartet noch auf Ihre Prüfung.".into()),
            n => out.push(format!(
                "{n} Rechnungen dieses Monats warten noch auf Ihre Prüfung."
            )),
        }
        out
    }

    /// Exports a month for the tax adviser into `dir` and locks it: from then
    /// on corrections are booked in a later month. Files that fail DATEV's
    /// checks are not written and nothing is locked. A locked month can be
    /// exported again.
    pub fn datev_export(&mut self, month: Period, dir: &Path) -> Result<ExportRecord> {
        if let Some(problem) = self.export_blockers(month).into_iter().next() {
            return Err(Error::Refused(problem));
        }
        let d = &self.settings.datev;
        let (Some(consultant), Some(client)) = (d.consultant, d.client) else {
            return Err(Error::Refused(NO_NUMBERS.into()));
        };
        let now = Local::now().naive_local();
        let mut settings = datev::Settings::new(consultant, client, now);
        settings.fiscal_year_start = d.fiscal_year_start;
        settings.chart = d.chart;
        settings.exported_by = "easy-bizz".into();

        // The batch goes out locked; ours is locked once the files are there.
        let (ledger, accounts) = {
            let books = self.accounting.books();
            let mut ledger = books.ledger.clone();
            ledger.lock(month, now);
            (ledger, books.parties.accounts().to_vec())
        };
        let batch = ledger
            .batch(month)
            .filter(|b| !b.postings().is_empty())
            .ok_or_else(|| Error::Refused(NO_POSTINGS.into()))?;
        let postings = batch.postings().len();

        let sources: BTreeSet<_> = batch.postings().iter().map(|p| p.source_document).collect();
        let mut addresses: BTreeMap<u32, Party> = BTreeMap::new();
        let mut documents = Vec::new();
        for source in sources {
            let id: Guid = source
                .to_string()
                .parse()
                .map_err(|_| Error::Damaged(format!("document {source}")))?;
            let doc = self.vault().document(id).ok_or(Error::NoInvoice)?;
            let direction = direction(doc);
            let mut bytes = self.vault().original(id)?;
            let mut filename = crate::workspace::file_name(doc);
            if is_closing(doc)
                && let Some(closing) = self.closing_data(doc)
            {
                bytes = text(&closing).into_bytes();
                filename = filename.replace(".json", ".txt");
            }
            if let (Some(direction), Some(invoice)) = (
                direction,
                Reading::of(&bytes, self.zugferd.as_ref())
                    .ok()
                    .and_then(|r| r.invoice),
            ) {
                let party = match direction {
                    Direction::Incoming => Party::from_seller(&invoice.seller),
                    Direction::Outgoing => Party::from_buyer(&invoice.buyer),
                };
                for p in batch
                    .postings()
                    .iter()
                    .filter(|p| p.source_document == source)
                {
                    addresses.insert(p.account, party.clone());
                }
            }
            documents.push(DocumentFile {
                guid: source,
                filename,
                bytes,
                direction,
            });
        }
        let used: BTreeSet<u32> = batch
            .postings()
            .iter()
            .flat_map(|p| [p.account, p.contra_account])
            .collect();
        let accounts: Vec<_> = accounts
            .into_iter()
            .filter(|a| used.contains(&a.number))
            .collect();

        let stapel = datev::buchungsstapel::write(batch, &settings).map_err(|e| datev_error(&e))?;
        let master = datev::master::debitoren_kreditoren(&accounts, &addresses, &settings)
            .map_err(|e| datev_error(&e))?;
        let package = datev::package::write(
            &documents,
            &PackageSettings {
                generating_system: "easy-bizz".into(),
                repository: datev::Repository {
                    category: "easy-bizz".into(),
                    folder: month.year.to_string(),
                    register: format!("{:02}", month.month),
                },
                created_at: now,
            },
        )
        .map_err(|e| datev_error(&e))?;

        // What we hand over must pass DATEV's own rules.
        let stapel_report = datev::validate_extf(&stapel.bytes);
        let master_report = datev::validate_extf(&master.bytes);
        let package_report = datev::validate_package(&package.zip);
        require_ok(&stapel.file_name, &stapel_report)?;
        require_ok(&master.file_name, &master_report)?;
        require_ok(&package.file_name, &package_report)?;
        let dangling = datev::check_beleglinks(&stapel_report, &package_report);
        if let Some(f) = dangling.first() {
            return Err(Error::Damaged(f.to_string()));
        }
        let warnings = [&stapel, &master]
            .iter()
            .flat_map(|f| f.warnings.iter().map(|w| w.message.clone()))
            .chain(
                [&stapel_report, &master_report, &package_report]
                    .iter()
                    .flat_map(|r| r.warnings().map(ToString::to_string)),
            )
            .collect();

        std::fs::create_dir_all(dir)?;
        let mut files = Vec::new();
        for (name, bytes) in [
            (&stapel.file_name, &stapel.bytes),
            (&master.file_name, &master.bytes),
            (&package.file_name, &package.zip),
        ] {
            let path = dir.join(name);
            write_atomic(&path, bytes)?;
            files.push(path);
        }
        let record = ExportRecord {
            month,
            at: Utc::now(),
            files,
            postings,
            documents: documents.len(),
            warnings,
        };
        self.accounting.books().ledger = ledger;
        self.desk.exports.push(record.clone());
        self.save()?;
        Ok(record)
    }
}
