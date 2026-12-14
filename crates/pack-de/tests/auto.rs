//! The profile picked by the specification identifier (BT-24).

use std::path::PathBuf;
use std::sync::OnceLock;

use einvoice_validate::{FormatErrorKind, RulesStatus, Verdict};
use pack_de::PackValidator;

fn validator() -> &'static PackValidator {
    static V: OnceLock<PackValidator> = OnceLock::new();
    V.get_or_init(|| pack_de::pack().auto_validator())
}

fn read(path: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn sample(path: &str) -> Vec<u8> {
    read(&format!(
        "../einvoice/tests/fixtures/ferd-zugferd-2.5/{path}"
    ))
}

#[test]
fn every_profile_builds() {
    for profile in &pack_de::pack().profiles {
        validator()
            .validator(&profile.id)
            .unwrap_or_else(|e| panic!("{}: {e}", profile.id));
    }
    assert!(validator().validator("no-such-profile").is_err());
}

#[test]
fn zugferd_invoices_get_the_verdict_of_their_profile() {
    for (path, profile) in [
        ("basic/B01_01_Einfach.xml", "factur-x-1.10.0-basic"),
        ("en16931/E05_01_Einfach.xml", "factur-x-1.10.0-en16931"),
        (
            "extended/X19_01_Warenrechnung.xml",
            "factur-x-1.10.0-extended",
        ),
    ] {
        let r = validator().validate(&sample(path));
        assert_eq!(r.profile.id, profile, "{path}");
        assert_eq!(r.verdict, Verdict::Valid, "{path}: {r:#?}");
        assert!(
            r.versions
                .artefacts
                .iter()
                .all(|a| a.licence == "Apache-2.0")
        );
    }
    // The ZUGFeRD profile XRECHNUNG is XRechnung.
    let r = validator().validate(&sample("xrechnung/XRECHNUNG_Einfach.xml"));
    assert_eq!(r.profile.id, "xrechnung-3.0.2");
    assert_ne!(r.verdict, Verdict::NotCovered);
}

#[test]
fn minimum_and_basic_wl_are_not_e_invoices() {
    for (path, profile) in [
        ("minimum/MINIMUM_Rechnung.xml", "factur-x-minimum"),
        ("minimum/MINIMUM_Buchungshilfe.xml", "factur-x-minimum"),
        ("basic-wl/BASIC-WL_Einfach.xml", "factur-x-basic-wl"),
        ("basic-wl/BASIC-WL_Buchungshilfe.xml", "factur-x-basic-wl"),
    ] {
        let r = validator().validate(&sample(path));
        assert_eq!(r.verdict, Verdict::NotAnEInvoice, "{path}");
        assert_eq!(r.profile.id, profile, "{path}");
        assert_eq!(r.format.errors[0].kind, FormatErrorKind::ExcludedProfile);
        assert_eq!(r.rules.status, RulesStatus::NotRun);
    }
}

#[test]
fn a_rule_violation_in_a_zugferd_invoice_is_a_rule_finding() {
    let text = String::from_utf8(sample("basic/B01_01_Einfach.xml")).expect("UTF-8");
    let wrong = text.replacen("<ram:CountryID>DE<", "<ram:CountryID>XX<", 1);
    assert_ne!(text, wrong);
    let r = validator().validate(wrong.as_bytes());
    assert_eq!(r.verdict, Verdict::RuleErrors);
    assert!(r.format.ok);
    assert!(!r.rules.findings.is_empty());
}

#[test]
fn other_documents_get_the_default_profile() {
    for (path, verdict) in [
        (
            "fixtures/kosit-testsuite/standard/01.01a-INVOICE_ubl.xml",
            Verdict::Valid,
        ),
        (
            "fixtures/en16931-examples/ubl/BIS3_Invoice_positive.xml",
            Verdict::NotCovered,
        ),
        ("fixtures/format-negative/empty.xml", Verdict::NotAnEInvoice),
    ] {
        let r = validator().validate(&read(path));
        assert_eq!(r.profile.id, "xrechnung-3.0.2", "{path}");
        assert_eq!(r.verdict, verdict, "{path}");
    }
}
