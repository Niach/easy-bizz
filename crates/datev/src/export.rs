//! What every EXTF writer shares: the client settings, the header line,
//! records driven by the field spec, the written file and its warnings.

use accounting::ChartId;
use accounting::posting::AccountNumber;
use chrono::{Datelike, NaiveDate, NaiveDateTime};

use crate::csv;
use crate::spec::{Format, HEADER_FIELDS, HEADER_VERSION, header_spec};

/// The client (Mandant) a file is for, and who writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Beraternummer, 1001–9999999.
    pub berater: u32,
    /// Mandantennummer, 1–99999.
    pub mandant: u32,
    /// The month the fiscal year starts in (WJ-Beginn), 1–12.
    pub fiscal_year_start: u32,
    /// Sachkontenlänge, 4–8; personal accounts have one digit more. Must
    /// match the client's setting in DATEV.
    pub sachkontenlaenge: u8,
    /// The chart (header field 27, "03" for SKR03).
    pub chart: ChartId,
    /// When the file is created (header field 6).
    pub created_at: NaiveDateTime,
    /// Herkunft (header field 8), two letters or digits. DATEV's example
    /// writes `RE`.
    pub origin: String,
    /// Exportiert von (header field 9), at most 25 characters.
    pub exported_by: String,
    /// Diktatkürzel (header field 18): empty or two capitals.
    pub dictation: String,
}

impl Settings {
    /// Settings for `berater`/`mandant` with SKR03, Sachkontenlänge 4, a
    /// fiscal year starting in January, Herkunft `RE`, exported by
    /// `easybizz` (DATEV allows word characters only).
    pub fn new(berater: u32, mandant: u32, created_at: NaiveDateTime) -> Self {
        Settings {
            berater,
            mandant,
            fiscal_year_start: 1,
            sachkontenlaenge: 4,
            chart: ChartId::Skr03,
            created_at,
            origin: "RE".into(),
            exported_by: "easybizz".into(),
            dictation: String::new(),
        }
    }

    /// Checks the settings against the header's ranges.
    pub fn check(&self) -> Result<(), ExportError> {
        let bad = |what: &str| Err(ExportError::Settings(what.to_owned()));
        if !(1001..=9_999_999).contains(&self.berater) {
            return bad("Beraternummer must be 1001–9999999");
        }
        if !(1..=99_999).contains(&self.mandant) {
            return bad("Mandantennummer must be 1–99999");
        }
        if !(1..=12).contains(&self.fiscal_year_start) {
            return bad("the fiscal year must start in month 1–12");
        }
        if !(4..=8).contains(&self.sachkontenlaenge) {
            return bad("Sachkontenlänge must be 4–8");
        }
        if !(2000..=2099).contains(&self.created_at.year()) {
            return bad("the creation time must be in 2000–2099");
        }
        if self.origin.len() > 2 || !self.origin.chars().all(|c| c.is_ascii_alphanumeric()) {
            return bad("Herkunft must be at most two letters or digits");
        }
        if self.exported_by.chars().count() > 25 || self.exported_by.chars().any(|c| !ok_text(c)) {
            return bad("Exportiert von must be at most 25 characters without control characters");
        }
        if !(self.dictation.is_empty()
            || (self.dictation.len() == 2
                && self.dictation.chars().all(|c| c.is_ascii_uppercase())))
        {
            return bad("Diktatkürzel must be empty or two capital letters");
        }
        Ok(())
    }

    /// The first day of the fiscal year containing `date` (WJ-Beginn).
    pub fn fiscal_year_of(&self, date: NaiveDate) -> NaiveDate {
        let year = if date.month() >= self.fiscal_year_start {
            date.year()
        } else {
            date.year() - 1
        };
        NaiveDate::from_ymd_opt(year, self.fiscal_year_start, 1).expect("checked month")
    }

    /// The longest personal account: Sachkontenlänge + 1 digits.
    pub fn max_account_digits(&self) -> usize {
        usize::from(self.sachkontenlaenge) + 1
    }

    pub(crate) fn check_account(&self, account: AccountNumber) -> Result<(), ExportError> {
        if account == 0 || digits(account) > self.max_account_digits() {
            return Err(ExportError::Account {
                account,
                max_digits: self.max_account_digits(),
            });
        }
        Ok(())
    }
}

