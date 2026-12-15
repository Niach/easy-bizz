//! UBL credit notes: the official ones of KoSIT and CEN, which the Germany
//! pack already carries for its own tests, and our own Peppol BIS ones in
//! `tests/fixtures/easy-bizz`. Sources and licences: `tests/fixtures/README.md`.

use std::path::{Path, PathBuf};

use einvoice::model::Identifier;
use einvoice::{Format, Profile};
use einvoice_validate::Verdict;

fn crate_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The XML files of a directory whose names start with `prefix`.
fn files(dir: &str, prefix: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(crate_dir().join(dir))
        .unwrap_or_else(|e| panic!("{dir}: {e}"))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with(prefix) && name.ends_with(".xml")
        })
        .collect();
    out.sort();
    out
}

fn own(name: &str) -> String {
    let path = crate_dir().join("tests/fixtures/easy-bizz").join(name);
    std::fs::read_to_string(path).unwrap()
}

/// Reads a document, writes it in its own format and reads that again.
fn round_trip(path: &Path) -> einvoice::Document {
    let name = path.display();
    let read = |xml: &[u8]| einvoice::read(xml).unwrap_or_else(|e| panic!("{name}: {e}"));
    let source = read(&std::fs::read(path).unwrap());
    let written = einvoice::write(&source.invoice, source.detected.format);
    let again = read(written.as_bytes());
    assert_eq!(again.detected, source.detected, "{name}");
    assert!(again.invoice == source.invoice, "{name}: the model differs");
    source
}

#[test]
fn kosit_credit_notes_round_trip() {
    let files = files("../pack-de/fixtures/xrechnung-schematron/ubl-cn", "ubl-cn-");
    assert!(files.len() >= 90, "{} files", files.len());
    for path in &files {
        let document = round_trip(path);
        assert_eq!(document.detected.format, Format::UblCreditNote);
        assert!(
            matches!(document.detected.profile, Profile::XRechnung { .. }),
            "{}",
            path.display()
        );
    }
}

#[test]
fn cen_examples_round_trip() {
    let files = files("../pack-de/fixtures/en16931-examples/ubl", "ubl-tc434-");
    let credit_notes = files
        .iter()
        .map(|path| round_trip(path))
        .filter(|document| document.detected.format == Format::UblCreditNote)
        .count();
    assert_eq!((files.len(), credit_notes), (11, 1));
}

/// Our own credit notes keep the rules of EN 16931. The pack has no Peppol
/// BIS rules, so they are checked as plain EN 16931.
#[test]
fn own_credit_notes_keep_the_rules() {
    let validator = pack_de::pack().validator(Some("xrechnung-3.0.2")).unwrap();
    for name in [
        "peppol-credit-note-full_ubl.xml",
        "peppol-credit-note-minimal_ubl.xml",
    ] {
        let peppol = "#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0";
        let xml = own(name);
        assert!(xml.contains(peppol), "{name}");
        let report = validator.validate(xml.replace(peppol, "").as_bytes());
        assert_eq!(report.verdict, Verdict::Valid, "{name}: {report:#?}");
        assert!(report.rules.findings.is_empty(), "{name}: {report:#?}");
    }
}

/// Our own credit notes are formatted as the writer formats them, so every
/// element must come back, in its place.
#[test]
fn own_credit_notes_lose_nothing() {
    for name in [
        "peppol-credit-note-full_ubl.xml",
        "peppol-credit-note-minimal_ubl.xml",
    ] {
        let body = |xml: &str| -> Vec<String> {
            let start = xml.find("<cbc:CustomizationID>").unwrap();
            xml[start..].lines().map(|l| l.trim().to_owned()).collect()
        };
        let xml = own(name);
        let invoice = einvoice::read(xml.as_bytes()).unwrap().invoice;
        let written = einvoice::write(&invoice, Format::UblCreditNote);
        assert_eq!(body(&written), body(&xml), "{name}");
    }
}

/// The terms that a UBL credit note holds in another place than an invoice.
#[test]
fn credit_note_terms_are_read() {
    let document = einvoice::read(own("peppol-credit-note-full_ubl.xml").as_bytes()).unwrap();
    assert_eq!(document.detected.format, Format::UblCreditNote);
    assert_eq!(document.detected.profile, Profile::PeppolBis3);
    let credit_note = document.invoice;

    assert_eq!(credit_note.type_code, "381");
    // BT-9, in PaymentMeans: a credit note has no DueDate of its own.
    assert_eq!(
        credit_note.due_date.map(|d| d.to_string()).as_deref(),
        Some("2026-04-15")
    );
    // BT-11, an AdditionalDocumentReference: there is no ProjectReference.
    assert_eq!(credit_note.project_reference.as_deref(), Some("PROJ-3"));
    assert_eq!(
        credit_note.invoiced_object_identifier,
        Some(Identifier::with_scheme("METER-12", "MG"))
    );
    assert_eq!(credit_note.additional_documents.len(), 2);
    let preceding: Vec<&str> = credit_note
        .preceding_invoices
        .iter()
        .map(|invoice| invoice.reference.as_str())
        .collect();
    assert_eq!(preceding, ["INV-2026-0311", "INV-2026-0312"]);
    // BT-129, the CreditedQuantity.
    let quantities: Vec<String> = credit_note
        .lines
        .iter()
        .map(|line| format!("{} {}", line.quantity.unwrap_or_default(), line.unit_code))
        .collect();
    assert_eq!(quantities, ["5 H87", "2 H87"]);
}
