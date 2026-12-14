//! The Beleg-ZIP: the documents behind the postings as a document package
//! for the DATEV XML-Schnittstelle online (`document.xml` version 6.0).
//!
//! easy-bizz writes the archive-only variant, where documents are stored
//! with a GUID so that postings can link to them: one `<document guid="…" processID="2">` per vault
//! document, one `<extension xsi:type="File">` per file (the e-invoice XML,
//! which is the original, and its PDF), and a `<repository>` folder. The
//! GUID ties the document to its posting: the Buchungsstapel's Beleglink
//! (`BEDI "<GUID>"`) holds the same one.
//!
//! Not the ledger (Belegsatzdatendatei) variant: a ledger file carries
//! booking data into Unternehmen online's Rechnungsbücher, which would book
//! every invoice a second time next to the EXTF Buchungsstapel. DATEV
//! recommends ledger over the older invoice format for sending structured
//! invoice data, which this package does not do. `processID="2"`
//! (archivierungsrelevant) files the documents in the folder instead of the
//! Posteingang, where the XSD warns they could be booked twice.
//!
//! Sources: <https://developer.datev.de/datev/platform/en/schnittstellenvorgaben/dxso>
//! and the XSD files linked there; see `spec/document-v060.json`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use accounting::Direction;
use chrono::NaiveDateTime;
use serde::Deserialize;
use uuid::Uuid;

use crate::beleglink::guid;
use crate::export::ExportError;
use crate::zip::ZipWriter;

const DOCUMENT_JSON: &str = include_str!("../spec/document-v060.json");

/// The limits and names of `document.xml`, from `spec/document-v060.json`.
#[derive(Debug, Deserialize)]
pub struct DocumentSpec {
    /// The schema version written.
    pub version: String,
    /// Its namespace.
    pub namespace: String,
    /// Its `xsi:schemaLocation`.
    pub schema_location: String,
    /// Accepted namespaces and their versions (4.0 and later).
    pub accepted_namespaces: std::collections::BTreeMap<String, String>,
    /// Documents per package.
    pub max_documents: usize,
    /// Files per document.
    pub max_extensions_per_document: usize,
    /// Bytes per package.
    pub max_package_bytes: usize,
    /// The package size DATEV recommends.
    pub recommended_package_bytes: usize,
    /// Bytes per file.
    pub max_file_bytes: usize,
    /// Allowed file extensions, lower case.
    pub file_types: Vec<String>,
}

/// The `document.xml` spec.
pub fn document_spec() -> &'static DocumentSpec {
    static S: OnceLock<DocumentSpec> = OnceLock::new();
    S.get_or_init(|| serde_json::from_str(DOCUMENT_JSON).expect("embedded spec parses"))
}

/// One file of a vault document. Files with the same GUID form one
/// document; pass the original (the e-invoice XML) first.
pub trait DocumentSource {
    /// The vault document's stable GUID (the Beleglink target).
    fn guid(&self) -> Uuid;
    /// The file's name; only its extension and an ASCII form of it are
    /// kept.
    fn filename(&self) -> &str;
    /// The file's bytes.
    fn bytes(&self) -> &[u8];
    /// Incoming or outgoing invoice, if the document is one (the
    /// document's `type`, Belegkreis).
    fn direction(&self) -> Option<Direction> {
        None
    }
}

/// A plain [`DocumentSource`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentFile {
    /// The vault GUID.
    pub guid: Uuid,
    /// The file name.
    pub filename: String,
    /// The bytes.
    pub bytes: Vec<u8>,
    /// Incoming or outgoing invoice.
    pub direction: Option<Direction>,
}

impl DocumentSource for DocumentFile {
    fn guid(&self) -> Uuid {
        self.guid
    }
    fn filename(&self) -> &str {
        &self.filename
    }
    fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    fn direction(&self) -> Option<Direction> {
        self.direction
    }
}

/// The three-level folder in Belege online (Kategorie, Ordner, Register),
/// each 1–30 characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// Level 1, Kategorie: DATEV recommends one constant name per
    /// generating system.
    pub category: String,
    /// Level 2, Ordner.
    pub folder: String,
    /// Level 3, Register.
    pub register: String,
}

/// How the package is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSettings {
    /// When it is created (`header/date`, ZIP time stamps).
    pub created_at: NaiveDateTime,
    /// `generatingSystem`, 1–40 characters.
    pub generating_system: String,
    /// Where Belege online files the documents.
    pub repository: Repository,
}

