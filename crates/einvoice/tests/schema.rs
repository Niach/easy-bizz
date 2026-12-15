//! Every XML document this crate writes must be valid against the official
//! XML schema of its syntax and profile: ZUGFeRD / Factur-X (BASIC, EN 16931,
//! EXTENDED), UN/CEFACT CII D16B, and OASIS UBL 2.1 (Invoice, CreditNote).
//!
//! Every fixture goes through every writer in [`WRITERS`], and what that
//! wrote is read again and goes through every writer once more. The schemas
//! come from `pack-de`, the engine from `einvoice-validate`: pure Rust, no
//! Java, no network.
//!
//! A codec gap that is known is listed in [`KNOWN_GAPS`], and only that error
//! is let through. A gap that is gone fails the test until its entry is
//! deleted, so the list cannot outlive the bug.
//!
//! To cover more: a new file under `tests/fixtures` is picked up by itself; a
//! new writer (or a variant of one) is one line in [`WRITERS`]; a new
//! profile is chosen by its specification identifier (BT-24) once `pack-de`
//! has it. Terms that no fixture carries belong into a model built in a test
//! of their own, passed to [`Schemas::check`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use einvoice::{Format, Invoice, Profile, ZugferdProfile};
use einvoice_validate::{FormatError, FormatErrorKind, FormatReport, SyntaxFamily};
use pack_de::PackValidator;

/// A way to write an invoice as XML.
struct Writer {
    name: &'static str,
    /// What it must come out as.
    format: Format,
    write: fn(&Invoice) -> String,
}

const WRITERS: &[Writer] = &[
    Writer {
        name: "CII",
        format: Format::Cii,
        write: |invoice| einvoice::write(invoice, Format::Cii),
    },
    Writer {
        name: "UBL Invoice",
        format: Format::UblInvoice,
        write: |invoice| einvoice::write(invoice, Format::UblInvoice),
    },
    Writer {
        name: "UBL CreditNote",
        format: Format::UblCreditNote,
        write: |invoice| einvoice::write(invoice, Format::UblCreditNote),
    },
];

/// Official documents that `pack-de` already carries for its own tests: the
/// UBL credit notes of KoSIT and the UBL examples of CEN.
const PACK_FIXTURES: &[(&str, &str)] = &[
    ("xrechnung-schematron/ubl-cn", "ubl-cn-"),
    ("en16931-examples/ubl", "ubl-tc434-"),
];

/// A schema error the writers are known to produce.
struct KnownGap {
    format: Format,
    /// Local name of the element the schema does not expect.
    element: &'static str,
    /// Local names of elements the schema expects there instead.
    expected: &'static [&'static str],
    why: &'static str,
}

const KNOWN_GAPS: &[KnownGap] = &[KnownGap {
    format: Format::Cii,
    element: "InvoiceReferencedDocument",
    expected: &["ProFormaInvoiceReferencedDocument"],
    // Permanent: nothing the writer could do without losing a reference.
    why: "CII D16B takes one preceding invoice (BG-3), EN 16931 any number; \
              an XRechnung with several belongs into UBL",
}];

impl KnownGap {
    fn covers(&self, format: Format, error: &FormatError) -> bool {
        let Some((_, expected)) = error.message.split_once("not expected; expected: ") else {
            return false;
        };
        let expected: Vec<&str> = expected.split(", ").map(local_name).collect();
        self.format == format
            && error.element.as_deref().map(local_name) == Some(self.element)
            && self.expected.iter().all(|name| expected.contains(name))
    }
}

/// `ID` of `{urn:…}ID`.
fn local_name(name: &str) -> &str {
    name.rsplit('}').next().unwrap_or(name)
}

/// Whether an invoice of this profile can be written in this format. UBL
/// requires an invoice line; MINIMUM and BASIC WL have none.
fn applies(profile: &Profile, format: Format) -> bool {
    let without_lines = matches!(
        profile,
        Profile::Zugferd(ZugferdProfile::Minimum | ZugferdProfile::BasicWl)
    );
    format == Format::Cii || !without_lines
}

/// The official schemas of all profiles.
struct Schemas(PackValidator);

impl Schemas {
    fn new() -> Self {
        Self(pack_de::pack().auto_validator())
    }

