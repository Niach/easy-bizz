//! `app.json`: an Exponential Apps package (formatVersion 6 subset) whose
//! record kinds match the crate's types.

use std::collections::BTreeSet;

use accounting::app::{FORMAT_VERSION, RECORD_KINDS, manifest};
use accounting::posting::PostingId;
use accounting::{Party, PartyRole, PersonalAccounts, Posting, Side};
use serde_json::Value;

fn properties(kind: &str) -> BTreeSet<String> {
    manifest()["records"][kind]["schema"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

fn keys(value: &impl serde::Serialize) -> BTreeSet<String> {
    serde_json::to_value(value)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn the_manifest_parses_and_declares_the_kinds() {
    let m = manifest();
    for key in ["id", "name", "version"] {
        assert!(m[key].as_str().is_some_and(|s| !s.is_empty()), "{key}");
    }
    assert_eq!(m["formatVersion"].as_u64(), Some(FORMAT_VERSION));
    let kinds: BTreeSet<&str> = m["records"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(kinds, RECORD_KINDS.iter().copied().collect());
    assert!(kinds.len() <= 16, "at most 16 kinds");
    assert!(accounting::app::MANIFEST.len() <= 128 * 1024);
}

#[test]
fn every_schema_is_flat() {
    let m = manifest();
    let allowed = ["string", "number", "integer", "boolean", "array"];
    for (kind, def) in m["records"].as_object().unwrap() {
        let schema = &def["schema"];
        assert_eq!(schema["type"], "object", "{kind}");
        let props = schema["properties"].as_object().unwrap();
        for (field, p) in props {
            let t = p["type"].as_str().unwrap();
            assert!(allowed.contains(&t), "{kind}.{field}: {t}");
            if t == "array" {
                let it = p["items"]["type"].as_str().unwrap();
                assert!(allowed[..4].contains(&it), "{kind}.{field}[]: {it}");
            }
            if let Some(f) = p["format"].as_str() {
                assert!(["date", "date-time", "time"].contains(&f), "{kind}.{field}");
            }
        }
        for r in schema["required"].as_array().unwrap() {
            assert!(
                props.contains_key(r.as_str().unwrap()),
                "{kind} requires {r}"
            );
        }
    }
}

#[test]
fn the_posting_kind_matches_posting() {
    let p = Posting {
        id: PostingId::derive(uuid::Uuid::from_u128(1), "t", 0),
        date: chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
        amount: rust_decimal::Decimal::new(100, 2),
        side: Side::Soll,
        account: 1000,
        contra_account: 8400,
        bu_key: None,
        document_field_1: "Z1".into(),
        text: "t".into(),
        source_document: uuid::Uuid::from_u128(1),
        reverses: None,
    };
    assert_eq!(properties("posting"), keys(&p));
    let side = &manifest()["records"]["posting"]["schema"]["properties"]["side"]["enum"];
    assert_eq!(side, &Value::from(vec!["S", "H"]));
    assert_eq!(serde_json::to_value(p.side).unwrap(), "S");
}

#[test]
fn the_personal_account_kind_matches_personal_account() {
    let mut reg = PersonalAccounts::new(4);
    let party = Party {
        name: "A".into(),
        vat_id: Some("DE1".into()),
        ..Party::default()
    };
    reg.assign(PartyRole::Kreditor, &party).unwrap();
    assert_eq!(properties("personal_account"), keys(&reg.accounts()[0]));
}