impl PackageSettings {
    /// Settings with generating system and Kategorie `easy-bizz`.
    pub fn new(created_at: NaiveDateTime, folder: &str, register: &str) -> Self {
        PackageSettings {
            created_at,
            generating_system: "easy-bizz".into(),
            repository: Repository {
                category: "easy-bizz".into(),
                folder: folder.into(),
                register: register.into(),
            },
        }
    }
}

/// One file as packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedFile {
    /// The document GUID.
    pub guid: Uuid,
    /// The name inside the ZIP.
    pub name: String,
}

/// A written Beleg-ZIP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BelegPackage {
    /// The ZIP file name.
    pub file_name: String,
    /// The ZIP.
    pub zip: Vec<u8>,
    /// Its `document.xml` (also inside the ZIP).
    pub document_xml: String,
    /// The packed files, in order.
    pub files: Vec<PackedFile>,
}

struct Doc<'a> {
    guid: Uuid,
    files: Vec<&'a dyn DocumentSource>,
}

/// Packs the documents: every file under an ASCII name
/// `<GUID>_<name>`, plus `document.xml`.
pub fn write<'a, S, I>(sources: I, settings: &PackageSettings) -> Result<BelegPackage, ExportError>
where
    S: DocumentSource + 'a,
    I: IntoIterator<Item = &'a S>,
{
    let spec = document_spec();
    check_settings(settings)?;
    let mut docs: Vec<Doc<'a>> = Vec::new();
    for s in sources {
        let g = s.guid();
        if g.is_nil() {
            return Err(ExportError::Package("a document has the nil GUID".into()));
        }
        match docs.iter_mut().find(|d| d.guid == g) {
            Some(d) => d.files.push(s),
            None => docs.push(Doc {
                guid: g,
                files: vec![s],
            }),
        }
    }
    if docs.is_empty() {
        return Err(ExportError::Package("no documents".into()));
    }
    if docs.len() > spec.max_documents {
        return Err(ExportError::Package(format!(
            "{} documents, DATEV takes at most {} per package",
            docs.len(),
            spec.max_documents
        )));
    }

    let mut names = BTreeSet::new();
    let mut files = Vec::new();
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    xml.push_str(&format!(
        "<archive xmlns=\"{}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:schemaLocation=\"{}\" version=\"{}\" generatingSystem=\"{}\">\n",
        spec.namespace,
        spec.schema_location,
        spec.version,
        escape(&settings.generating_system)
    ));
    xml.push_str("  <header>\n");
    xml.push_str(&format!(
        "    <date>{}</date>\n",
        settings.created_at.format("%Y-%m-%dT%H:%M:%S")
    ));
    xml.push_str("  </header>\n  <content>\n");
    let mut zip = ZipWriter::new(settings.created_at);
    let mut total = 0usize;
    for d in &docs {
        let fail = |message: String| ExportError::Document {
            guid: d.guid,
            message,
        };
        if d.files.len() > spec.max_extensions_per_document {
            return Err(fail(format!(
                "{} files, DATEV takes at most {} per document",
                d.files.len(),
                spec.max_extensions_per_document
            )));
        }
        let mut directions = Vec::new();
        for f in &d.files {
            if !directions.contains(&f.direction()) {
                directions.push(f.direction());
            }
        }
        let kind = match directions.as_slice() {
            [Some(Direction::Incoming)] => " type=\"1\"",
            [Some(Direction::Outgoing)] => " type=\"2\"",
            [None] => "",
            _ => return Err(fail("its files disagree on incoming/outgoing".into())),
        };
        xml.push_str(&format!(
            "    <document guid=\"{}\"{kind} processID=\"2\">\n",
            guid(d.guid)
        ));
        for f in &d.files {
            let bytes = f.bytes();
            if bytes.len() > spec.max_file_bytes {
                return Err(fail(format!(
                    "{} has {} bytes, DATEV takes at most {} per file",
                    f.filename(),
                    bytes.len(),
                    spec.max_file_bytes
                )));
            }
            let ext = extension(f.filename())
                .filter(|e| spec.file_types.iter().any(|t| t == e))
                .ok_or_else(|| {
                    fail(format!(
                        "{:?}: DATEV takes {} files only",
                        f.filename(),
                        spec.file_types.join(", ")
                    ))
                })?;
            let name = unique_name(&mut names, d.guid, f.filename(), &ext);
            total += bytes.len();
            zip.add(&name, bytes);
            xml.push_str(&format!(
                "      <extension xsi:type=\"File\" name=\"{}\"/>\n",
                escape(&name)
            ));
            files.push(PackedFile { guid: d.guid, name });
        }
        let r = &settings.repository;
        xml.push_str("      <repository>\n");
        for (id, name) in [(1, &r.category), (2, &r.folder), (3, &r.register)] {
            xml.push_str(&format!(
                "        <level id=\"{id}\" name=\"{}\"/>\n",
                escape(name)
            ));
        }
        xml.push_str("      </repository>\n    </document>\n");
    }
    xml.push_str("  </content>\n</archive>\n");
    zip.add("document.xml", xml.as_bytes());
    let zip = zip.finish();
    if total > spec.max_package_bytes || zip.len() > spec.max_package_bytes {
        return Err(ExportError::Package(format!(
            "{} bytes, DATEV takes at most {} per package (100 MB recommended): split it",
            zip.len().max(total),
            spec.max_package_bytes
        )));
    }
    Ok(BelegPackage {
        file_name: format!("Belege_{}.zip", settings.created_at.format("%Y%m%d%H%M%S")),
        zip,
        document_xml: xml,
        files,
    })
}

