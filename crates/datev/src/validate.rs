//! The validator: DATEV-Format files and document packages against DATEV's
//! published format, for easy-bizz's own output and for foreign files.
//!
//! EXTF files: encoding, CR/LF, CSV quoting; the header's 31 fields
//! (patterns, value ranges, one fiscal year); the column line;
//! every row's field count, required fields, quoting, the pattern
//! of each field (`spec/*.json`); account length against the Sachkontenlänge;
//! Belegdatum inside the header's period; Beleglink syntax.
//!
//! Document packages: the ZIP's limits and names, `document.xml` against
//! the structure and types of `Document_v060.xsd` (4.0 and 5.0 namespaces
//! accepted), files referenced and present, and
//! [`check_beleglinks`] between a Buchungsstapel and its package.
//!
//! Errors are what DATEV refuses or misreads; warnings what it accepts but
//! is likely wrong or deviates from its examples.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use encoding_rs::{UTF_16BE, UTF_16LE, WINDOWS_1252};
use uuid::Uuid;

use crate::beleglink::{self, guid};
use crate::csv::{self, Field};
use crate::package::{allowed_xml_char, document_spec};
use crate::spec::{FieldType, Format, HEADER_FIELDS, header_spec};
use crate::zip;

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// DATEV refuses or misreads it.
    Error,
    /// DATEV accepts it, but it is probably not what was meant.
    Warning,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// How bad.
    pub severity: Severity,
    /// The line, from 1 (for `document.xml`: its line).
    pub line: Option<usize>,
    /// The field, from 1.
    pub field: Option<usize>,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.severity {
            Severity::Error => write!(f, "error")?,
            Severity::Warning => write!(f, "warning")?,
        }
        if let Some(l) = self.line {
            write!(f, " line {l}")?;
        }
        if let Some(n) = self.field {
            write!(f, " field {n}")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// The result of a validation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The format recognised from the header, if any.
    pub format: Option<Format>,
    /// Data rows read.
    pub rows: usize,
    /// What was found, in file order.
    pub findings: Vec<Finding>,
    /// Beleglinks into DATEV apps: line and GUID.
    pub beleglinks: Vec<(usize, Uuid)>,
    /// The document GUIDs of a package.
    pub documents: Vec<Uuid>,
}

impl Report {
    /// Whether nothing is an error.
    pub fn is_ok(&self) -> bool {
        self.errors().next().is_none()
    }

    /// The errors.
    pub fn errors(&self) -> impl Iterator<Item = &Finding> {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
    }

    /// The warnings.
    pub fn warnings(&self) -> impl Iterator<Item = &Finding> {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Warning)
    }

    fn push(
        &mut self,
        severity: Severity,
        line: Option<usize>,
        field: Option<usize>,
        message: String,
    ) {
        self.findings.push(Finding {
            severity,
            line,
            field,
            message,
        });
    }

    fn error(&mut self, line: usize, field: Option<usize>, message: impl Into<String>) {
        self.push(Severity::Error, Some(line), field, message.into());
    }

    fn warn(&mut self, line: usize, field: Option<usize>, message: impl Into<String>) {
        self.push(Severity::Warning, Some(line), field, message.into());
    }

    fn file_error(&mut self, message: impl Into<String>) {
        self.push(Severity::Error, None, None, message.into());
    }

    fn file_warn(&mut self, message: impl Into<String>) {
        self.push(Severity::Warning, None, None, message.into());
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for x in &self.findings {
            writeln!(f, "{x}")?;
        }
        Ok(())
    }
}

/// What the header says, for the row checks.
struct Context {
    format: Format,
    sachkontenlaenge: usize,
    fiscal_year: Option<NaiveDate>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    locked: Option<bool>,
}