    /// Checks a document against the schema of its syntax and of the profile
    /// its specification identifier names. Returns that profile's id. A
    /// profile without a schema of its own (Peppol BIS, MINIMUM, BASIC WL)
    /// gets the whole syntax: UBL 2.1 or CII D16B.
    fn check(&self, xml: &str) -> (&'static str, FormatReport) {
        let identity = einvoice_validate::identify(xml.as_bytes()).expect("a known syntax");
        let profile: &'static str = &pack_de::pack()
            .select(
                identity.syntax.family(),
                identity.specification_identifier.as_deref(),
            )
            .id;
        let validator = self.0.validator(profile).expect("a profile of the pack");
        (profile, validator.check_format(xml.as_bytes()))
    }
}

/// Schema errors, one per line.
fn lines(errors: &[&FormatError]) -> String {
    let line = |e: &&FormatError| {
        let element = local_name(e.element.as_deref().unwrap_or("-"));
        let line = e.line.unwrap_or_default();
        format!("    line {line}: {element}: {}", e.message)
    };
    errors.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn fixtures() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "xml") {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&fixture_dir(), &mut out);
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pack-de/fixtures");
    for (dir, prefix) in PACK_FIXTURES {
        let mut files = Vec::new();
        walk(&pack.join(dir), &mut files);
        files.retain(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with(prefix)
        });
        assert!(!files.is_empty(), "no {prefix}*.xml in {dir}");
        out.extend(files);
    }
    out.sort();
    out
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read(path: &Path) -> einvoice::Document {
    einvoice::read(&std::fs::read(path).unwrap())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Keeps a document that failed, to look at: its path.
fn dump(n: usize, xml: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("schema-invalid-{n}.xml"));
    std::fs::write(&path, xml).unwrap();
    path
}

#[test]
fn written_documents_are_schema_valid() {
    let schemas = Schemas::new();
    let mut checked = BTreeMap::<(&str, &str), usize>::new();
    let mut failures = Vec::new();
    let mut seen_gaps = vec![0; KNOWN_GAPS.len()];

    for path in fixtures() {
        let name = path
            .strip_prefix(fixture_dir())
            .unwrap_or(&path)
            .display()
            .to_string();
        let source = read(&path);
        for first in WRITERS {
            if !applies(&source.detected.profile, first.format) {
                continue;
            }
            let written = (first.write)(&source.invoice);
            let again = einvoice::read(written.as_bytes())
                .unwrap_or_else(|e| panic!("{name} as {}: {e}", first.name));
            assert_eq!(again.detected.format, first.format, "{name}");

            let mut documents = vec![(first, first.name.to_owned(), written)];
            for second in WRITERS {
                let route = format!("{}, read, {}", first.name, second.name);
                if applies(&again.detected.profile, second.format) {
                    documents.push((second, route, (second.write)(&again.invoice)));
                }
            }
            for (writer, route, xml) in documents {
                let (profile, report) = schemas.check(&xml);
                *checked.entry((writer.name, profile)).or_default() += 1;
                let mut errors = Vec::new();
                for error in &report.errors {
                    let gap = KNOWN_GAPS
                        .iter()
                        .position(|gap| gap.covers(writer.format, error));
                    match gap {
                        Some(gap) => seen_gaps[gap] += 1,
                        None => errors.push(error),
                    }
                }
                if !errors.is_empty() {
                    let file = dump(failures.len(), &xml);
                    failures.push(format!(
                        "{name} as {route} ({profile}), {}:\n{}",
                        file.display(),
                        lines(&errors)
                    ));
                }
            }
        }
    }

    for ((writer, profile), n) in &checked {
        eprintln!("{n:5}  {writer}, {profile}");
    }
    assert!(
        failures.is_empty(),
        "{} documents are not schema-valid:\n{}",
        failures.len(),
        failures.join("\n")
    );
    for (gap, seen) in KNOWN_GAPS.iter().zip(seen_gaps) {
        eprintln!("{seen:5}  known: {:?}: {}", gap.format, gap.why);
        assert!(
            seen > 0,
            "fixed, delete it from KNOWN_GAPS: {:?} {}: {}",
            gap.format,
            gap.element,
            gap.why
        );
    }
    // Nothing is left out silently: every writer, and every schema of the pack.
    for writer in WRITERS {
        assert!(
            checked.keys().any(|(name, _)| *name == writer.name),
            "{} was never checked",
            writer.name
        );
    }
    for profile in &pack_de::pack().profiles {
        for family in [SyntaxFamily::Cii, SyntaxFamily::Ubl] {
            let seen = checked.keys().any(|(writer, id)| {
                *id == profile.id && writer.starts_with("CII") == (family == SyntaxFamily::Cii)
            });
            assert!(
                seen || profile.syntax(family).is_none(),
                "no document for the {family:?} schema of {}",
                profile.id
            );
        }
    }
}