fn ok_text(c: char) -> bool {
    !c.is_control() && csv::is_cp1252(c)
}

/// The number of decimal digits of `n`.
pub fn digits(n: AccountNumber) -> usize {
    n.checked_ilog10().map_or(1, |l| l as usize + 1)
}

/// The SKR code of header field 27.
fn chart_code(chart: ChartId) -> &'static str {
    match chart {
        ChartId::Skr03 => "03",
        ChartId::Skr04 => "04",
    }
}

/// Why a file cannot be written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExportError {
    /// The settings are out of DATEV's ranges.
    #[error("settings: {0}")]
    Settings(String),
    /// An account number is longer than the Sachkontenlänge allows.
    #[error("account {account} has more than {max_digits} digits")]
    Account {
        /// The account.
        account: AccountNumber,
        /// The longest allowed.
        max_digits: usize,
    },
    /// A posting is invalid.
    #[error("posting {id}: {error}")]
    Posting {
        /// Its id.
        id: accounting::PostingId,
        /// What is wrong.
        error: accounting::PostingError,
    },
    /// A batch crosses a fiscal year: the Belegdatum carries no year, so a
    /// file holds one fiscal year only.
    #[error("{0}")]
    FiscalYear(String),
    /// A master-data row is invalid.
    #[error("{0}")]
    MasterData(String),
    /// A document cannot go into the Beleg-ZIP.
    #[error("document {guid}: {message}")]
    Document {
        /// The document.
        guid: uuid::Uuid,
        /// What is wrong.
        message: String,
    },
    /// The Beleg-ZIP as a whole breaks a limit.
    #[error("Beleg-ZIP: {0}")]
    Package(String),
}

/// Something the writer changed to fit DATEV, for the owner to review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportWarning {
    /// The data line (from 3; lines 1–2 are header and column names).
    pub line: usize,
    /// The field number.
    pub field: usize,
    /// What happened.
    pub message: String,
}

/// A written DATEV-Format file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtfFile {
    /// Which format.
    pub format: Format,
    /// The file name, `EXTF_…csv` as DATEV requires.
    pub file_name: String,
    /// The bytes: Windows-1252, CR/LF.
    pub bytes: Vec<u8>,
    /// What had to be adapted.
    pub warnings: Vec<ExportWarning>,
}

/// The movement-data part of the header (fields 15–21), Buchungsstapel only.
pub(crate) struct Movement {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub label: String,
    pub locked: bool,
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y%m%d").to_string()
}

/// The header line (with CR/LF) of `format`.
pub(crate) fn header_line(
    format: Format,
    settings: &Settings,
    fiscal_year: NaiveDate,
    movement: Option<&Movement>,
) -> String {
    let created = settings.created_at.format("%Y%m%d%H%M%S%3f").to_string();
    let mut v: Vec<String> = vec![String::new(); HEADER_FIELDS];
    let mut set = |n: usize, s: String| v[n - 1] = s;
    set(1, "EXTF".into());
    set(2, HEADER_VERSION.to_string());
    set(3, format.category().to_string());
    set(4, format.name().into());
    set(5, format.version().to_string());
    set(6, created);
    set(8, settings.origin.clone());
    set(9, settings.exported_by.clone());
    set(11, settings.berater.to_string());
    set(12, settings.mandant.to_string());
    set(13, ymd(fiscal_year));
    set(14, settings.sachkontenlaenge.to_string());
    if let Some(m) = movement {
        set(15, ymd(m.from));
        set(16, ymd(m.to));
        set(17, m.label.clone());
        set(18, settings.dictation.clone());
        set(19, "1".into());
        set(20, "0".into());
        set(21, if m.locked { "1" } else { "0" }.into());
        set(22, "EUR".into());
    }
    set(27, chart_code(settings.chart).into());
    let fields: Vec<String> = header_spec()
        .fields
        .iter()
        .zip(v)
        .map(|(spec, value)| {
            if spec.quoted {
                csv::quote(&value)
            } else {
                value
            }
        })
        .collect();
    csv::line(&fields)
}

/// The column-name line (with CR/LF) of `format`.
pub(crate) fn column_line(format: Format) -> String {
    let names: Vec<String> = format
        .spec()
        .fields
        .iter()
        .map(|f| f.column.clone())
        .collect();
    csv::line(&names)
}