fn decode(bytes: &[u8], r: &mut Report) -> String {
    const UNICODE: &str = "Unicode with BOM: DATEV Rechnungswesen reads it in the manual import and through the accounting:extf-files API, not with KrStaPv";
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        r.file_warn(format!("UTF-8 {UNICODE}"));
        return match std::str::from_utf8(rest) {
            Ok(s) => s.to_owned(),
            Err(e) => {
                r.file_error(format!("not valid UTF-8 despite its BOM: {e}"));
                String::from_utf8_lossy(rest).into_owned()
            }
        };
    }
    for (bom, enc, name) in [
        (&[0xff, 0xfe][..], UTF_16LE, "UTF-16LE"),
        (&[0xfe, 0xff][..], UTF_16BE, "UTF-16BE"),
    ] {
        if let Some(rest) = bytes.strip_prefix(bom) {
            r.file_warn(format!("{name} {UNICODE}"));
            let (text, bad) = enc.decode_without_bom_handling(rest);
            if bad {
                r.file_error(format!("not valid {name}"));
            }
            return text.into_owned();
        }
    }
    if !bytes.is_ascii() && std::str::from_utf8(bytes).is_ok() {
        r.file_warn(
            "looks like UTF-8 without a BOM: DATEV reads files without a BOM as Windows-1252, so umlauts arrive garbled (\"Ã¼\" for \"ü\")",
        );
    }
    WINDOWS_1252
        .decode_without_bom_handling(bytes)
        .0
        .into_owned()
}

/// Splits into lines, checking CR/LF. Returns (line number, text).
fn lines<'a>(text: &'a str, r: &mut Report) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let pieces: Vec<&str> = text.split('\n').collect();
    let last = pieces.len() - 1;
    for (i, piece) in pieces.into_iter().enumerate() {
        let n = i + 1;
        let line = if i == last {
            if piece.is_empty() {
                break;
            }
            r.warn(n, None, "the last line has no CR/LF");
            piece
        } else if let Some(l) = piece.strip_suffix('\r') {
            l
        } else {
            r.error(n, None, "the line ends with LF only; DATEV requires CR/LF");
            piece
        };
        if line.contains('\r') {
            r.error(
                n,
                None,
                "a CR inside the line (line breaks are not allowed in fields)",
            );
        }
        out.push((n, line));
    }
    out
}

/// Validates a DATEV-Format (EXTF/DTVF) file.
pub fn validate_extf(bytes: &[u8]) -> Report {
    let mut r = Report::default();
    let text = decode(bytes, &mut r);
    let lines = lines(&text, &mut r);
    let Some(&(_, header)) = lines.first() else {
        r.file_error("the file is empty");
        return r;
    };
    let Some(ctx) = check_header(header, &mut r) else {
        return r;
    };
    r.format = Some(ctx.format);
    let spec = ctx.format.spec();
    match lines.get(1) {
        None => {
            r.file_error("no column line (line 2)");
            return r;
        }
        Some(&(n, columns)) => match csv::parse_line(columns) {
            Err(e) => r.error(n, None, e),
            Ok(cols) if cols.len() != spec.len() => r.error(
                n,
                None,
                format!(
                    "{} columns, {} version {} has {}",
                    cols.len(),
                    spec.format,
                    spec.version,
                    spec.len()
                ),
            ),
            Ok(cols) => {
                for (i, c) in cols.iter().enumerate() {
                    let f = spec.field(i + 1);
                    if !f.matches_column(&c.value) {
                        r.warn(
                            n,
                            Some(i + 1),
                            format!("column {:?}, DATEV names it {:?}", c.value, f.column),
                        );
                    }
                }
            }
        },
    }
    let mut accounts = BTreeSet::new();
    for &(n, line) in &lines[2..] {
        if line.is_empty() {
            r.error(n, None, "an empty line");
            continue;
        }
        let fields = match csv::parse_line(line) {
            Ok(f) => f,
            Err(e) => {
                r.error(n, None, e);
                continue;
            }
        };
        r.rows += 1;
        if fields.len() != spec.len() {
            r.error(
                n,
                None,
                format!("{} fields, the format has {}", fields.len(), spec.len()),
            );
            continue;
        }
        for (i, f) in fields.iter().enumerate() {
            check_field(ctx.format, i + 1, f, n, &mut r);
        }
        match ctx.format {
            Format::Buchungsstapel => check_posting(&ctx, &fields, n, &mut r),
            Format::DebitorenKreditoren | Format::Kontenbeschriftungen => {
                check_master(&ctx, &fields, n, &mut r);
                if !accounts.insert(fields[0].value.clone()) {
                    r.warn(
                        n,
                        Some(1),
                        format!("account {} appears twice", fields[0].value),
                    );
                }
            }
        }
    }
    r
}

