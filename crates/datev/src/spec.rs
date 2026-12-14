//! DATEV's field specifications as data (`spec/*.json`, embedded).
//!
//! Each file names its sources and holds, per field, what an importer needs:
//! number, name, type, length, whether it is required, and our own pattern
//! for its values. `spec/README.md` lists what could not be verified.

use std::sync::OnceLock;

use regex::Regex;
use serde::Deserialize;

const HEADER_JSON: &str = include_str!("../spec/header-v700.json");
const BUCHUNGSSTAPEL_JSON: &str = include_str!("../spec/buchungsstapel-v13.json");
const DEBITOREN_KREDITOREN_JSON: &str = include_str!("../spec/debitoren-kreditoren-v5.json");
const KONTENBESCHRIFTUNGEN_JSON: &str = include_str!("../spec/kontenbeschriftungen-v3.json");

/// The header version of the DATEV-Format (field 2 of the header line).
pub const HEADER_VERSION: u16 = 700;

/// The DATEV-Format files easy-bizz writes and validates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// Buchungsstapel, category 21, version 13.
    Buchungsstapel,
    /// Debitoren/Kreditoren, category 16, version 5.
    DebitorenKreditoren,
    /// Kontenbeschriftungen (Sachkontenbeschriftungen), category 20,
    /// version 3.
    Kontenbeschriftungen,
}

impl Format {
    /// Every format.
    pub const ALL: [Format; 3] = [
        Format::Buchungsstapel,
        Format::DebitorenKreditoren,
        Format::Kontenbeschriftungen,
    ];

    /// The field specification.
    pub fn spec(self) -> &'static FormatSpec {
        static BS: OnceLock<FormatSpec> = OnceLock::new();
        static DK: OnceLock<FormatSpec> = OnceLock::new();
        static KB: OnceLock<FormatSpec> = OnceLock::new();
        let (cell, json) = match self {
            Format::Buchungsstapel => (&BS, BUCHUNGSSTAPEL_JSON),
            Format::DebitorenKreditoren => (&DK, DEBITOREN_KREDITOREN_JSON),
            Format::Kontenbeschriftungen => (&KB, KONTENBESCHRIFTUNGEN_JSON),
        };
        cell.get_or_init(|| FormatSpec::parse(json))
    }

    /// Format category (header field 3).
    pub fn category(self) -> u16 {
        self.spec().category
    }

    /// Format name (header field 4).
    pub fn name(self) -> &'static str {
        &self.spec().format
    }

    /// Format version (header field 5).
    pub fn version(self) -> u16 {
        self.spec().version
    }

    /// The format with this category, if easy-bizz knows it.
    pub fn from_category(category: u16) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.category() == category)
    }

    /// Whether the format carries Bewegungsdaten (postings): only then are
    /// header fields 15–22 filled.
    pub fn is_movement(self) -> bool {
        self == Format::Buchungsstapel
    }
}

/// The type of a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum FieldType {
    /// An amount with decimal comma.
    Betrag,
    /// Text, quoted in the file.
    Text,
    /// A number (possibly with decimal comma).
    Zahl,
    /// A date (TTMM or TTMMJJJJ).
    Datum,
    /// An account number.
    Konto,
}

/// One column of a format.
#[derive(Debug, Deserialize)]
pub struct FieldSpec {
    /// Field number, from 1.
    pub number: usize,
    /// The column name as DATEV writes it in the column line.
    pub column: String,
    /// Whether the value is a quoted text field.
    pub quoted: bool,
    /// The type.
    #[serde(rename = "type")]
    pub kind: FieldType,
    /// The length; for a number, of its integer part.
    pub length: usize,
    /// The decimals.
    pub decimals: u8,
    /// Whether DATEV requires the field.
    pub required: bool,
    /// The expression checked against the unquoted value; empty for none.
    pub pattern: String,
    /// Whether an all-zero value is refused.
    #[serde(default)]
    pub nonzero: bool,
    /// Other names the column goes by.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// A remark on the field.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(skip)]
    regex: OnceLock<Option<Regex>>,
}

impl FieldSpec {
    /// The compiled `pattern`, `None` when the field has none.
    pub fn regex(&self) -> Option<&Regex> {
        self.regex
            .get_or_init(|| {
                (!self.pattern.is_empty()).then(|| {
                    Regex::new(&self.pattern).unwrap_or_else(|e| {
                        panic!(
                            "spec pattern of field {} does not compile: {e}",
                            self.number
                        )
                    })
                })
            })
            .as_ref()
    }