/// One data line, filled by field number; quoting follows the spec.
pub(crate) struct Record {
    format: Format,
    line: usize,
    values: Vec<String>,
}

impl Record {
    pub fn new(format: Format, line: usize) -> Self {
        Record {
            format,
            line,
            values: vec![String::new(); format.spec().len()],
        }
    }

    /// Sets field `n` to a value that needs no cleaning (numbers, codes).
    pub fn set(&mut self, n: usize, value: impl Into<String>) {
        self.values[n - 1] = value.into();
    }

    /// Sets text field `n`, cleaned and cut to `max` characters; a change
    /// is reported in `warnings`.
    pub fn text(&mut self, n: usize, value: &str, max: usize, warnings: &mut Vec<ExportWarning>) {
        let (clean, changed) = csv::clean_text(value, max);
        if changed {
            warnings.push(ExportWarning {
                line: self.line,
                field: n,
                message: format!(
                    "{}: {value:?} written as {clean:?} (DATEV allows {max} characters of Windows-1252 without control characters)",
                    self.format.spec().field(n).column
                ),
            });
        }
        self.values[n - 1] = clean;
    }

    pub fn finish(self) -> String {
        let spec = self.format.spec();
        let fields: Vec<String> = spec
            .fields
            .iter()
            .zip(self.values)
            .map(|(f, v)| if f.quoted { csv::quote(&v) } else { v })
            .collect();
        csv::line(&fields)
    }
}

/// `EXTF_<name>_<berater>_<mandant>[_<suffix>].csv`.
pub(crate) fn file_name(format: Format, settings: &Settings, suffix: Option<&str>) -> String {
    let name = match format {
        Format::Buchungsstapel => "Buchungsstapel",
        Format::DebitorenKreditoren => "Debitoren_Kreditoren",
        Format::Kontenbeschriftungen => "Kontenbeschriftungen",
    };
    match suffix {
        Some(s) => format!(
            "EXTF_{name}_{}_{}_{s}.csv",
            settings.berater, settings.mandant
        ),
        None => format!("EXTF_{name}_{}_{}.csv", settings.berater, settings.mandant),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        let at = NaiveDate::from_ymd_opt(2024, 1, 30)
            .unwrap()
            .and_hms_milli_opt(14, 4, 40, 439)
            .unwrap();
        let mut s = Settings::new(29098, 55003, at);
        s.dictation = "WD".into();
        s
    }

    #[test]
    fn header_matches_datevs_example() {
        // DATEV's example header (DATEV-Format › Header) with its own values.
        let m = Movement {
            from: NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            to: NaiveDate::from_ymd_opt(2024, 8, 31).unwrap(),
            label: "Buchungsstapel".into(),
            locked: false,
        };
        let mut s = settings();
        s.exported_by = String::new();
        let line = header_line(
            Format::Buchungsstapel,
            &s,
            NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            Some(&m),
        );
        assert_eq!(line.trim_end(), header_spec().examples[0]);
    }

    #[test]
    fn master_data_header_matches_datevs_example() {
        let mut s = settings();
        s.exported_by = String::new();
        s.created_at = NaiveDate::from_ymd_opt(2024, 1, 30)
            .unwrap()
            .and_hms_milli_opt(14, 6, 59, 583)
            .unwrap();
        let line = header_line(
            Format::DebitorenKreditoren,
            &s,
            NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            None,
        );
        assert_eq!(line.trim_end(), header_spec().examples[1]);
    }

    #[test]
    fn fiscal_year_and_digits() {
        let mut s = settings();
        let d = NaiveDate::from_ymd_opt(2026, 3, 5).unwrap();
        assert_eq!(
            s.fiscal_year_of(d),
            NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()
        );
        s.fiscal_year_start = 7;
        assert_eq!(
            s.fiscal_year_of(d),
            NaiveDate::from_ymd_opt(2025, 7, 1).unwrap()
        );
        assert_eq!(digits(70000), 5);
        assert_eq!(digits(9), 1);
        assert!(s.check_account(70000).is_ok());
        assert!(s.check_account(100000).is_err());
        assert!(settings().check().is_ok());
    }
}