fn parse_ymd(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y%m%d").ok()
}

fn check_header(line: &str, r: &mut Report) -> Option<Context> {
    let fields = match csv::parse_line(line) {
        Ok(f) => f,
        Err(e) => {
            r.error(1, None, e);
            return None;
        }
    };
    let hs = header_spec();
    if fields.len() != HEADER_FIELDS {
        r.error(
            1,
            None,
            format!(
                "the header has {} fields, version 700 has {HEADER_FIELDS}",
                fields.len()
            ),
        );
        if fields.len() < 14 {
            return None;
        }
    }
    let value = |n: usize| fields.get(n - 1).map_or("", |f| f.value.as_str());

    // Which format.
    let category = value(3).parse::<u16>().ok();
    let format = category.and_then(Format::from_category);
    let movement = format.is_some_and(Format::is_movement);
    let mut required: Vec<usize> = vec![1, 2, 3, 4, 5, 6, 11, 12, 13, 14];
    if movement {
        required.extend([15, 16]);
    }
    for (i, f) in fields.iter().enumerate().take(HEADER_FIELDS) {
        let n = i + 1;
        let spec = &hs.fields[i];
        let severity = if spec.reserved {
            Severity::Warning
        } else {
            Severity::Error
        };
        if f.value.is_empty() {
            if required.contains(&n) {
                r.error(1, Some(n), format!("{} is required", spec.name));
            } else if spec.quoted && !f.quoted && !spec.reserved {
                r.warn(
                    1,
                    Some(n),
                    format!("{}: DATEV writes an empty text field as \"\"", spec.name),
                );
            }
            continue;
        }
        if spec.quoted != f.quoted {
            r.push(
                severity,
                Some(1),
                Some(n),
                format!(
                    "{} must be {}",
                    spec.name,
                    if spec.quoted { "quoted" } else { "unquoted" }
                ),
            );
        }
        if !spec.regex().is_match(&f.value) {
            r.push(
                severity,
                Some(1),
                Some(n),
                format!(
                    "{} {:?} does not match {}",
                    spec.name, f.value, spec.pattern
                ),
            );
        }
    }
    let Some(format) = format else {
        r.error(
            1,
            Some(3),
            format!(
                "format category {:?}: easy-bizz checks 21 (Buchungsstapel), 16 (Debitoren/Kreditoren) and 20 (Kontenbeschriftungen)",
                value(3)
            ),
        );
        return None;
    };
    if value(4) != format.name() {
        r.error(
            1,
            Some(4),
            format!(
                "format name {:?} does not belong to category {}: {:?}",
                value(4),
                format.category(),
                format.name()
            ),
        );
    }
    if value(5) != format.version().to_string() {
        r.error(
            1,
            Some(5),
            format!(
                "{} version {:?}: easy-bizz checks version {} only",
                format.name(),
                value(5),
                format.version()
            ),
        );
        return None;
    }

    // Ranges and dates.
    if let Ok(b) = value(11).parse::<u32>()
        && !(1001..=9_999_999).contains(&b)
    {
        r.error(1, Some(11), "Beraternummer must be 1001–9999999");
    }
    if let Ok(m) = value(12).parse::<u32>()
        && !(1..=99_999).contains(&m)
    {
        r.error(1, Some(12), "Mandantennummer must be 1–99999");
    }
    if !value(6).is_empty()
        && NaiveDateTime::parse_from_str(&value(6)[..value(6).len().min(14)], "%Y%m%d%H%M%S")
            .is_err()
    {
        r.error(1, Some(6), "Erzeugt am is not a valid time stamp");
    }
    let date = |n: usize, r: &mut Report| {
        let v = value(n);
        if v.is_empty() {
            return None;
        }
        let d = parse_ymd(v);
        if d.is_none() {
            r.error(1, Some(n), format!("{v:?} is not a valid date"));
        }
        d
    };
    let fiscal_year = date(13, r);
    let (from, to) = if movement {
        (date(15, r), date(16, r))
    } else {
        for n in 15..=22 {
            if !value(n).is_empty() {
                r.warn(
                    1,
                    Some(n),
                    format!(
                        "{} is for Buchungsstapel only; master data leaves it empty",
                        hs.fields[n - 1].name
                    ),
                );
            }
        }
        (None, None)
    };
    if let (Some(f), Some(t)) = (from, to)
        && f > t
    {
        r.error(1, Some(16), "Datum bis is before Datum von");
    }
    if let (Some(wj), Some(f), Some(t)) = (fiscal_year, from, to) {
        let next = wj.checked_add_months(chrono::Months::new(12));
        if f < wj || next.is_some_and(|n| t >= n) {
            r.error(
                1,
                Some(13),
                "the period Datum von–bis must lie in the fiscal year starting at WJ-Beginn (the Belegdatum carries no year)",
            );
        }
    }
    let locked = match value(21) {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    };
    if movement {
        if value(21).is_empty() {
            r.warn(
                1,
                Some(21),
                "Festschreibung is empty: DATEV's default is 1, the batch is locked on import",
            );
        }
        if value(22).is_empty() {
            r.warn(1, Some(22), "WKZ is empty: DATEV's default is EUR");
        }
    }
    let sachkontenlaenge = value(14).parse::<usize>().unwrap_or(4);
    Some(Context {
        format,
        sachkontenlaenge,
        fiscal_year,
        from,
        to,
        locked,
    })
}

