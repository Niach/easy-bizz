//! The two layers of the report on real documents: a format error is never a
//! rule finding and a rule violation is never a format error.

use std::path::PathBuf;
use std::sync::OnceLock;

use einvoice_validate::{
    FindingKind, FormatErrorKind, Level, RulesStatus, Severity, Syntax, Validator, Verdict,
};

fn validator() -> &'static Validator {
    static V: OnceLock<Validator> = OnceLock::new();
    V.get_or_init(|| pack_de::pack().validator(None).expect("default profile"))
}

fn fixture(path: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(path);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn valid_xrechnung_ubl_and_cii() {
    for (path, syntax) in [
        (
            "kosit-testsuite/standard/01.01a-INVOICE_ubl.xml",
            Syntax::UblInvoice,
        ),
        (
            "kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml",
            Syntax::Cii,
        ),
    ] {
        let r = validator().validate(&fixture(path));
        assert_eq!(r.verdict, Verdict::Valid, "{path}: {r:#?}");
        assert!(r.format.ok && r.format.errors.is_empty());
        assert_eq!(r.format.syntax, Some(syntax));
        assert_eq!(r.rules.status, RulesStatus::Passed);
        assert!(
            r.rules
                .scenario
                .as_deref()
                .unwrap()
                .starts_with("EN16931 XRechnung")
        );
        assert_eq!(r.profile.id, "xrechnung-3.0.2");
        assert!(r.versions.engine.starts_with("einvoice-validator"));
        assert!(r.versions.artefacts.iter().any(|a| a.licence == "EUPL-1.2"));
    }
}

#[test]
fn profile_levels_override_schematron_severity() {
    // CVD: BR-CL-13 is fatal in the CEN Schematron, information in the CVD scenario.
    let r = validator().validate(&fixture(
        "kosit-testsuite/technical-cases/cvd/02.01a-cvd_INVOICE_ubl.xml",
    ));
    assert_eq!(r.verdict, Verdict::Valid);
    let f = r
        .rules
        .findings
        .iter()
        .find(|f| f.rule_id.as_deref() == Some("BR-CL-13"))
        .expect("BR-CL-13");
    assert_eq!(f.severity, Severity::Fatal);
    assert_eq!(f.flag.as_deref(), Some("fatal"));
    assert_eq!(f.level, Level::Information);
    assert_eq!(f.kind, FindingKind::FailedAssert);
    assert_eq!(f.artefact, "EN16931-UBL");
    assert!(f.location.contains("ItemClassificationCode"));
    assert!(f.message.contains("UNTDID 7143"));
}

#[test]
fn rule_errors_are_rule_findings_not_format_errors() {
    let r = validator().validate(&fixture("format-negative/cii-rules-missing-typecode.xml"));
    assert_eq!(r.verdict, Verdict::RuleErrors);
    assert!(r.format.ok, "{:#?}", r.format);
    assert_eq!(r.rules.status, RulesStatus::Failed);
    let ids = r.rules.rule_ids();
    assert!(
        ids.contains(&"BR-04") && ids.contains(&"CII-SR-014"),
        "{ids:?}"
    );
    assert!(r.rules.count(Level::Error) >= 2);
    assert!(
        r.rules
            .findings
            .iter()
            .any(|f| f.rule_id.as_deref() == Some("BR-DE-17")
                && f.severity == Severity::Warning
                && f.level == Level::Warning)
    );
}

#[test]
fn schema_errors_are_format_errors_and_stop_the_rules() {
    for path in [
        "format-negative/ubl-schema-invalid-element.xml",
        "format-negative/cii-schema-invalid-element.xml",
    ] {
        let r = validator().validate(&fixture(path));
        assert_eq!(r.verdict, Verdict::NotAnEInvoice, "{path}");
        assert!(!r.format.ok);
        assert!(r.format.syntax.is_some());
        let e = &r.format.errors[0];
        assert_eq!(e.kind, FormatErrorKind::Schema);
        assert!(
            e.line.is_some() && e.element.is_some() && e.code.is_some(),
            "{e:?}"
        );
        assert_eq!(r.rules.status, RulesStatus::NotRun);
        assert!(r.rules.findings.is_empty());
    }
}

#[test]
fn not_xml_is_not_an_e_invoice() {
    for (path, kind) in [
        (
            "format-negative/not-well-formed.xml",
            FormatErrorKind::NotWellFormed,
        ),
        (
            "format-negative/not-xml.xml",
            FormatErrorKind::NotWellFormed,
        ),
        ("format-negative/empty.xml", FormatErrorKind::NotWellFormed),
        (
            "format-negative/ubl-doctype.xml",
            FormatErrorKind::NotWellFormed,
        ),
        (
            "format-negative/ubl-invalid-utf-8-bytes.xml",
            FormatErrorKind::Encoding,
        ),
        (
            "format-negative/wrong-root-ubl-order.xml",
            FormatErrorKind::UnknownSyntax,
        ),
    ] {
        let r = validator().validate(&fixture(path));
        assert_eq!(r.verdict, Verdict::NotAnEInvoice, "{path}");
        assert_eq!(r.format.errors.len(), 1, "{path}: {:?}", r.format.errors);
        assert_eq!(
            r.format.errors[0].kind, kind,
            "{path}: {:?}",
            r.format.errors
        );
        assert_eq!(r.rules.status, RulesStatus::NotRun);
    }
}

#[test]
fn other_encodings_are_read() {
    for path in [
        "format-negative/ubl-valid-iso-8859-1.xml",
        "format-negative/ubl-valid-utf-16.xml",
        "format-negative/ubl-valid-iso-8859-2.xml",
        "format-negative/ubl-valid-windows-1250.xml",
        "format-negative/ubl-valid-ibm850.xml",
    ] {
        assert_eq!(
            validator().validate(&fixture(path)).verdict,
            Verdict::Valid,
            "{path}"
        );
    }
}

#[test]
fn bytes_without_a_character_are_an_encoding_error() {
    for path in [
        "format-negative/ubl-windows-1250-undefined-byte.xml",
        "format-negative/ubl-valid-shift-jis.xml",
        "format-negative/ubl-valid-ebcdic-ibm273.xml",
        "format-negative/ubl-unknown-encoding.xml",
    ] {
        let r = validator().validate(&fixture(path));
        assert_eq!(r.verdict, Verdict::NotAnEInvoice, "{path}");
        assert_eq!(r.format.errors[0].kind, FormatErrorKind::Encoding, "{path}");
    }
}

#[test]
fn signatures_are_validated_strictly() {
    for (path, element) in [
        ("ubl-signed-xades-invalid.xml", "SigningTime"),
        ("ubl-signed-xmldsig-invalid.xml", "Object"),
        ("ubl-xades-invalid-alone.xml", "Unknown"),
    ] {
        let r = validator().validate(&fixture(&format!("format-negative/{path}")));
        assert_eq!(r.verdict, Verdict::NotAnEInvoice, "{path}");
        let e = &r.format.errors[0];
        assert_eq!(e.kind, FormatErrorKind::Schema, "{path}");
        assert!(
            e.element.as_deref().is_some_and(|n| n.ends_with(element)),
            "{path}: {e:?}"
        );
    }
    let r = validator().validate(&fixture("format-negative/ubl-signed-xades-valid.xml"));
    assert!(r.format.ok, "{:#?}", r.format);
}

/// Nesting beyond the bound never passes and never overflows the stack.
#[test]
fn deep_nesting_is_not_accepted() {
    let deepest = fixture("format-negative/ubl-nesting-256.xml");
    assert_eq!(validator().validate(&deepest).verdict, Verdict::Valid);

    let deeper = String::from_utf8(fixture("format-negative/ubl-nesting-257.xml")).unwrap();
    let hostile = deeper
        .replacen("<n:n>", &"<n:n>".repeat(100_000), 1)
        .replacen("</n:n>", &"</n:n>".repeat(100_000), 1);
    for document in [&deeper, &hostile] {
        let r = validator().validate(document.as_bytes());
        assert_eq!(r.verdict, Verdict::Undetermined);
        assert!(r.format.ok, "{:#?}", r.format);
        assert_eq!(r.rules.status, RulesStatus::Error);
        assert!(!r.is_accepted());
    }
}

/// KoSIT checks no schema for these; we say what is wrong.
#[test]
fn schema_errors_are_reported_without_a_scenario() {
    for path in [
        "format-negative/ubl-no-scenario-schema-invalid.xml",
        "format-negative/cii-no-scenario-schema-invalid.xml",
    ] {
        let r = validator().validate(&fixture(path));
        assert_eq!(r.verdict, Verdict::NotAnEInvoice, "{path}");
        assert_eq!(r.format.errors[0].kind, FormatErrorKind::Schema, "{path}");
        assert_eq!(r.rules.status, RulesStatus::NotRun);
    }
}

#[test]
fn other_cius_is_not_covered() {
    // A Peppol BIS Billing 3.0 invoice: valid UBL, but not XRechnung.
    let r = validator().validate(&fixture("en16931-examples/ubl/BIS3_Invoice_positive.xml"));
    assert!(r.format.ok, "{:#?}", r.format);
    assert_eq!(r.verdict, Verdict::NotCovered);
    assert_eq!(r.rules.status, RulesStatus::NoScenario);
    assert!(!r.is_accepted());
}

#[test]
fn check_rules_runs_without_the_format_gate() {
    let rules = validator().check_rules(&fixture("format-negative/ubl-schema-invalid-element.xml"));
    assert_ne!(rules.status, RulesStatus::NotRun);
}

#[test]
fn report_serialises_to_json() {
    let r = validator().validate(&fixture("format-negative/cii-rules-missing-typecode.xml"));
    let json = serde_json::to_value(&r).expect("JSON");
    assert_eq!(json["verdict"], "rule-errors");
    assert_eq!(json["format"]["ok"], true);
    assert_eq!(json["rules"]["status"], "failed");
    assert!(json["rules"]["findings"][0]["rule_id"].is_string());
    let back: einvoice_validate::Report = serde_json::from_value(json).expect("round trip");
    assert_eq!(back, r);
}
