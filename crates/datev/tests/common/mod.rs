//! Fixtures from the accounting crate's golden postings: an incoming and an
//! outgoing e-invoice (pack-de fixtures) and a synthetic month of Z-Bons.
//! No real shop data.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use accounting::posting::AccountNumber;
use accounting::{Direction, Ledger, Outcome, Party, PartyRole, Period, PersonalAccount, Posting};
use chrono::{NaiveDate, NaiveDateTime};
use datev::{AccountLabel, DocumentFile, PackageSettings, Settings};

pub const INCOMING: &str = "kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml";
pub const OUTGOING: &str = "kosit-testsuite/standard/01.05a-INVOICE_ubl.xml";

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// `crates/accounting/tests/fixtures/golden/<name>.json`, parsed.
pub fn accounting_golden<T: serde::de::DeserializeOwned>(name: &str) -> T {
    let path = manifest()
        .join("../accounting/tests/fixtures/golden")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

/// `crates/pack-de/fixtures/<rel>`.
pub fn pack_de_fixture(rel: &str) -> PathBuf {
    manifest().join("../pack-de/fixtures").join(rel)
}

/// The export time of every fixture file.
pub fn created_at() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, 7)
        .unwrap()
        .and_hms_milli_opt(9, 30, 0, 0)
        .unwrap()
}

/// A synthetic client: Berater 1001, Mandant 1, SKR03, Sachkontenlänge 4.
pub fn settings() -> Settings {
    Settings::new(1001, 1, created_at())
}

pub fn incoming() -> Outcome {
    accounting_golden("invoice-incoming-01.01a")
}

pub fn outgoing() -> Outcome {
    accounting_golden("invoice-outgoing-01.05a")
}

pub fn z_bons() -> Vec<Outcome> {
    accounting_golden("z-bons-2026-11")
}

pub fn november() -> Period {
    Period::new(2026, 11)
}

/// The Z-Bon posting the fixture reverses.
pub fn reversed() -> Posting {
    z_bons()[0].postings()[0].clone()
}

/// The books: both invoices, every sure Z-Bon proposal (the reviews stay
/// in the inbox), one Z-Bon posting reversed on 30 Nov, November locked on
/// 1 Dec.
pub fn ledger() -> Ledger {
    let mut ledger = Ledger::new();
    for o in [incoming(), outgoing()].into_iter().chain(z_bons()) {
        if o.is_proposal() {
            ledger.post_all(o.postings().to_vec()).unwrap();
        }
    }
    ledger
        .reverse(
            reversed().id,
            NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
        )
        .unwrap();
    ledger.lock(
        november(),
        NaiveDate::from_ymd_opt(2026, 12, 1)
            .unwrap()
            .and_hms_opt(9, 0, 0)
            .unwrap(),
    );
    ledger
}

fn read_invoice(rel: &str) -> einvoice::Invoice {
    let xml = std::fs::read(pack_de_fixture(rel)).unwrap();
    einvoice::read(&xml).unwrap().invoice
}

fn new_account(o: &Outcome) -> PersonalAccount {
    match o {
        Outcome::Proposal(p) => p.new_personal_account.clone().unwrap(),
        Outcome::NeedsReview(_) => panic!("expected a proposal"),
    }
}

/// The two personal accounts and their addresses from the invoices.
pub fn personal_accounts() -> (Vec<PersonalAccount>, BTreeMap<AccountNumber, Party>) {
    let kreditor = new_account(&incoming());
    let debitor = new_account(&outgoing());
    assert_eq!(kreditor.role, PartyRole::Kreditor);
    assert_eq!(debitor.role, PartyRole::Debitor);
    let mut addresses = BTreeMap::new();
    addresses.insert(
        kreditor.number,
        Party::from_seller(&read_invoice(INCOMING).seller),
    );
    addresses.insert(
        debitor.number,
        Party::from_buyer(&read_invoice(OUTGOING).buyer),
    );
    (vec![kreditor, debitor], addresses)
}

/// Two individual labels: one with umlauts, one with quotes and a euro
/// sign in its long label.
pub fn labels() -> Vec<AccountLabel> {
    vec![
        AccountLabel {
            account: 1361,
            label: "Geldtransit Kasse Süd".into(),
            long_label: None,
        },
        AccountLabel {
            account: 4931,
            label: "Bürobedarf \"Filiale Nord\"".into(),
            long_label: Some("Bürobedarf der Filiale Nord, Kleinbeträge bis 250 €".into()),
        },
    ]
}

/// A tiny valid one-page PDF showing `title` (a synthetic stand-in for the
/// vault's rendering).
pub fn fake_pdf(title: &str) -> Vec<u8> {
    let content = format!("BT /F1 14 Tf 72 770 Td ({title}) Tj ET");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let xref = pdf.len();
    pdf.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for o in offsets {
        pdf.push_str(&format!("{o:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    pdf.into_bytes()
}

/// The vault documents behind the booked postings: each invoice as its
/// XML (the original) plus a PDF, each Z-Bon as a PDF.
pub fn documents() -> Vec<DocumentFile> {
    let mut docs = Vec::new();
    for (outcome, rel, direction) in [
        (incoming(), INCOMING, Direction::Incoming),
        (outgoing(), OUTGOING, Direction::Outgoing),
    ] {
        let guid = outcome.postings()[0].source_document;
        let name = rel.rsplit('/').next().unwrap();
        docs.push(DocumentFile {
            guid,
            filename: name.into(),
            bytes: std::fs::read(pack_de_fixture(rel)).unwrap(),
            direction: Some(direction),
        });
        docs.push(DocumentFile {
            guid,
            filename: name.replace(".xml", ".pdf"),
            bytes: fake_pdf(name),
            direction: Some(direction),
        });
    }
    for o in z_bons().iter().filter(|o| o.is_proposal()) {
        let p = &o.postings()[0];
        docs.push(DocumentFile {
            guid: p.source_document,
            filename: format!("Z-Bon {}.pdf", p.document_field_1),
            bytes: fake_pdf(&p.text),
            direction: None,
        });
    }
    docs
}

pub fn package_settings() -> PackageSettings {
    PackageSettings::new(created_at(), "Belege", "Export 2026-12-07")
}

/// `tests/golden/<name>`, compared byte for byte; `UPDATE_GOLDEN=1`
/// rewrites it.
pub fn check_golden(name: &str, bytes: &[u8]) {
    let path = manifest().join("tests/golden").join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, bytes).unwrap();
        return;
    }
    let expected = std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (run with UPDATE_GOLDEN=1)", path.display()));
    assert!(
        expected == bytes,
        "{} differs from the golden file; actual (as Windows-1252):\n{}",
        path.display(),
        encoding_rs::WINDOWS_1252.decode(bytes).0
    );
}