fn check_field(format: Format, n: usize, f: &Field, line: usize, r: &mut Report) {
    let spec = format.spec().field(n);
    let name = &spec.column;
    if f.value.is_empty() {
        if spec.required {
            r.error(line, Some(n), format!("{name} is required"));
        }
        return;
    }
    if spec.quoted && !f.quoted {
        r.warn(
            line,
            Some(n),
            format!("{name} is a text field and should be quoted"),
        );
    } else if !spec.quoted && f.quoted {
        r.warn(
            line,
            Some(n),
            format!("{name} is not a text field and should not be quoted"),
        );
    }
    if f.value.chars().any(char::is_control) {
        r.error(
            line,
            Some(n),
            format!("{name} contains a control character"),
        );
        return;
    }
    match spec.regex() {
        Some(re) if !re.is_match(&f.value) => {
            let message = format!("{name} {:?} does not match {}", f.value, spec.pattern);
            if spec.column == "Leerfeld" {
                r.warn(
                    line,
                    Some(n),
                    format!("{message} (a Leerfeld; DATEV ignores it)"),
                );
            } else if plain_number(spec, &f.value) {
                // DATEV's own sample files hold numbers the documented
                // forms refuse ("64083" as Umsatz, "0,830000" as Kurs, "5,1"
                // as Mahngebühr): the import is looser than the document.
                r.warn(
                    line,
                    Some(n),
                    format!("{message}; DATEV's own sample files hold such numbers"),
                );
            } else {
                r.error(line, Some(n), message);
                return;
            }
        }
        Some(_) => {}
        None => {
            if f.value.chars().count() > spec.length {
                r.error(
                    line,
                    Some(n),
                    format!("{name} is longer than {} characters", spec.length),
                );
                return;
            }
        }
    }
    if spec.nonzero && f.value.chars().all(|c| c == '0' || c == ',') {
        r.error(line, Some(n), format!("{name} must not be zero"));
    }
}

/// An unsigned number with decimal comma that fits the field's length and
/// decimals.
fn plain_number(spec: &crate::spec::FieldSpec, v: &str) -> bool {
    if matches!(spec.kind, FieldType::Text | FieldType::Datum) {
        return false;
    }
    let (int, dec) = v.split_once(',').unwrap_or((v, ""));
    !int.is_empty()
        && int.chars().all(|c| c.is_ascii_digit())
        && dec.chars().all(|c| c.is_ascii_digit())
        && int.len() <= spec.length.max(1)
        && (v.contains(',') == !dec.is_empty())
        && dec.len() <= usize::from(spec.decimals)
}

fn check_account_length(ctx: &Context, fields: &[Field], n: usize, line: usize, r: &mut Report) {
    let v = &fields[n - 1].value;
    if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) {
        let len = v.trim_start_matches('0').len();
        if len > ctx.sachkontenlaenge + 1 {
            r.error(
                line,
                Some(n),
                format!(
                    "account {v} is longer than Sachkontenlänge {} + 1",
                    ctx.sachkontenlaenge
                ),
            );
        }
    }
}

