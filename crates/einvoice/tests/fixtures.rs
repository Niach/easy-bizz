//! Round-trip tests over the vendored official fixtures (see
//! `tests/fixtures/README.md`): every document detects to the profile its
//! directory says, reads, writes in its own format, re-detects to the same
//! profile and reads back to an equal model.

use std::path::{Path, PathBuf};

use einvoice::{Format, Profile, ZugferdProfile};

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
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        &mut out,
    );
    out.sort();
    out
}

/// The profile a fixture must detect as, from its directory.
fn expected_profile(path: &Path) -> Profile {
    let p = path.to_string_lossy();
    let xr = |extension| Profile::XRechnung {
        version: "3.0".into(),
        extension,
    };
    let z = Profile::Zugferd;
    if p.contains("/business-cases/extension/") {
        xr(true)
    } else if p.contains("/kosit-xrechnung-testsuite/") || p.contains("/zugferd/xrechnung/") {
        xr(false)
    } else if p.contains("/zugferd/minimum/") {
        z(ZugferdProfile::Minimum)
    } else if p.contains("/zugferd/basic-wl/") {
        z(ZugferdProfile::BasicWl)
    } else if p.contains("/zugferd/basic/") {
        z(ZugferdProfile::Basic)
    } else if p.contains("/zugferd/en16931/") {
        z(ZugferdProfile::En16931)
    } else if p.contains("/zugferd/extended/") {
        z(ZugferdProfile::Extended)
    } else if p.contains("/mustang-peppol/") || p.contains("/easy-bizz/peppol-") {
        Profile::PeppolBis3
    } else {
        panic!("no expected profile for {p}")
    }
}

fn expected_format(path: &Path) -> Format {
    let name = path.file_name().unwrap().to_string_lossy();
    if name.contains("credit-note") && name.contains("_ubl") {
        Format::UblCreditNote
    } else if name.contains("_ubl") || name.contains(".ubl") {
        Format::UblInvoice
    } else {
        Format::Cii
    }
}

#[test]
fn every_fixture_detects_reads_and_round_trips() {
    let files = fixtures();
    assert!(files.len() >= 119, "fixtures missing: {}", files.len());
    let mut failures = Vec::new();
    let mut by_profile = std::collections::BTreeMap::<String, usize>::new();
    for path in &files {
        let rel = path
            .strip_prefix(env!("CARGO_MANIFEST_DIR"))
            .unwrap()
            .display()
            .to_string();
        let bytes = std::fs::read(path).unwrap();
        let doc = match einvoice::read(&bytes) {
            Ok(doc) => doc,
            Err(e) => {
                failures.push(format!("{rel}: read: {e}"));
                continue;
            }
        };
        if doc.detected.profile != expected_profile(path) {
            failures.push(format!("{rel}: profile {:?}", doc.detected.profile));
        }
        if doc.detected.format != expected_format(path) {
            failures.push(format!("{rel}: format {:?}", doc.detected.format));
        }
        *by_profile
            .entry(format!(
                "{:?} {:?}",
                doc.detected.format, doc.detected.profile
            ))
            .or_default() += 1;

        let written = einvoice::write(&doc.invoice, doc.detected.format);
        match einvoice::read(written.as_bytes()) {
            Ok(again) => {
                if again.detected != doc.detected {
                    failures.push(format!("{rel}: re-detected as {:?}", again.detected));
                }
                if again.invoice != doc.invoice {
                    failures.push(format!(
                        "{rel}: model differs after round trip\n{}",
                        first_difference(&doc.invoice, &again.invoice)
                    ));
                }
            }
            Err(e) => failures.push(format!("{rel}: re-read: {e}")),
        }
    }
    for (profile, n) in &by_profile {
        eprintln!("{n:4}  {profile}");
    }
    eprintln!("{} fixtures, {} failures", files.len(), failures.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The first differing line of the two models' debug output.
fn first_difference(a: &einvoice::Invoice, b: &einvoice::Invoice) -> String {
    let (a, b) = (format!("{a:#?}"), format!("{b:#?}"));
    for (i, (x, y)) in a.lines().zip(b.lines()).enumerate() {
        if x != y {
            return format!("line {i}: {x}  vs  {y}");
        }
    }
    "lengths differ".into()
}

#[test]
fn minimum_and_basic_wl_are_readable_but_not_e_invoices() {
    let mut seen = 0;
    for path in fixtures() {
        let p = path.to_string_lossy();
        if !(p.contains("/minimum/") || p.contains("/basic-wl/")) {
            continue;
        }
        let doc = einvoice::read(&std::fs::read(&path).unwrap()).unwrap();
        assert!(!doc.detected.is_e_invoice_under_14_ustg(), "{p}");
        seen += 1;
    }
    assert_eq!(seen, 4);
}

#[test]
fn ubl_invoices_round_trip_as_credit_notes() {
    let mut seen = 0;
    for path in fixtures() {
        if expected_format(&path) != Format::UblInvoice {
            continue;
        }
        let doc = einvoice::read(&std::fs::read(&path).unwrap()).unwrap();
        let mut invoice = doc.invoice;
        invoice.type_code = "381".into();
        // A CreditNote has no cac:PrepaidPayment.
        invoice.third_party_payments.clear();
        let xml = einvoice::write(&invoice, Format::UblCreditNote);
        let again = einvoice::read(xml.as_bytes()).unwrap();
        assert_eq!(again.detected.format, Format::UblCreditNote);
        assert_eq!(again.detected.profile, doc.detected.profile);
        assert_eq!(again.invoice, invoice, "{}", path.display());
        seen += 1;
    }
    assert!(seen > 40);
}
