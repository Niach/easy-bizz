//! No silent data loss: every leaf value (element text or attribute) of an
//! EN 16931 fixture must reappear in what the codec writes back, unless the
//! element is outside EN 16931 or is a fixed syntax value. This is what
//! makes the round-trip tests meaningful: an equal model after
//! read → write → read would also hold for a codec that drops terms.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use quick_xml::Reader;
use quick_xml::events::Event;

/// (element local name or `element@attribute`, trimmed value) for every
/// leaf element and attribute.
fn leaves(xml: &str) -> Vec<(String, String)> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    let mut stack: Vec<(String, String, bool)> = Vec::new();
    let local = |q: &str| q.rsplit(':').next().unwrap().to_owned();
    let attrs = |e: &quick_xml::events::BytesStart<'_>, name: &str, out: &mut Vec<_>| {
        for a in e.attributes().flatten() {
            let key = a.key.into_inner();
            if key.starts_with("xmlns") {
                continue;
            }
            let v = a
                .normalized_value(quick_xml::XmlVersion::Explicit1_0)
                .unwrap()
                .trim()
                .to_owned();
            out.push((format!("{name}@{}", local(key)), v));
        }
    };
    loop {
        match reader.read_event().unwrap() {
            Event::Start(e) => {
                if let Some(top) = stack.last_mut() {
                    top.2 = true;
                }
                let name = keyed(&stack, local(e.name().into_inner()));
                attrs(&e, &name, &mut out);
                stack.push((name, String::new(), false));
            }
            Event::Empty(e) => {
                if let Some(top) = stack.last_mut() {
                    top.2 = true;
                }
                let name = keyed(&stack, local(e.name().into_inner()));
                attrs(&e, &name, &mut out);
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.1.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                if let Some(top) = stack.last_mut() {
                    let s = r.xml10_content();
                    let v = match s.as_ref() {
                        "amp" => "&".to_owned(),
                        "lt" => "<".to_owned(),
                        "gt" => ">".to_owned(),
                        "quot" => "\"".to_owned(),
                        "apos" => "'".to_owned(),
                        _ => r.resolve_char_ref().unwrap().unwrap().to_string(),
                    };
                    top.1.push_str(&v);
                }
            }
            Event::CData(c) => {
                if let Some(top) = stack.last_mut() {
                    top.1.push_str(&c.xml10_content());
                }
            }
            Event::End(_) => {
                let (name, text, has_children) = stack.pop().unwrap();
                let text = text.trim();
                if !has_children && !text.is_empty() {
                    out.push((name, text.to_owned()));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

/// `Grandparent/Parent/Name`, from the parent's own key.
fn keyed(stack: &[(String, String, bool)], name: String) -> String {
    match stack.last() {
        Some((parent, _, _)) => {
            let tail: Vec<&str> = parent.rsplit('/').take(2).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            format!("{}/{name}", tail.join("/"))
        }
        None => name,
    }
}

/// Multiset difference `a - b`.
fn missing(a: &[(String, String)], b: &[(String, String)]) -> Vec<(String, String)> {
    let mut have: HashMap<&(String, String), usize> = HashMap::new();
    for x in b {
        *have.entry(x).or_default() += 1;
    }
    let mut out = Vec::new();
    for x in a {
        match have.get_mut(x) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(x.clone()),
        }
    }
    out
}

fn fixtures(sub: &str) -> Vec<PathBuf> {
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
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(sub),
        &mut out,
    );
    out.sort();
    out
}

/// Values the codecs drop on purpose: `(file name substring, key)`, where
/// `*` matches every file. Each is outside EN 16931.
const NOT_EN16931: &[(&str, &str)] = &[
    // CII: the project name next to BT-11 (written as a fixed text).
    (
        "*",
        "ApplicableHeaderTradeAgreement/SpecifiedProcuringProject/Name",
    ),
    // UBL: the card network (written as `NA`).
    ("*", "PaymentMeans/CardAccount/NetworkID"),
    // UBL: the tax scheme of BT-32 (any non-VAT scheme; written as `FC`).
    ("*", "PartyTaxScheme/TaxScheme/ID"),
    // UBL: a price surcharge and a price discount percentage.
    (
        "ZF2PushItemChargesAllowances",
        "Price/AllowanceCharge/ChargeIndicator",
    ),
    (
        "ZF2PushItemChargesAllowances",
        "Price/AllowanceCharge/Amount",
    ),
    (
        "ZF2PushItemChargesAllowances",
        "Price/AllowanceCharge/Amount@currencyID",
    ),
    (
        "ZF2PushItemChargesAllowances",
        "Price/AllowanceCharge/MultiplierFactorNumeric",
    ),
];

/// BT-84 is one term; the CII writer picks `IBANID` or `ProprietaryID` by
/// the value's shape, so the element name is not compared.
fn normalise(key: String) -> String {
    key.replace(
        "PayeePartyCreditorFinancialAccount/ProprietaryID",
        "PayeePartyCreditorFinancialAccount/IBANID",
    )
}

/// Leaf values of `sub`'s fixtures missing from what the codec writes back.
fn losses(sub: &str) -> Vec<String> {
    let mut lost = Vec::new();
    for path in fixtures(sub) {
        let original = std::fs::read_to_string(&path).unwrap();
        let doc = einvoice::read(original.as_bytes()).unwrap();
        let written = einvoice::write(&doc.invoice, doc.detected.format);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let norm = |l: Vec<(String, String)>| -> Vec<(String, String)> {
            l.into_iter().map(|(k, v)| (normalise(k), v)).collect()
        };
        for (k, v) in missing(&norm(leaves(&original)), &norm(leaves(&written))) {
            let allowed = NOT_EN16931
                .iter()
                .any(|(file, key)| *key == k && (*file == "*" || name.contains(file)));
            if !allowed {
                let v: String = v.chars().take(60).collect();
                lost.push(format!("{name}: {k} = {v:?}"));
            }
        }
    }
    lost
}

#[test]
fn kosit_xrechnung_test_suite_loses_nothing() {
    let lost = losses("kosit-xrechnung-testsuite");
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

/// FeRD's own samples, which are not in this repository: `fixtures/README.md`
/// says where to get them.
#[test]
#[ignore = "needs EASY_BIZZ_ZUGFERD_SAMPLES, the samples of mustangproject"]
fn official_zugferd_samples_lose_nothing() {
    let samples = std::env::var("EASY_BIZZ_ZUGFERD_SAMPLES").expect("EASY_BIZZ_ZUGFERD_SAMPLES");
    let samples = format!("{samples}/ZF252_Beispiele");
    assert!(!fixtures(&samples).is_empty(), "no samples in {samples}");
    let lost = losses(&samples);
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

#[test]
fn peppol_samples_lose_nothing() {
    let lost = losses("mustang-peppol");
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

#[test]
fn easy_bizz_samples_lose_nothing() {
    let lost = losses("easy-bizz");
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}