fn check_posting(ctx: &Context, fields: &[Field], line: usize, r: &mut Report) {
    let v = |n: usize| fields[n - 1].value.as_str();
    for n in [7, 8] {
        check_account_length(ctx, fields, n, line, r);
    }
    for (n, spec) in ctx.format.spec().fields.iter().enumerate() {
        if spec.kind == FieldType::Konto && ![7, 8].contains(&(n + 1)) {
            check_account_length(ctx, fields, n + 1, line, r);
        }
    }

    // Belegdatum TTMM, the year from WJ-Beginn.
    let d = v(10);
    if d.len() == 4
        && d.chars().all(|c| c.is_ascii_digit())
        && let Some(wj) = ctx.fiscal_year
    {
        let day: u32 = d[..2].parse().unwrap_or(0);
        let month: u32 = d[2..].parse().unwrap_or(0);
        let year = if month >= wj.month() {
            wj.year()
        } else {
            wj.year() + 1
        };
        match NaiveDate::from_ymd_opt(year, month, day) {
            None => r.error(
                line,
                Some(10),
                format!("Belegdatum {d} is not a date in the fiscal year"),
            ),
            Some(date) => {
                if let (Some(from), Some(to)) = (ctx.from, ctx.to)
                    && !(from..=to).contains(&date)
                {
                    r.error(
                        line,
                        Some(10),
                        format!("Belegdatum {date} is outside the header's period {from}–{to}"),
                    );
                }
            }
        }
    }

    // Beleglink.
    match beleglink::parse(v(20)) {
        Ok(Some(link)) => r.beleglinks.push((line, link.guid)),
        Ok(None) => {}
        Err(e) => r.error(line, Some(20), format!("Beleglink: {e}")),
    }

    if !v(115).is_empty() && v(116).is_empty() {
        // DATEV: "Beim Import des Leistungsdatums muss das Feld 116 gefüllt
        // sein"; its own sample has a row without it, so a warning.
        r.warn(
            line,
            Some(116),
            "a Leistungsdatum needs Datum Zuord. Steuerperiode",
        );
    }
    for art in (21..=35).step_by(2).chain((48..=86).step_by(2)) {
        if v(art).is_empty() != v(art + 1).is_empty() {
            r.warn(
                line,
                Some(art),
                format!(
                    "{} and {} belong together: fill both or neither",
                    ctx.format.spec().field(art).column,
                    ctx.format.spec().field(art + 1).column
                ),
            );
        }
    }
    if v(114) == "1" && ctx.locked == Some(false) {
        r.warn(
            line,
            Some(114),
            "Festschreibung 1 in a row locks the whole batch on import, against the header's 0",
        );
    }
}

fn check_master(ctx: &Context, fields: &[Field], line: usize, r: &mut Report) {
    let konto = fields[0].value.trim_start_matches('0');
    if konto.is_empty() || !konto.chars().all(|c| c.is_ascii_digit()) {
        return;
    }
    match ctx.format {
        Format::DebitorenKreditoren => {
            if konto.len() != ctx.sachkontenlaenge + 1 {
                r.error(
                    line,
                    Some(1),
                    format!(
                        "personal account {konto} must have Sachkontenlänge + 1 = {} digits",
                        ctx.sachkontenlaenge + 1
                    ),
                );
            }
            if fields[8].value.is_empty() != fields[9].value.is_empty() {
                r.warn(
                    line,
                    Some(9),
                    "EU-Land and EU-UStID form the VAT identifier: fill both or neither",
                );
            }
        }
        Format::Kontenbeschriftungen => {
            if konto.len() > ctx.sachkontenlaenge {
                r.error(
                    line,
                    Some(1),
                    format!(
                        "account {konto} is longer than the Sachkontenlänge {}: personal accounts are labelled in Debitoren/Kreditoren",
                        ctx.sachkontenlaenge
                    ),
                );
            }
        }
        Format::Buchungsstapel => {}
    }
}

