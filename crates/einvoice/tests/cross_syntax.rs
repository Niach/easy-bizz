//! The KoSIT test suite ships each business case in CII and UBL. Where both
//! files carry the same content, both codecs must read them to the same
//! model: this checks the two mappings against each other, term by term.
//!
//! The other pairs differ in their source data (checked by hand on
//! 2026-12-02): placeholder values (`Dummywert` order references, swapped
//! city and post code, different street placeholders), optional zero
//! totals present in one syntax only, and terms present in one file only
//! (a second preceding invoice, a payee legal registration, a line ID vs a
//! global ID).

use std::path::Path;

use einvoice::Format;

/// Pairs whose CII and UBL files hold the same EN 16931 content.
const SAME_CONTENT: &[(&str, &str)] = &[
    ("business-cases/standard", "01.01a-INVOICE"),
    ("business-cases/standard", "01.03a-INVOICE"),
    ("business-cases/standard", "01.04a-INVOICE"),
    ("business-cases/standard", "01.05a-INVOICE"),
    ("business-cases/standard", "01.06a-INVOICE"),
    ("business-cases/standard", "01.07a-INVOICE"),
    ("business-cases/standard", "01.14a-INVOICE"),
    ("business-cases/standard", "01.15a-INVOICE"),
    ("business-cases/standard", "01.17a-INVOICE"),
    ("business-cases/standard", "01.18a-INVOICE"),
    ("business-cases/standard", "01.19a-INVOICE"),
    ("business-cases/standard", "02.05a-INVOICE"),
    ("business-cases/standard", "02.06a-INVOICE"),
    ("business-cases/standard", "03.02a-INVOICE"),
    ("business-cases/standard", "03.03a-INVOICE"),
    ("business-cases/standard", "03.04a-INVOICE"),
    ("business-cases/standard", "03.05a-INVOICE"),
    ("technical-cases/cius", "01.06_minimal_test"),
];

#[test]
fn cii_and_ubl_read_to_the_same_model() {
    for (dir, stem) in SAME_CONTENT {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/kosit-xrechnung-testsuite")
            .join(dir);
        let read = |suffix: &str| {
            let bytes = std::fs::read(base.join(format!("{stem}{suffix}"))).unwrap();
            einvoice::read(&bytes).unwrap().invoice
        };
        let (cii, ubl) = (read("_uncefact.xml"), read("_ubl.xml"));
        assert!(cii == ubl, "{stem}: CII and UBL models differ");
        assert!(!cii.lines.is_empty());
    }
}

/// BT-8 has one code list in the model (UNTDID 2005) and another one in CII
/// (UNTDID 2475).
#[test]
fn tax_point_date_code_is_translated_for_cii() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/kosit-xrechnung-testsuite/technical-cases/cius")
        .join("01.02_comprehensive_test_ubl.xml");
    let invoice = einvoice::read(&std::fs::read(path).unwrap())
        .unwrap()
        .invoice;
    for (ubl, cii) in [("3", "5"), ("35", "29"), ("432", "72")] {
        let mut invoice = invoice.clone();
        invoice.tax_point_date_code = Some(ubl.to_owned());
        let xml = einvoice::write(&invoice, Format::UblInvoice);
        assert!(xml.contains(&format!("<cbc:DescriptionCode>{ubl}<")));
        assert_eq!(einvoice::read(xml.as_bytes()).unwrap().invoice, invoice);
        let xml = einvoice::write(&invoice, Format::Cii);
        assert!(xml.contains(&format!("<ram:DueDateTypeCode>{cii}<")));
        let again = einvoice::read(xml.as_bytes()).unwrap().invoice;
        assert_eq!(again.tax_point_date_code.as_deref(), Some(ubl));
    }
}
