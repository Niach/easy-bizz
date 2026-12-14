//! The manifest contract: schema, fixtures, Rust types.

use std::collections::BTreeSet;
use std::path::PathBuf;

use intake::manifest::{self, CredentialKind, Manifest, Runtime, is_origin};
use serde_json::Value;
use vault::TypeRegistry;

fn dir(sub: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(sub)
}

fn json_files(sub: &str) -> Vec<(String, String)> {
    let mut v: Vec<_> = std::fs::read_dir(dir(sub))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    v.sort();
    v
}

#[test]
fn bundled_manifests_are_valid_and_native() {
    let types = TypeRegistry::builtin();
    let ms = intake::bundled::manifests(&types);
    let ids: Vec<_> = ms.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, [intake::bundled::UPLOAD, intake::bundled::HOTFOLDER]);
    for m in &ms {
        assert!(m.bundled);
        assert_eq!(m.sandbox.runtime, Runtime::Native);
        assert!(m.produces("eingangsrechnung") && m.produces("ausgangsrechnung"));
        assert!(m.network.is_none(), "{}: no network", m.id);
    }
    // Every file in extensions/ is compiled in.
    assert_eq!(json_files("extensions").len(), manifest::BUNDLED.len());
}

#[test]
fn valid_fixtures_parse() {
    let types = TypeRegistry::builtin();
    let files = json_files("fixtures/manifests/valid");
    assert!(files.len() >= 3);
    for (name, json) in files {
        let m = Manifest::parse(&json, &types).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!m.bundled, "{name}");
        assert_ne!(m.sandbox.runtime, Runtime::Native, "{name}");
    }
}

#[test]
fn invalid_fixtures_are_refused() {
    let types = TypeRegistry::builtin();
    let files = json_files("fixtures/manifests/invalid");
    assert!(files.len() >= 8);
    for (name, json) in files {
        assert!(
            Manifest::parse(&json, &types).is_err(),
            "{name} was accepted"
        );
    }
}

fn walk(path: &str, v: &Value, check: &mut dyn FnMut(&str, &serde_json::Map<String, Value>)) {
    if let Some(o) = v.as_object() {
        if o.contains_key("type") || o.contains_key("const") || o.contains_key("oneOf") {
            check(path, o);
        }
        if let Some(props) = o.get("properties").and_then(Value::as_object) {
            for (k, p) in props {
                walk(&format!("{path}.{k}"), p, check);
            }
        }
        if let Some(items) = o.get("items") {
            walk(&format!("{path}[]"), items, check);
        }
        if let Some(alts) = o.get("oneOf").and_then(Value::as_array) {
            for (i, a) in alts.iter().enumerate() {
                walk(&format!("{path}|{i}"), a, check);
            }
        }
    }
}

#[test]
fn the_schema_describes_itself_for_an_agent() {
    let schema: Value = serde_json::from_str(manifest::SCHEMA).unwrap();
    let mut problems = Vec::new();
    walk("$", &schema, &mut |path, o| {
        if !o.contains_key("description") {
            problems.push(format!("{path}: no description"));
        }
        if o.get("type") == Some(&Value::from("object"))
            && o.get("additionalProperties") != Some(&Value::Bool(false))
        {
            problems.push(format!(
                "{path}: object without additionalProperties: false"
            ));
        }
        // Every leaf field has examples (consts and alternatives explain
        // themselves).
        let leaf = !o.contains_key("properties") && !o.contains_key("const");
        let in_array = path.ends_with("[]");
        if leaf && !in_array && !o.contains_key("examples") {
            problems.push(format!("{path}: no examples"));
        }
    });
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(schema["examples"].as_array().is_some_and(|e| !e.is_empty()));

    // The schema's own example and the valid fixtures are what Rust accepts.
    let types = TypeRegistry::builtin();
    for e in schema["examples"].as_array().unwrap() {
        Manifest::parse(&e.to_string(), &types).unwrap();
    }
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
fn closed_enums_match_the_rust_types() {
    let s: Value = serde_json::from_str(manifest::SCHEMA).unwrap();
    let p = &s["properties"];
    let types: BTreeSet<String> = TypeRegistry::builtin()
        .iter()
        .map(|t| t.id.clone())
        .collect();
    assert_eq!(enum_of(&p["produces"]["items"]), types);
    assert_eq!(
        enum_of(&p["credentials"]["items"]["properties"]["kind"]),
        names(&[
            CredentialKind::ApiKey,
            CredentialKind::Username,
            CredentialKind::Password,
            CredentialKind::OauthToken,
            CredentialKind::Certificate,
        ])
    );
    assert_eq!(
        enum_of(&p["sandbox"]["properties"]["runtime"]),
        names(&[Runtime::Rhai, Runtime::Quickjs, Runtime::Native])
    );
    let kinds: BTreeSet<String> = p["trigger"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            t["properties"]["kind"]["const"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(
        kinds,
        ["manual", "push", "schedule"].map(String::from).into()
    );
}

#[test]
fn origins_are_exact() {
    assert!(is_origin("https://api.pos.example"));
    assert!(is_origin("https://api.pos.example:8443"));
    assert!(!is_origin("http://api.pos.example"));
    assert!(!is_origin("https://api.pos.example/v1"));
    assert!(!is_origin("https://*.pos.example"));
    assert!(!is_origin("https://API.pos.example"));
    assert!(!is_origin("https://api.pos.example:0"));
    assert!(!is_origin("https://"));
}

#[test]
fn a_mailbox_grant_is_one_server_over_tls_and_one_folder() {
    use intake::MailboxGrant;
    for typed in [
        "imap.example.org",
        " IMAP.Example.org ",
        "imaps://imap.example.org",
    ] {
        let g = MailboxGrant::new(typed, "INBOX").unwrap();
        assert_eq!(g.origin, "imaps://imap.example.org");
        assert_eq!(g.host_port(), ("imap.example.org", 993));
    }
    let g = MailboxGrant::new("imap.example.org:9993", "Büro/Rechnungen & Belege").unwrap();
    assert_eq!(g.host_port(), ("imap.example.org", 9993));
    for bad in [
        "imap://imap.example.org",
        "imap.example.org:143",
        "https://imap.example.org",
        "*.example.org",
        "imap.example.org/INBOX",
        "user@imap.example.org",
        "imap.example.org,imap.other.example",
        "",
    ] {
        assert!(MailboxGrant::new(bad, "INBOX").is_err(), "{bad}");
    }
    assert!(MailboxGrant::new("imap.example.org", "").is_err());
    assert!(MailboxGrant::new("imap.example.org", "INBOX\r\nA1 DELETE x").is_err());
}