/// Validates a document package (Beleg-ZIP).
pub fn validate_package(zip_bytes: &[u8]) -> Report {
    let spec = document_spec();
    let mut r = Report::default();
    if zip_bytes.len() > spec.max_package_bytes {
        r.file_error(format!(
            "{} bytes: DATEV takes at most {} per package",
            zip_bytes.len(),
            spec.max_package_bytes
        ));
    } else if zip_bytes.len() > spec.recommended_package_bytes {
        r.file_warn("larger than the 100 MB DATEV recommends per package");
    }
    let entries = match zip::read(zip_bytes, spec.max_package_bytes) {
        Ok(e) => e,
        Err(e) => {
            r.file_error(format!("not a readable ZIP: {e}"));
            return r;
        }
    };
    let mut names = BTreeSet::new();
    let mut document_xml = Vec::new();
    for e in &entries {
        let n = &e.name;
        if !n.is_ascii() {
            r.file_error(format!("{n:?}: file names must be ASCII"));
        }
        if n.contains('/') || n.contains('\\') {
            r.file_error(format!(
                "{n:?}: no folders inside the package (DATEV: \"Weitere Verschachtelungen innerhalb einer ZIP-Datei sind nicht möglich\")"
            ));
        }
        if n.to_ascii_lowercase().ends_with(".zip") {
            r.file_error(format!("{n:?}: no archives inside the package"));
        }
        if e.data.len() > spec.max_file_bytes {
            r.file_error(format!(
                "{n:?}: {} bytes, DATEV takes at most {} per file",
                e.data.len(),
                spec.max_file_bytes
            ));
        }
        if !names.insert(n.clone()) {
            r.file_error(format!("{n:?} appears twice"));
        }
        if n == "document.xml" {
            document_xml.push(&e.data);
        }
    }
    let [xml] = document_xml.as_slice() else {
        r.file_error(format!(
            "the package must hold exactly one document.xml, it holds {}",
            document_xml.len()
        ));
        return r;
    };
    let referenced = check_document_xml(xml, Some(&names), &mut r);
    for n in &names {
        if n != "document.xml" && !referenced.contains(n) {
            r.file_warn(format!("{n:?} is in the package but not in document.xml"));
        }
    }
    r
}

/// Validates a `document.xml` on its own (file references unchecked).
pub fn validate_document_xml(xml: &[u8]) -> Report {
    let mut r = Report::default();
    check_document_xml(xml, None, &mut r);
    r
}

fn line_of(doc: &roxmltree::Document, node: roxmltree::Node) -> usize {
    doc.text_pos_at(node.range().start).row as usize
}

