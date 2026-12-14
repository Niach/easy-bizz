//! The validator on broken files: each mutation of a good file must be
//! caught. Also DATEV's own example headers, and (with `DATEV_SAMPLES` set
//! to the unpacked "Musterdaten DATEV-Format") DATEV's sample files.

mod common;

use common::*;
use datev::csv::{parse_line, quote};
use datev::spec::Format;
use datev::{
    Report, Severity, buchungsstapel, check_beleglinks, master, package, validate_extf,
    validate_package,
};

fn decode(bytes: &[u8]) -> String {
    encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
}

fn encode(text: &str) -> Vec<u8> {
    encoding_rs::WINDOWS_1252.encode(text).0.into_owned()
}

fn november_file() -> String {
    let ledger = ledger();
    let file = buchungsstapel::write(ledger.batch(november()).unwrap(), &settings()).unwrap();
    decode(&file.bytes)
}

/// Line `line` (from 1) with field `field` (from 1) replaced by `raw`, as
/// it stands in the file.
fn with_field(text: &str, line: usize, field: usize, raw: &str) -> String {
    let mut lines: Vec<String> = text.split("\r\n").map(str::to_owned).collect();
    let mut fields: Vec<String> = parse_line(&lines[line - 1])
        .unwrap()
        .into_iter()
        .map(|f| if f.quoted { quote(&f.value) } else { f.value })
        .collect();
    fields[field - 1] = raw.to_owned();
    lines[line - 1] = fields.join(";");
    lines.join("\r\n")
}

fn errors(r: &Report) -> Vec<String> {
    r.errors().map(ToString::to_string).collect()
}

fn assert_error(text: &str, needle: &str) {
    let r = validate_extf(&encode(text));
    assert!(
        r.errors().any(|f| f.message.contains(needle)),
        "expected an error containing {needle:?}, got:\n{r}"
    );
}

#[test]
fn the_good_file_is_clean() {
    let r = validate_extf(&encode(&november_file()));
    assert!(r.findings.is_empty(), "{r}");
}

#[test]
fn line_ends_must_be_crlf() {
    let t = november_file().replace("\r\n", "\n");
    assert_error(&t, "CR/LF");
}

#[test]
fn beleglink_with_single_inner_quotes_is_refused() {
    let t = november_file();
    let guid = "E0A08953-FBAA-4054-AF36-993D5D68F040";
    // Inner quotes not doubled: breaks the CSV field.
    assert_error(
        &with_field(&t, 3, 20, &format!("\"BEDI \"{guid}\"\"")),
        "after the closing quote",
    );
    // No quotes around the GUID.
    assert_error(
        &with_field(&t, 3, 20, &quote(&format!("BEDI {guid}"))),
        "Beleglink",
    );
    // Not a GUID.
    assert_error(&with_field(&t, 3, 20, &quote("BEDI \"1234\"")), "GUID");
}

#[test]
fn belegdatum_outside_the_period() {
    assert_error(
        &with_field(&november_file(), 3, 10, "0112"),
        "outside the header's period",
    );
    assert_error(&with_field(&november_file(), 3, 10, "3102"), "not a date");
}

#[test]
fn account_longer_than_sachkontenlaenge_plus_one() {
    assert_error(
        &with_field(&november_file(), 3, 7, "123456"),
        "longer than Sachkontenlänge",
    );
}

#[test]
fn amount_rules() {
    let t = november_file();
    assert_error(&with_field(&t, 3, 1, "0,00"), "must not be zero");
    assert_error(&with_field(&t, 3, 1, "12.50"), "Umsatz");
    assert_error(&with_field(&t, 3, 1, "-12,50"), "Umsatz");
    assert_error(&with_field(&t, 3, 2, &quote("X")), "Soll/Haben");
}

#[test]
fn required_fields_and_counts() {
    let t = november_file();
    assert_error(&with_field(&t, 3, 7, ""), "Konto is required");
    let short = t.replacen(";\r\n", "\r\n", 1);
    assert_error(&short, "fields, the format has 125");
    assert_error(
        &with_field(&t, 1, 22, "\"EUR\";\"x\""),
        "the header has 32 fields",
    );
}

#[test]
fn header_checks() {
    let t = november_file();
    assert_error(&with_field(&t, 1, 11, "999"), "Beraternummer");
    assert_error(&with_field(&t, 1, 14, "9"), "Sachkontenlänge");
    assert_error(&with_field(&t, 1, 5, "12"), "version");
    assert_error(&with_field(&t, 1, 16, "20270131"), "fiscal year");
    assert_error(&with_field(&t, 1, 15, "20261131"), "not a valid date");
    let r = validate_extf(&encode(&with_field(&t, 1, 21, "")));
    assert!(r.is_ok());
    assert!(r.warnings().any(|w| w.message.contains("default is 1")));
}

#[test]
fn belegfeld_characters() {
    assert_error(
        &with_field(&november_file(), 3, 11, &quote("RE 2024.001")),
        "Belegfeld 1",
    );
}

#[test]
fn utf8_without_bom_is_a_warning() {
    let file = master::kontenbeschriftungen(&labels(), &settings()).unwrap();
    let utf8 = decode(&file.bytes).into_bytes();
    let r = validate_extf(&utf8);
    assert!(
        r.warnings()
            .any(|w| w.message.contains("UTF-8 without a BOM")),
        "{r}"
    );
    let mut bom = vec![0xef, 0xbb, 0xbf];
    bom.extend_from_slice(&utf8);
    let r = validate_extf(&bom);
    assert!(
        r.is_ok() && r.warnings().any(|w| w.message.contains("KrStaPv")),
        "{r}"
    );
}