fn check_settings(s: &PackageSettings) -> Result<(), ExportError> {
    let n = s.generating_system.chars().count();
    if !(1..=40).contains(&n) || !s.generating_system.chars().all(allowed_xml_char) {
        return Err(ExportError::Package(
            "generatingSystem must be 1–40 characters DATEV allows".into(),
        ));
    }
    let r = &s.repository;
    for name in [&r.category, &r.folder, &r.register] {
        let n = name.chars().count();
        if !(1..=30).contains(&n) || !name.chars().all(allowed_xml_char) || name.trim() != name {
            return Err(ExportError::Package(format!(
                "repository level {name:?} must be 1–30 characters DATEV allows"
            )));
        }
    }
    Ok(())
}

/// The lower-case extension of a file name.
fn extension(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    (!ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

/// `<GUID>_<ascii stem>.<ext>`, unique in the package, at most 255
/// characters.
fn unique_name(taken: &mut BTreeSet<String>, id: Uuid, original: &str, ext: &str) -> String {
    let stem = original
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(original)
        .rsplit_once('.')
        .map_or(original, |(s, _)| s);
    let ascii: String = stem
        .chars()
        .flat_map(|c| match c {
            'ä' => "ae".chars().collect::<Vec<_>>(),
            'ö' => "oe".chars().collect(),
            'ü' => "ue".chars().collect(),
            'Ä' => "Ae".chars().collect(),
            'Ö' => "Oe".chars().collect(),
            'Ü' => "Ue".chars().collect(),
            'ß' => "ss".chars().collect(),
            c if c.is_ascii_alphanumeric() || c == '-' || c == '.' => vec![c],
            _ => vec!['_'],
        })
        .take(180)
        .collect();
    let base = format!("{}_{ascii}", guid(id));
    let mut name = format!("{base}.{ext}");
    let mut n = 2;
    while !taken.insert(name.clone()) {
        name = format!("{base}-{n}.{ext}");
        n += 1;
    }
    name
}

/// XML attribute/text escaping with DATEV's predefined entities.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// Whether DATEV allows `c` inside an XML file of the XML-Schnittstelle
/// online (ASCII letters, digits,
/// listed punctuation, tab/CR/LF, € and §, Latin-1 Supplement, CJK Unified
/// Ideographs, Hangul Syllables).
pub fn allowed_xml_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || "§@€\t\r\n#|`´'^°%&\"*~:;.-/+=_ ?$!{}[],()<>\\".contains(c)
        || ('\u{80}'..='\u{ff}').contains(&c)
        || ('\u{4e00}'..='\u{9fff}').contains(&c)
        || ('\u{ac00}'..='\u{d7af}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_ascii_and_unique() {
        let mut t = BTreeSet::new();
        let id = Uuid::from_u128(1);
        let a = unique_name(&mut t, id, "Rechnung Müller.pdf", "pdf");
        let b = unique_name(&mut t, id, "Rechnung Müller.pdf", "pdf");
        assert_eq!(
            a,
            "00000000-0000-0000-0000-000000000001_Rechnung_Mueller.pdf"
        );
        assert_eq!(
            b,
            "00000000-0000-0000-0000-000000000001_Rechnung_Mueller-2.pdf"
        );
        assert!(a.is_ascii());
    }

    #[test]
    fn allowed_chars() {
        assert!("Bäckerei Süd € § <a/>".chars().all(allowed_xml_char));
        assert!(!allowed_xml_char('Ł'));
        assert!(!allowed_xml_char('😀'));
    }
}
