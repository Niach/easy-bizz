//! The document type files against their schema and the Rust types.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use serde_json::Value;
use vault::doctype::{self, DocType, FieldType, normalise_iban};
use vault::retention::Category;
use vault::{BookingKind, FieldValue, Fields, Money, TypeRegistry};

fn schema() -> Value {
    serde_json::from_str(doctype::SCHEMA).unwrap()
}

fn enum_of(v: &Value) -> BTreeSet<String> {
    v["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

fn names<T: serde::Serialize>(all: &[T]) -> BTreeSet<String> {
    all.iter()
        .map(|t| {
            serde_json::to_value(t)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

#[test]
fn every_builtin_type_ships_and_parses() {
    let r = TypeRegistry::builtin();
    let ids: BTreeSet<_> = r.iter().map(|t| t.id.as_str()).collect();
    let expected: BTreeSet<_> = [
        "eingangsrechnung",
        "ausgangsrechnung",
        "kassenbeleg",
        "z_bon",
        "kontoauszug",
        "lohnabrechnung",
        "lohnjournal",
        "arbeitsvertrag",
        "au",
        "lohnsteuerbescheinigung",
        "vertrag",
        "steuerbescheid",
        "inventurliste",
        "anlagenkarte",
    ]
    .into();
    assert_eq!(ids, expected);

    // Every file in types/ is compiled in (none forgotten in BUILTIN).
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/types");
    let on_disk: BTreeSet<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    let built: BTreeSet<String> = doctype::BUILTIN
        .iter()
        .map(|(id, _)| id.to_string())
        .collect();
    assert_eq!(on_disk, built);

    // And load_dir reads the same.
    let mut from_dir = TypeRegistry::default();
    assert_eq!(from_dir.load_dir(dir.as_ref()).unwrap(), 14);
}

#[test]
fn schema_enums_match_the_rust_types() {
    let s = schema();
    let props = &s["properties"];
    let defs = &s["$defs"];
    assert_eq!(enum_of(&props["booking"]), names(BookingKind::ALL));
    assert_eq!(
        enum_of(&defs["field"]["properties"]["type"]),
        names(FieldType::ALL)
    );
    assert_eq!(
        enum_of(&defs["retention"]["properties"]["category"]),
        names(Category::ALL)
    );
    assert_eq!(
        enum_of(&props["visible_to"]["items"]),
        names(&[vault::HolderRole::Owner, vault::HolderRole::Steuerberater])
    );
    assert_eq!(
        enum_of(&props["owner"]["oneOf"][1]["properties"]["role"]),
        names(&[
            vault::PersonRole::Employee,
            vault::PersonRole::Customer,
            vault::PersonRole::Supplier
        ])
    );
    // Each built-in file only uses the schema's top-level keys, and has the
    // required ones.
    let allowed: BTreeSet<String> = props.as_object().unwrap().keys().cloned().collect();
    let required: BTreeSet<String> = s["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    for (id, json) in doctype::BUILTIN {
        let v: Value = serde_json::from_str(json).unwrap();
        let keys: BTreeSet<String> = v.as_object().unwrap().keys().cloned().collect();
        assert!(keys.is_subset(&allowed), "{id}: {keys:?}");
        assert!(required.is_subset(&keys), "{id}");
    }
}

#[test]
fn german_retention_periods() {
    let r = TypeRegistry::builtin();
    let years = |id: &str| r.get(id).unwrap().retention.de.years;
    for id in [
        "eingangsrechnung",
        "ausgangsrechnung",
        "kassenbeleg",
        "z_bon",
        "kontoauszug",
        "lohnabrechnung",
    ] {
        assert_eq!(years(id), 8, "{id}: Buchungsbeleg, BEG IV");
        assert_eq!(
            r.get(id).unwrap().retention.de.category,
            Category::Buchungsbeleg
        );
    }
    for id in ["lohnjournal", "inventurliste", "anlagenkarte"] {
        assert_eq!(years(id), 10, "{id}");
    }
    for id in ["vertrag", "arbeitsvertrag"] {
        assert_eq!(years(id), 6, "{id}");
    }
    for id in [
        "lohnabrechnung",
        "arbeitsvertrag",
        "au",
        "lohnsteuerbescheinigung",
    ] {
        assert!(
            r.get(id).unwrap().retention.de.gdpr,
            "{id} is an HR document"
        );
    }
    assert!(!r.get("eingangsrechnung").unwrap().retention.de.gdpr);
    assert!(r.get("eingangsrechnung").unwrap().recognition.einvoice);
}

fn type_json(edit: impl FnOnce(&mut Value)) -> String {
    let mut v: Value = serde_json::from_str(doctype::BUILTIN[0].1).unwrap();
    edit(&mut v);
    v.to_string()
}

#[test]
fn invalid_types_are_refused() {
    let below_minimum = type_json(|v| v["retention"]["DE"]["years"] = 7.into());
    assert!(
        DocType::parse(&below_minimum)
            .unwrap_err()
            .to_string()
            .contains("statutory")
    );

    let unknown_key = type_json(|v| v["colour"] = "red".into());
    assert!(DocType::parse(&unknown_key).is_err());

    let enum_without_values = type_json(|v| {
        v["fields"][0]["type"] = "enum".into();
    });
    assert!(DocType::parse(&enum_without_values).is_err());

    let bad_date_field = type_json(|v| v["date_field"] = "invoice_number".into());
    assert!(DocType::parse(&bad_date_field).is_err());

    let hidden_from_owner = type_json(|v| v["visible_to"] = serde_json::json!(["steuerberater"]));
    assert!(DocType::parse(&hidden_from_owner).is_err());

    let mut r = TypeRegistry::builtin();
    let dup = DocType::parse(doctype::BUILTIN[0].1).unwrap();
    assert!(r.add(dup).is_err());
}

fn money(a: &str) -> FieldValue {
    FieldValue::Money(Money {
        amount: a.parse::<Decimal>().unwrap(),
        currency: "EUR".into(),
    })
}

#[test]
fn fields_are_checked_against_their_type() {
    let r = TypeRegistry::builtin();
    let t = r.get("eingangsrechnung").unwrap();
    let ok = || -> Fields {
        [
            ("invoice_number".into(), FieldValue::String("R-1".into())),
            (
                "invoice_date".into(),
                FieldValue::Date("2025-03-01".parse().unwrap()),
            ),
            (
                "seller_name".into(),
                FieldValue::String("Lieferant GmbH".into()),
            ),
            ("gross_total".into(), money("119.00")),
        ]
        .into()
    };
    t.check_fields(&mut ok()).unwrap();

    let mut missing = ok();
    missing.remove("gross_total");
    assert!(
        t.check_fields(&mut missing)
            .unwrap_err()
            .to_string()
            .contains("required")
    );

    let mut wrong_type = ok();
    wrong_type.insert("gross_total".into(), FieldValue::Integer(119));
    assert!(t.check_fields(&mut wrong_type).is_err());

    let mut unknown = ok();
    unknown.insert("colour".into(), FieldValue::String("red".into()));
    assert!(t.check_fields(&mut unknown).is_err());

    let mut currency = ok();
    currency.insert(
        "gross_total".into(),
        FieldValue::Money(Money {
            amount: Decimal::ONE,
            currency: "euro".into(),
        }),
    );
    assert!(t.check_fields(&mut currency).is_err());

    let k = r.get("kassenbeleg").unwrap();
    let mut f: Fields = [
        ("receipt_number".into(), FieldValue::String("1".into())),
        (
            "receipt_date".into(),
            FieldValue::Date("2025-03-01".parse().unwrap()),
        ),
        ("gross_total".into(), money("4.50")),
        ("payment_type".into(), FieldValue::Enum("bitcoin".into())),
    ]
    .into();
    assert!(k.check_fields(&mut f).is_err());
    f.insert("payment_type".into(), FieldValue::Enum("bar".into()));
    k.check_fields(&mut f).unwrap();

    // IBANs are normalised.
    let ka = r.get("kontoauszug").unwrap();
    let mut f: Fields = [
        (
            "iban".into(),
            FieldValue::Iban("de89 3704 0044 0532 0130 00".into()),
        ),
        (
            "period_end".into(),
            FieldValue::Date("2025-03-31".parse().unwrap()),
        ),
    ]
    .into();
    ka.check_fields(&mut f).unwrap();
    assert_eq!(f["iban"], FieldValue::Iban("DE89370400440532013000".into()));
}

#[test]
fn iban_checksum() {
    assert!(normalise_iban("DE89370400440532013000").is_some());
    assert!(normalise_iban("DE89370400440532013001").is_none());
    assert!(normalise_iban("GB82 WEST 1234 5698 7654 32").is_some());
    assert!(normalise_iban("DE").is_none());
}

#[test]
fn money_keeps_its_scale_in_json() {
    let v = money("119.00");
    let json = serde_json::to_string(&v).unwrap();
    assert_eq!(
        json,
        r#"{"type":"money","value":{"amount":"119.00","currency":"EUR"}}"#
    );
    assert_eq!(serde_json::from_str::<FieldValue>(&json).unwrap(), v);
}