    /// Whether `name` names this column, by any of its names.
    pub fn matches_column(&self, name: &str) -> bool {
        let n = normalize_column(name);
        std::iter::once(&self.column)
            .chain(&self.aliases)
            .any(|c| normalize_column(c) == n)
    }
}

fn normalize_column(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// A cited source.
#[derive(Debug, Clone, Deserialize)]
pub struct Source {
    /// What it is.
    pub title: String,
    /// Where it is published.
    pub url: String,
}

/// The field specification of one format.
#[derive(Debug, Deserialize)]
pub struct FormatSpec {
    /// Format name (header field 4).
    pub format: String,
    /// Format category (header field 3).
    pub category: u16,
    /// Format version (header field 5).
    pub version: u16,
    /// Header version (header field 2).
    pub header_version: u16,
    /// Where the data comes from.
    pub sources: Vec<Source>,
    /// When the sources were read.
    pub retrieved: String,
    /// Remarks.
    #[serde(default)]
    pub notes: Vec<String>,
    /// What could not be verified.
    #[serde(default)]
    pub unverified: Vec<String>,
    /// The columns, in order.
    pub fields: Vec<FieldSpec>,
}

impl FormatSpec {
    fn parse(json: &str) -> FormatSpec {
        let spec: FormatSpec = serde_json::from_str(json).expect("embedded spec parses");
        for (i, f) in spec.fields.iter().enumerate() {
            assert_eq!(f.number, i + 1, "{}: fields out of order", spec.format);
        }
        spec
    }

    /// Field `number` (from 1).
    pub fn field(&self, number: usize) -> &FieldSpec {
        &self.fields[number - 1]
    }

    /// The number of columns.
    pub fn len(&self) -> usize {
        self.fields.len()
    }

    /// Whether the format has no columns (never).
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

/// One field of the header line.
#[derive(Debug, Deserialize)]
pub struct HeaderField {
    /// Field number, from 1.
    pub number: usize,
    /// DATEV's name.
    pub name: String,
    /// Whether the value is quoted.
    pub quoted: bool,
    /// The expression checked against the unquoted value.
    pub pattern: String,
    /// A reserved or empty field.
    #[serde(default)]
    pub reserved: bool,
    /// A remark on the field.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(skip)]
    regex: OnceLock<Regex>,
}

impl HeaderField {
    /// The compiled `pattern`.
    pub fn regex(&self) -> &Regex {
        self.regex.get_or_init(|| {
            Regex::new(&self.pattern).unwrap_or_else(|e| {
                panic!(
                    "header pattern of field {} does not compile: {e}",
                    self.number
                )
            })
        })
    }
}

/// The header line specification (version 700).
#[derive(Debug, Deserialize)]
pub struct HeaderSpec {
    /// The header version.
    pub header_version: u16,
    /// Where the data comes from.
    pub sources: Vec<Source>,
    /// Two sample header lines: a Buchungsstapel and master data.
    pub examples: Vec<String>,
    /// Remarks.
    #[serde(default)]
    pub notes: Vec<String>,
    /// The 31 fields.
    pub fields: Vec<HeaderField>,
}

/// The header line specification.
pub fn header_spec() -> &'static HeaderSpec {
    static H: OnceLock<HeaderSpec> = OnceLock::new();
    H.get_or_init(|| {
        let spec: HeaderSpec = serde_json::from_str(HEADER_JSON).expect("embedded spec parses");
        assert_eq!(spec.fields.len(), HEADER_FIELDS);
        spec
    })
}

/// The number of header fields.
pub const HEADER_FIELDS: usize = 31;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_load_and_patterns_compile() {
        for f in Format::ALL {
            let spec = f.spec();
            for field in &spec.fields {
                field.regex();
            }
        }
        for field in &header_spec().fields {
            field.regex();
        }
        assert_eq!(Format::Buchungsstapel.spec().len(), 125);
        assert_eq!(Format::DebitorenKreditoren.spec().len(), 254);
        assert_eq!(Format::Kontenbeschriftungen.spec().len(), 4);
    }

    #[test]
    fn categories() {
        assert_eq!(Format::from_category(21), Some(Format::Buchungsstapel));
        assert_eq!(Format::Buchungsstapel.version(), 13);
        assert_eq!(Format::DebitorenKreditoren.category(), 16);
        assert_eq!(Format::Kontenbeschriftungen.name(), "Kontenbeschriftungen");
    }
}