/// The check itself: every schema accepts a written document and refuses the
/// same document once it is broken, for the right element.
#[test]
fn broken_documents_are_refused() {
    let schemas = Schemas::new();
    let kosit = "kosit-xrechnung-testsuite/business-cases/standard/01.01a-INVOICE";
    for (fixture, format, profile) in [
        (
            "easy-bizz/zugferd/basic/invoice.xml",
            Format::Cii,
            "factur-x-1.10.0-basic",
        ),
        (
            "easy-bizz/zugferd/en16931/invoice.xml",
            Format::Cii,
            "factur-x-1.10.0-en16931",
        ),
        (
            "easy-bizz/zugferd/extended/shipping-costs.xml",
            Format::Cii,
            "factur-x-1.10.0-extended",
        ),
        (
            &*format!("{kosit}_uncefact.xml"),
            Format::Cii,
            "xrechnung-3.0.2",
        ),
        (
            &*format!("{kosit}_ubl.xml"),
            Format::UblInvoice,
            "xrechnung-3.0.2",
        ),
        (
            &*format!("{kosit}_ubl.xml"),
            Format::UblCreditNote,
            "xrechnung-3.0.2",
        ),
    ] {
        let mut invoice = read(&fixture_dir().join(fixture)).invoice;
        // It would come between the two elements below.
        invoice.extended.document_name = None;
        let xml = einvoice::write(&invoice, format);
        let (used, report) = schemas.check(&xml);
        assert_eq!(used, profile, "{fixture} as {format:?}");
        assert!(report.ok, "{fixture} as {format:?}: {:?}", report.errors);

        // The writer puts every element on a line of its own. `first` and
        // `second` follow each other and are both mandatory.
        let (first, second, amount) = match format {
            Format::Cii => ("ram:ID", "ram:TypeCode", "ram:DuePayableAmount"),
            _ => ("cbc:ID", "cbc:IssueDate", "cbc:PayableAmount"),
        };
        let lines: Vec<&str> = xml.lines().collect();
        let line_of = |name: &str, from: usize| {
            let tag = format!("<{name}");
            let found = lines[from..]
                .iter()
                .position(|line| line.trim_start().starts_with(&tag));
            from + found.unwrap_or_else(|| panic!("no {name} in {fixture} as {format:?}"))
        };
        let body = match format {
            Format::Cii => line_of("rsm:ExchangedDocument>", 0),
            _ => 0,
        };
        let at = line_of(first, body);
        assert_eq!(line_of(second, body), at + 1);
        let total = line_of(amount, body);

        let mut missing = lines.clone();
        missing.remove(at);
        let mut swapped = lines.clone();
        swapped.swap(at, at + 1);
        let mut unknown = lines.clone();
        let invented = lines[at].replace(first, &format!("{first}Invented"));
        unknown.insert(at, &invented);
        let mut value = lines.clone();
        let not_a_number = lines[total].replacen('>', ">about ", 1);
        value[total] = &not_a_number;

        for (what, broken, element) in [
            ("missing element", missing, second),
            ("wrong order", swapped, second),
            ("unknown element", unknown, &*format!("{first}Invented")),
            ("wrong value", value, amount),
        ] {
            let (_, report) = schemas.check(&broken.join("\n"));
            let context = format!("{what}, {profile} as {format:?}: {:?}", report.errors);
            assert!(!report.ok, "{context}");
            let error = &report.errors[0];
            assert_eq!(error.kind, FormatErrorKind::Schema, "{context}");
            let name = element.split(':').next_back();
            assert_eq!(error.element.as_deref().map(local_name), name, "{context}");
        }
    }
}