#[test]
fn master_data_account_lengths() {
    let (accounts, addresses) = personal_accounts();
    let file = master::debitoren_kreditoren(&accounts, &addresses, &settings()).unwrap();
    assert_error(
        &with_field(&decode(&file.bytes), 3, 1, "1000"),
        "personal account",
    );
    let file = master::kontenbeschriftungen(&labels(), &settings()).unwrap();
    assert_error(
        &with_field(&decode(&file.bytes), 3, 1, "10000"),
        "Debitoren/Kreditoren",
    );
}

#[test]
fn datev_example_headers_pass() {
    for header in &datev::spec::header_spec().examples {
        let fields = parse_line(header).unwrap();
        let format = Format::from_category(fields[2].value.parse().unwrap()).unwrap();
        let columns: Vec<String> = format
            .spec()
            .fields
            .iter()
            .map(|f| f.column.clone())
            .collect();
        let file = format!("{header}\r\n{}\r\n", columns.join(";"));
        let r = validate_extf(&encode(&file));
        assert!(r.is_ok(), "{header}:\n{r}");
    }
}

fn package_bytes() -> Vec<u8> {
    package::write(&documents(), &package_settings())
        .unwrap()
        .zip
}

fn repack(edit: impl FnOnce(&mut Vec<datev::zip::Entry>)) -> Vec<u8> {
    let mut entries = datev::zip::read(&package_bytes(), 1 << 24).unwrap();
    edit(&mut entries);
    let mut w = datev::zip::ZipWriter::new(created_at());
    for e in &entries {
        w.add(&e.name, &e.data);
    }
    w.finish()
}

fn edit_document_xml(f: impl FnOnce(String) -> String) -> Vec<u8> {
    repack(|entries| {
        let e = entries
            .iter_mut()
            .find(|e| e.name == "document.xml")
            .unwrap();
        e.data = f(String::from_utf8(e.data.clone()).unwrap()).into_bytes();
    })
}

fn assert_package_error(zip: &[u8], needle: &str) {
    let r = validate_package(zip);
    assert!(
        r.errors().any(|f| f.message.contains(needle)),
        "expected an error containing {needle:?}, got:\n{r}"
    );
}

#[test]
fn package_checks() {
    assert!(validate_package(&package_bytes()).findings.is_empty());
    assert_package_error(
        &repack(|e| e.retain(|e| !e.name.ends_with(".pdf"))),
        "is not in the package",
    );
    assert_package_error(
        &repack(|e| e.retain(|e| e.name != "document.xml")),
        "exactly one document.xml",
    );
    let r = validate_package(&repack(|e| {
        e.push(datev::zip::Entry {
            name: "extra.pdf".into(),
            data: fake_pdf("x"),
        })
    }));
    assert!(
        r.is_ok()
            && r.warnings()
                .any(|w| w.message.contains("not in document.xml")),
        "{r}"
    );
    assert_package_error(
        &repack(|e| {
            e.push(datev::zip::Entry {
                name: "sub/x.pdf".into(),
                data: vec![],
            })
        }),
        "no folders",
    );
    assert_package_error(
        &edit_document_xml(|x| x.replacen("guid=\"", "guid=\"X", 1)),
        "is not a GUID",
    );
    assert_package_error(
        &edit_document_xml(|x| x.replacen("processID=\"2\"", "processID=\"\"", 1)),
        "empty attribute",
    );
    assert_package_error(
        &edit_document_xml(|x| x.replace("<header>", "<header><description>Ł</description>")),
        "allowed set",
    );
    assert_package_error(
        &edit_document_xml(|x| {
            x.replacen(
                "      <repository>",
                "      <keywords>k</keywords>\n      <repository>",
                1,
            )
        }),
        "out of order",
    );
    assert_package_error(
        &edit_document_xml(|x| x.replace("v06.0", "v03.0")),
        "namespace",
    );
}

#[test]
fn beleglinks_without_documents() {
    let ledger = ledger();
    let file = buchungsstapel::write(ledger.batch(november()).unwrap(), &settings()).unwrap();
    let links = validate_extf(&file.bytes);
    let only_invoices: Vec<_> = documents()
        .into_iter()
        .filter(|d| d.direction.is_some())
        .collect();
    let pkg = package::write(&only_invoices, &package_settings()).unwrap();
    let missing = check_beleglinks(&links, &validate_package(&pkg.zip));
    assert_eq!(missing.len(), links.beleglinks.len());
    assert!(
        missing
            .iter()
            .all(|f| f.severity == Severity::Error && f.field == Some(20))
    );
}

/// DATEV's sample files (not committed: DATEV's material), when
/// `DATEV_SAMPLES` points at the unpacked "Musterdaten DATEV-Format":
/// no errors, only the warnings where DATEV's samples are looser than its
/// own expressions.
#[test]
fn datev_samples() {
    let Some(dir) = std::env::var_os("DATEV_SAMPLES") else {
        return;
    };
    for (name, format) in [
        ("EXTF_Buchungsstapel.csv", Format::Buchungsstapel),
        ("EXTF_DebKred_Stamm.csv", Format::DebitorenKreditoren),
        (
            "EXTF_Sachkontobeschriftungen.csv",
            Format::Kontenbeschriftungen,
        ),
    ] {
        let bytes = std::fs::read(std::path::Path::new(&dir).join(name)).unwrap();
        let r = validate_extf(&bytes);
        println!("{name}:\n{r}");
        assert_eq!(r.format, Some(format), "{name}");
        assert!(r.rows > 0, "{name}");
        assert_eq!(errors(&r), Vec::<String>::new(), "{name}");
    }
}
