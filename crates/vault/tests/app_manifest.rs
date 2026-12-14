//! `app.json` is a valid formatVersion 6 package (the subset the vault uses),
//! and its record kinds match the Rust record types.

use std::collections::BTreeSet;

use chrono::{TimeZone, Utc};
use serde_json::Value;
use vault::records::{self, DocumentRecord, LinkRecord, PersonRecord, SpaceRecord};
use vault::{
    Document, FieldValue, Guid, Link, LinkKind, LinkTarget, Person, PersonId, PersonRole, Sha256,
    Space, SpaceId, SpaceKind, TypeRegistry,
};

fn manifest() -> Value {
    serde_json::from_str(records::APP_JSON).unwrap()
}

#[test]
fn the_package_header_is_format_6() {
    let m = manifest();
    let top: BTreeSet<&str> = m.as_object().unwrap().keys().map(String::as_str).collect();
    let allowed: BTreeSet<&str> = [
        "id",
        "name",
        "version",
        "formatVersion",
        "description",
        "icon",
        "records",
        "capabilities",
    ]
    .into();
    assert!(top.is_subset(&allowed), "{top:?}");
    assert_eq!(m["formatVersion"], 6);
    assert_eq!(m["id"], "easybizz.vault");
    assert_eq!(m["version"], env!("CARGO_PKG_VERSION"));
    assert!(records::APP_JSON.len() <= 128 * 1024);

    // Capabilities: known scope ids, a `why` of ≤ 200 characters, `origins`
    // only for http.fetch.
    for c in m["capabilities"].as_array().unwrap() {
        let id = c["id"].as_str().unwrap();
        assert!(["files.read", "files.write", "http.fetch"].contains(&id));
        assert!(c["why"].as_str().unwrap().chars().count() <= 200);
        assert_eq!(c.get("origins").is_some(), id == "http.fetch");
    }
}

/// Checks a value against a flat app-record JSON Schema.
fn conforms(kind: &str, schema: &Value, record: &Value) {
    let props = schema["properties"].as_object().unwrap();
    let obj = record.as_object().unwrap();
    for (k, v) in obj {
        let p = props
            .get(k)
            .unwrap_or_else(|| panic!("{kind}.{k} is not in app.json"));
        let ok = match p["type"].as_str().unwrap() {
            "string" => v.is_string(),
            "integer" => v.is_u64() || v.is_i64(),
            "number" => v.is_number(),
            "boolean" => v.is_boolean(),
            "array" => v.is_array(),
            t => panic!("{kind}.{k}: {t} is not a flat type"),
        };
        assert!(ok, "{kind}.{k} = {v} is not {}", p["type"]);
        if let Some(e) = p.get("enum") {
            assert!(e.as_array().unwrap().contains(v), "{kind}.{k} = {v}");
        }
        if let (Some(max), Some(s)) = (p.get("maxLength"), v.as_str()) {
            assert!(
                s.chars().count() as u64 <= max.as_u64().unwrap(),
                "{kind}.{k}"
            );
        }
        if let Some(items) = p.get("items").and_then(|i| i.get("enum")) {
            for item in v.as_array().unwrap() {
                assert!(
                    items.as_array().unwrap().contains(item),
                    "{kind}.{k}[] = {item}"
                );
            }
        }
    }
    for r in schema["required"].as_array().unwrap() {
        assert!(obj.contains_key(r.as_str().unwrap()), "{kind} misses {r}");
    }
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

#[test]
fn record_kinds_match_the_rust_types() {
    let m = manifest();
    let kinds = m["records"].as_object().unwrap();
    assert_eq!(
        kinds.keys().map(String::as_str).collect::<Vec<_>>().len(),
        records::KINDS.len()
    );
    for k in records::KINDS {
        assert!(kinds.contains_key(*k), "{k}");
    }
    assert!(kinds.len() <= 16);

    let business = SpaceId::new();
    let person = PersonId::new();
    let space = Space {
        id: business,
        kind: SpaceKind::Person { person },
        name: "Anna".into(),
        vat_ids: vec!["DE123456789".into()],
    };
    let p = Person {
        id: person,
        business,
        name: "Anna".into(),
        roles: vec![PersonRole::Employee, PersonRole::Supplier],
    };
    let guid = Guid::new();
    let doc = Document {
        guid,
        space: business,
        doc_type: "eingangsrechnung".into(),
        sha256: Sha256::of(b"x"),
        size: 1,
        media_type: "application/xml".into(),
        blob: vault::model::BlobId(Sha256::of(b"y")),
        fields: [("invoice_number".into(), FieldValue::String("R-1".into()))].into(),
        provenance: vault::model::Provenance {
            source: "easybizz.intake.upload".into(),
            source_ref: Some("sha256:abc".into()),
            received_at: Utc.with_ymd_and_hms(2025, 3, 2, 9, 0, 0).unwrap(),
            original_name: Some("r.xml".into()),
        },
        date: "2025-03-01".parse().unwrap(),
        inbox: Some("unsure".into()),
    };
    let types = TypeRegistry::builtin();
    let link = Link {
        from: guid,
        to: LinkTarget::Booking("b-1".into()),
        kind: LinkKind::BookedAs,
    };

    let samples: Vec<(&str, Value)> = vec![
        (
            "space",
            serde_json::to_value(SpaceRecord::from(&space)).unwrap(),
        ),
        (
            "person",
            serde_json::to_value(PersonRecord::from(&p)).unwrap(),
        ),
        (
            "document",
            serde_json::to_value(DocumentRecord::new(&doc, &types)).unwrap(),
        ),
        (
            "document_link",
            serde_json::to_value(LinkRecord::from(&link)).unwrap(),
        ),
    ];
    for (kind, record) in &samples {
        let schema = &kinds[*kind]["schema"];
        conforms(kind, schema, record);
        // With every optional field set, the record has exactly the schema's
        // properties.
        assert_eq!(keys(record), keys(&schema["properties"]), "{kind}");
        if let Some(refs) = kinds[*kind].get("refs") {
            for (field, target) in refs.as_object().unwrap() {
                assert!(schema["properties"].get(field).is_some(), "{kind}.{field}");
                let t = target["kind"].as_str().unwrap();
                assert!(records::KINDS.contains(&t), "{kind}.{field} → {t}");
            }
        }
    }

    // Every link kind and person role the Rust types know is in the enums.
    for k in [
        LinkKind::Rendition,
        LinkKind::Attachment,
        LinkKind::Corrects,
        LinkKind::PartOf,
        LinkKind::BookedAs,
        LinkKind::Related,
    ] {
        let r = LinkRecord::from(&Link {
            from: guid,
            to: LinkTarget::Document(guid),
            kind: k,
        });
        conforms(
            "document_link",
            &kinds["document_link"]["schema"],
            &serde_json::to_value(r).unwrap(),
        );
    }
}
