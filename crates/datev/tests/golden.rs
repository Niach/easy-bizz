//! Golden files: every file the writer produces from the accounting
//! crate's golden postings, byte for byte, and each one through the
//! validator. Regenerate with `UPDATE_GOLDEN=1 cargo test -p datev` and
//! review the diff.

mod common;

use accounting::Side;
use common::*;
use datev::csv::parse_line;
use datev::{
    Format, Report, buchungsstapel, check_beleglinks, master, package, validate_extf,
    validate_package,
};

fn assert_clean(name: &str, report: &Report) {
    assert!(report.findings.is_empty(), "{name} has findings:\n{report}");
}

fn text(bytes: &[u8]) -> String {
    encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
}

#[test]
fn buchungsstapel_per_period() {
    let ledger = ledger();
    let names: Vec<String> = ledger
        .batches()
        .map(|batch| {
            let file = buchungsstapel::write(batch, &settings()).unwrap();
            assert!(file.warnings.is_empty(), "{:?}", file.warnings);
            check_golden(&file.file_name, &file.bytes);
            let report = validate_extf(&file.bytes);
            assert_clean(&file.file_name, &report);
            assert_eq!(report.format, Some(Format::Buchungsstapel));
            assert_eq!(report.rows, batch.postings().len());
            assert_eq!(report.beleglinks.len(), batch.postings().len());
            file.file_name
        })
        .collect();
    assert_eq!(
        names,
        [
            "EXTF_Buchungsstapel_1001_1_2015-04.csv",
            "EXTF_Buchungsstapel_1001_1_2016-04.csv",
            "EXTF_Buchungsstapel_1001_1_2026-11.csv",
        ]
    );
}

#[test]
fn file_layout() {
    let ledger = ledger();
    let batch = ledger.batch(november()).unwrap();
    let file = buchungsstapel::write(batch, &settings()).unwrap();
    let t = text(&file.bytes);
    assert!(t.ends_with("\r\n"));
    assert_eq!(
        t.matches('\n').count(),
        t.matches("\r\n").count(),
        "CR/LF only"
    );
    let lines: Vec<&str> = t.split("\r\n").collect();
    assert_eq!(
        lines[0],
        "\"EXTF\";700;21;\"Buchungsstapel\";13;20261207093000000;;\"RE\";\"easybizz\";\"\";1001;1;20260101;4;20261101;20261130;\"easy-bizz 11/2026\";\"\";1;0;1;\"EUR\";;\"\";;;\"03\";;;\"\";\"\""
    );
    assert!(lines[1].starts_with("Umsatz (ohne Soll/Haben-Kz);Soll/Haben-Kennzeichen;"));
    let first = &reversed();
    let row = parse_line(lines[2]).unwrap();
    assert_eq!(row.len(), 125);
    assert_eq!(row[0].value, first.amount.to_string().replace('.', ","));
    assert_eq!(row[1].value, "S");
    assert_eq!(row[9].value, "0211", "Belegdatum TTMM");
    assert_eq!(row[113].value, "1", "Festschreibung of a locked batch");
    // The Beleglink as it stands in the file: inner quotes doubled.
    let guid = datev::beleglink::guid(first.source_document);
    assert!(lines[2].contains(&format!(";\"BEDI \"\"{guid}\"\"\";")));
}

#[test]
fn storno_is_generalumkehr_with_the_same_bu_key() {
    let ledger = ledger();
    let batch = ledger.batch(november()).unwrap();
    let file = buchungsstapel::write(batch, &settings()).unwrap();
    let t = text(&file.bytes);
    let rows: Vec<_> = t
        .split("\r\n")
        .skip(2)
        .filter(|l| !l.is_empty())
        .map(|l| parse_line(l).unwrap())
        .collect();
    let original = reversed();
    let storno = rows.last().unwrap();
    assert_eq!(storno[117].value, "1", "GU");
    assert_eq!(storno[9].value, "3011", "dated 30 Nov");
    assert_eq!(storno[13].value, format!("Storno {}", original.text));
    assert_eq!(storno[6].value, original.account.to_string());
    assert_eq!(storno[7].value, original.contra_account.to_string());
    assert_eq!(
        storno[1].value,
        if original.side == Side::Soll {
            "S"
        } else {
            "H"
        }
    );
    assert_eq!(
        storno[8].value,
        original.bu_key.map(|k| k.to_string()).unwrap_or_default()
    );
    assert!(rows[..rows.len() - 1].iter().all(|r| r[117].value == "0"));
}

#[test]
fn debitoren_kreditoren() {
    let (accounts, addresses) = personal_accounts();
    let file = master::debitoren_kreditoren(&accounts, &addresses, &settings()).unwrap();
    check_golden(&file.file_name, &file.bytes);
    assert_eq!(file.file_name, "EXTF_Debitoren_Kreditoren_1001_1.csv");
    let report = validate_extf(&file.bytes);
    assert_clean(&file.file_name, &report);
    assert_eq!(report.rows, 2);
    let t = text(&file.bytes);
    let row = parse_line(t.split("\r\n").nth(2).unwrap()).unwrap();
    assert_eq!(row.len(), 254);
    assert_eq!(row[0].value, "10000", "Debitor first, in account order");
}

#[test]
fn kontenbeschriftungen() {
    let file = master::kontenbeschriftungen(&labels(), &settings()).unwrap();
    check_golden(&file.file_name, &file.bytes);
    assert_clean(&file.file_name, &validate_extf(&file.bytes));
    // Windows-1252: ü is 0xFC, € 0x80; the label's quotes doubled.
    assert!(file.bytes.contains(&0xfc) && file.bytes.contains(&0x80));
    assert!(text(&file.bytes).contains("\"Bürobedarf \"\"Filiale Nord\"\"\""));
}

#[test]
fn beleg_zip() {
    let docs = documents();
    let pkg = package::write(&docs, &package_settings()).unwrap();
    check_golden("document.xml", pkg.document_xml.as_bytes());
    let report = validate_package(&pkg.zip);
    assert_clean(&pkg.file_name, &report);

    // Every file is in the ZIP unchanged; the e-invoice XML is the
    // original, listed first.
    let entries = datev::zip::read(&pkg.zip, 1 << 24).unwrap();
    for (doc, packed) in docs.iter().zip(&pkg.files) {
        let e = entries.iter().find(|e| e.name == packed.name).unwrap();
        assert_eq!(e.data, doc.bytes);
        assert!(packed.name.starts_with(&datev::beleglink::guid(doc.guid)));
    }
    assert!(pkg.files[0].name.ends_with(".xml") && pkg.files[1].name.ends_with(".pdf"));

    // Every Beleglink of every batch resolves to a document of the package.
    let ledger = ledger();
    for batch in ledger.batches() {
        let file = buchungsstapel::write(batch, &settings()).unwrap();
        let links = validate_extf(&file.bytes);
        assert_eq!(check_beleglinks(&links, &report), vec![]);
    }
}