const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// Checks `document.xml`; returns the file names it references.
fn check_document_xml(
    bytes: &[u8],
    files: Option<&BTreeSet<String>>,
    r: &mut Report,
) -> BTreeSet<String> {
    let spec = document_spec();
    let mut referenced = BTreeSet::new();
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => {
            r.file_error(format!("document.xml must be UTF-8: {e}"));
            return referenced;
        }
    };
    let mut bad = 0;
    for (i, l) in text.lines().enumerate() {
        if let Some(c) = l.chars().find(|&c| !allowed_xml_char(c)) {
            bad += 1;
            if bad <= 10 {
                r.error(
                    i + 1,
                    None,
                    format!(
                        "character {c:?} (U+{:04X}) is not in DATEV's allowed set",
                        c as u32
                    ),
                );
            }
        }
    }
    let doc = match roxmltree::Document::parse(text) {
        Ok(d) => d,
        Err(e) => {
            r.file_error(format!("document.xml is not well-formed: {e}"));
            return referenced;
        }
    };
    let root = doc.root_element();
    let at = |n: roxmltree::Node| line_of(&doc, n);
    let ns = root.tag_name().namespace().unwrap_or("");
    let Some(version) = spec.accepted_namespaces.get(ns) else {
        r.error(
            at(root),
            None,
            format!(
                "namespace {ns:?}: expected {} (or a 4.0/5.0 namespace)",
                spec.namespace
            ),
        );
        return referenced;
    };
    if root.tag_name().name() != "archive" {
        r.error(at(root), None, "the root element must be <archive>");
        return referenced;
    }
    if version != &spec.version {
        r.warn(
            at(root),
            None,
            format!(
                "document.xml version {version}; the current version is {}",
                spec.version
            ),
        );
    }
    if root.attribute("version") != Some(version.as_str()) {
        r.error(
            at(root),
            None,
            format!("archive/@version must be {version:?} for its namespace"),
        );
    }
    if root.attribute((XSI, "schemaLocation")).is_none() {
        r.warn(at(root), None, "archive has no xsi:schemaLocation");
    }
    for node in doc.descendants().filter(|n| n.is_element()) {
        for a in node.attributes() {
            if a.value().is_empty() {
                r.error(
                    at(node),
                    None,
                    format!(
                        "empty attribute {} (DATEV refuses empty elements and attributes)",
                        a.name()
                    ),
                );
            }
        }
    }
    if let Some(g) = root.attribute("generatingSystem")
        && g.chars().count() > 40
    {
        r.error(
            at(root),
            None,
            "generatingSystem is longer than 40 characters",
        );
    }
    let top = children(root);
    let names: Vec<&str> = top.iter().map(|n| n.tag_name().name()).collect();
    if names != ["header", "content"] {
        r.error(
            at(root),
            None,
            format!("archive must hold header, content in this order, not {names:?}"),
        );
    }
    if let Some(header) = top.iter().find(|n| n.has_tag_name((ns, "header"))) {
        let kids = children(*header);
        order(
            r,
            at(*header),
            "header",
            &kids,
            &[
                ("date", 1, 1),
                ("description", 0, 1),
                ("consultantNumber", 0, 1),
                ("clientNumber", 0, 1),
                ("clientName", 0, 1),
                ("repository", 0, 1),
            ],
        );
        for k in &kids {
            let t = k.text().unwrap_or("").trim();
            if k.tag_name().name() != "repository" && t.is_empty() {
                r.error(at(*k), None, format!("<{}> is empty", k.tag_name().name()));
            }
        }
        if let Some(d) = kids.iter().find(|k| k.tag_name().name() == "date") {
            let t = d.text().unwrap_or("").trim();
            if NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S").is_err() {
                r.error(
                    at(*d),
                    None,
                    format!("header/date {t:?} is not yyyy-mm-ddThh:mm:ss (no zone)"),
                );
            }
        }
    }
    let Some(content) = top.iter().find(|n| n.has_tag_name((ns, "content"))) else {
        return referenced;
    };
    let docs = children(*content);
    if docs.is_empty() || docs.len() > spec.max_documents {
        r.error(
            at(*content),
            None,
            format!(
                "content holds {} documents; DATEV takes 1–{}",
                docs.len(),
                spec.max_documents
            ),
        );
    }
    let guid_re = regex::Regex::new(GUID_PATTERN).expect("pattern");
    let mut seen: BTreeMap<Uuid, usize> = BTreeMap::new();
    for d in docs {
        let line = at(d);
        if d.tag_name().name() != "document" {
            r.error(
                line,
                None,
                format!("<{}> inside content; only <document>", d.tag_name().name()),
            );
            continue;
        }
        for a in d.attributes() {
            if !["guid", "type", "processID"].contains(&a.name()) || a.namespace().is_some() {
                r.error(
                    line,
                    None,
                    format!("document has an unknown attribute {}", a.name()),
                );
            }
        }
        let doc_guid = d.attribute("guid");
        if let Some(g) = doc_guid {
            match Uuid::try_parse(g) {
                Ok(u) if guid_re.is_match(g) => {
                    if let Some(prev) = seen.insert(u, line) {
                        r.error(
                            line,
                            None,
                            format!("guid {g} is used again (first on line {prev})"),
                        );
                    }
                    r.documents.push(u);
                }
                _ => r.error(line, None, format!("guid {g:?} is not a GUID 8-4-4-4-12")),
            }
        }
        if let Some(t) = d.attribute("type")
            && !["1", "2"].contains(&t)
        {
            r.error(
                line,
                None,
                format!("document/@type {t:?}: 1 (Rechnungseingang) or 2 (Rechnungsausgang)"),
            );
        }
        let process = d.attribute("processID");
        if let Some(p) = process
            && !["1", "2"].contains(&p)
        {
            r.error(line, None, format!("document/@processID {p:?}: 1 or 2"));
        }
        let kids = children(d);
        order(
            r,
            line,
            "document",
            &kids,
            &[
                ("description", 0, 1),
                ("keywords", 0, 1),
                ("extension", 1, spec.max_extensions_per_document),
                ("repository", 0, 1),
                ("documentintern", 0, 1),
            ],
        );
        let mut has_file = false;
        let mut has_data = false;
        for e in kids.iter().filter(|k| k.tag_name().name() == "extension") {
            let line = at(*e);
            let kind = e.attribute((XSI, "type")).unwrap_or("");
            let kind = kind.rsplit(':').next().unwrap_or(kind);
            let (attr, is_file) = match kind {
                "File" | "SEPAFile" => ("name", true),
                "accountsPayableLedger" | "accountsReceivableLedger" | "cashLedger" | "Invoice" => {
                    ("datafile", false)
                }
                other => {
                    r.error(
                        line,
                        None,
                        format!("extension xsi:type {other:?} is unknown"),
                    );
                    continue;
                }
            };
            has_file |= kind == "File";
            has_data |= !is_file;
            let Some(file) = e.attribute(attr) else {
                r.error(
                    line,
                    None,
                    format!("extension of type {kind} needs @{attr}"),
                );
                continue;
            };
            if file.chars().count() > 255 {
                r.error(
                    line,
                    None,
                    format!("{file:?} is longer than 255 characters"),
                );
            }
            if kind == "File" {
                let ext = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
                if !ext.is_some_and(|e| spec.file_types.contains(&e)) {
                    r.error(
                        line,
                        None,
                        format!(
                            "{file:?}: DATEV takes {} files only",
                            spec.file_types.join(", ")
                        ),
                    );
                }
            }
            if let Some(files) = files
                && !files.contains(file)
            {
                r.error(line, None, format!("{file:?} is not in the package"));
            }
            referenced.insert(file.to_owned());
        }
        if doc_guid.is_some() && !has_file {
            r.error(
                line,
                None,
                "a document with a guid needs an extension of type File",
            );
        }
        if process == Some("1") && has_data {
            r.error(
                line,
                None,
                "processID 1 (Posteingang) is not allowed with structured data",
            );
        }
        for repo in kids.iter().filter(|k| k.tag_name().name() == "repository") {
            let levels = children(*repo);
            if levels.is_empty() || levels.len() > 3 {
                r.error(at(*repo), None, "repository holds 1–3 levels");
            }
            for l in levels {
                let ok_id = l
                    .attribute("id")
                    .and_then(|i| i.parse::<u8>().ok())
                    .is_some_and(|i| (1..=3).contains(&i));
                let name_len = l.attribute("name").map_or(0, |n| n.chars().count());
                if l.tag_name().name() != "level" || !ok_id || !(1..=30).contains(&name_len) {
                    r.error(
                        at(l),
                        None,
                        "repository/level needs id 1–3 and a name of 1–30 characters",
                    );
                }
            }
        }
    }
    referenced
}

