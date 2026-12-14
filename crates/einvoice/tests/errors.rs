//! Everything the codecs reject is a typed [`FormatError`].

use einvoice::FormatError;

const CII: &str = r#"xmlns:rsm="urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100" xmlns:ram="urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100" xmlns:udt="urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100""#;

fn kosit(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/kosit-xrechnung-testsuite/business-cases/standard/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn not_xml() {
    for doc in ["", "%PDF-1.7", "<a><b></a>", "<a>&nbsp;</a>"] {
        assert!(
            matches!(
                einvoice::read(doc.as_bytes()),
                Err(FormatError::NotXml { .. })
            ),
            "{doc:?}"
        );
    }
    assert!(matches!(
        einvoice::detect(b"\xff\xfe<\x00a\x00/>"),
        Err(FormatError::NotXml { .. })
    ));
}

#[test]
fn wrong_root() {
    assert_eq!(
        einvoice::detect(
            br#"<Order xmlns="urn:oasis:names:specification:ubl:schema:xsd:Order-2"/>"#
        ),
        Err(FormatError::UnknownRoot {
            namespace: "urn:oasis:names:specification:ubl:schema:xsd:Order-2".into(),
            name: "Order".into(),
        })
    );
    // The right local name in the wrong namespace is still the wrong root.
    assert!(matches!(
        einvoice::detect(b"<Invoice/>"),
        Err(FormatError::UnknownRoot { .. })
    ));
}

#[test]
fn zugferd_1_is_unsupported() {
    let doc =
        r#"<rsm:CrossIndustryDocument xmlns:rsm="urn:ferd:CrossIndustryDocument:invoice:1p0"/>"#;
    assert!(matches!(
        einvoice::read(doc.as_bytes()),
        Err(FormatError::UnsupportedSyntax(_))
    ));
}

#[test]
fn codec_for_the_other_syntax() {
    let ubl = kosit("01.01a-INVOICE_ubl.xml");
    assert_eq!(
        einvoice::cii::read(ubl.as_bytes()),
        Err(FormatError::WrongSyntax {
            expected: "CII",
            found: "UBL",
        })
    );
    let cii = kosit("01.01a-INVOICE_uncefact.xml");
    assert!(matches!(
        einvoice::ubl::read(cii.as_bytes()),
        Err(FormatError::WrongSyntax { .. })
    ));
}

#[test]
fn missing_mandatory_structure() {
    let doc = format!(
        "<rsm:CrossIndustryInvoice {CII}><rsm:ExchangedDocumentContext/></rsm:CrossIndustryInvoice>"
    );
    assert_eq!(
        einvoice::detect(doc.as_bytes()),
        Err(FormatError::MissingElement {
            path: "CrossIndustryInvoice/ExchangedDocumentContext/GuidelineSpecifiedDocumentContextParameter/ID".into()
        })
    );

    let cii = kosit("01.01a-INVOICE_uncefact.xml");
    let without_total = cii
        .replace("<ram:DuePayableAmount>", "<ram:Ignored>")
        .replace("</ram:DuePayableAmount>", "</ram:Ignored>");
    assert_eq!(
        einvoice::read(without_total.as_bytes()),
        Err(FormatError::MissingElement {
            path: "SpecifiedTradeSettlementHeaderMonetarySummation/DuePayableAmount".into()
        })
    );
}

#[test]
fn invalid_values() {
    let cii = kosit("01.01a-INVOICE_uncefact.xml");
    let bad_amount = cii.replacen("<ram:DuePayableAmount>", "<ram:DuePayableAmount>1,5", 1);
    assert!(matches!(
        einvoice::read(bad_amount.as_bytes()),
        Err(FormatError::InvalidValue {
            expected: "decimal",
            ..
        })
    ));
    let ubl = kosit("01.01a-INVOICE_ubl.xml");
    let issue = ubl
        .split("<cbc:IssueDate>")
        .nth(1)
        .unwrap()
        .split('<')
        .next()
        .unwrap();
    let bad_date = ubl.replacen(issue, "02.01.2024", 1);
    assert!(matches!(
        einvoice::read(bad_date.as_bytes()),
        Err(FormatError::InvalidValue { .. })
    ));
}

#[test]
fn business_rule_violations_still_read() {
    // A wrong total is a business-rule finding (BR-CO-16), not a format
    // error: the codec reads what is written.
    let cii = kosit("01.01a-INVOICE_uncefact.xml");
    let due = cii
        .split("<ram:DuePayableAmount>")
        .nth(1)
        .unwrap()
        .split('<')
        .next()
        .unwrap();
    let wrong = cii.replace(
        &format!("<ram:DuePayableAmount>{due}<"),
        "<ram:DuePayableAmount>0.01<",
    );
    let doc = einvoice::read(wrong.as_bytes()).unwrap();
    assert_eq!(doc.invoice.totals.amount_due.to_string(), "0.01");
}