fn children<'a, 'i>(n: roxmltree::Node<'a, 'i>) -> Vec<roxmltree::Node<'a, 'i>> {
    n.children().filter(|c| c.is_element()).collect()
}

const GUID_PATTERN: &str =
    "^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$";

/// Checks that `kids` follow `expected` (name, min, max) in order.
fn order(
    r: &mut Report,
    line: usize,
    parent: &str,
    kids: &[roxmltree::Node],
    expected: &[(&str, usize, usize)],
) {
    let mut i = 0;
    for &(name, min, max) in expected {
        let mut count = 0;
        while i < kids.len() && kids[i].tag_name().name() == name {
            count += 1;
            i += 1;
        }
        if count < min || count > max {
            r.error(
                line,
                None,
                format!("{parent} holds {count} <{name}>, DATEV takes {min}–{max}"),
            );
        }
    }
    if let Some(k) = kids.get(i) {
        r.error(
            line,
            None,
            format!(
                "{parent}: <{}> is unknown or out of order (DATEV requires the XSD's order)",
                k.tag_name().name()
            ),
        );
    }
}

/// Checks that every Beleglink of a Buchungsstapel has its document in the
/// package.
pub fn check_beleglinks(buchungsstapel: &Report, package: &Report) -> Vec<Finding> {
    let docs: BTreeSet<Uuid> = package.documents.iter().copied().collect();
    buchungsstapel
        .beleglinks
        .iter()
        .filter(|(_, g)| !docs.contains(g))
        .map(|&(line, g)| Finding {
            severity: Severity::Error,
            line: Some(line),
            field: Some(20),
            message: format!("Beleglink {} has no document in the package", guid(g)),
        })
        .collect()
}
