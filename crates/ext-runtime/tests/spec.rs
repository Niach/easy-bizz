//! `host-api.json` is the truth: the worker registers exactly its
//! functions, its limits and error kinds are the Rust ones, and every
//! example compiles.

use std::collections::BTreeSet;

use ext_runtime::engine::{HOST_FUNCTIONS, compile_check, registered_functions};
use ext_runtime::{ErrorKind, HOST_API, Limits};
use serde_json::Value;

fn spec() -> Value {
    serde_json::from_str(HOST_API).expect("host-api.json is JSON")
}

fn functions() -> Vec<Value> {
    spec()["functions"].as_array().unwrap().clone()
}

#[test]
fn the_worker_registers_exactly_the_spec() {
    let mut want = BTreeSet::new();
    for f in functions() {
        let name = f["name"].as_str().unwrap().to_string();
        let params = f["params"].as_array().unwrap();
        let required = params
            .iter()
            .filter(|p| !p["optional"].as_bool().unwrap_or(false))
            .count();
        for arity in required..=params.len() {
            want.insert((name.clone(), arity));
        }
    }
    let got = registered_functions();
    let missing: Vec<_> = want.difference(&got).collect();
    let extra: Vec<_> = got.difference(&want).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "in host-api.json but not registered: {missing:?}\nregistered but not in host-api.json: {extra:?}"
    );
}

#[test]
fn host_functions_are_the_ones_that_cross() {
    let host: BTreeSet<String> = functions()
        .iter()
        .filter(|f| f["kind"] == "host")
        .map(|f| f["name"].as_str().unwrap().to_string())
        .collect();
    let crossing: BTreeSet<String> = HOST_FUNCTIONS.iter().map(|s| s.to_string()).collect();
    assert_eq!(host, crossing);
}

#[test]
fn every_function_is_documented_for_an_agent() {
    let kinds: BTreeSet<String> = spec()["errors"]["kinds"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let permissions = [
        "produces",
        "network.origins",
        "credentials",
        "folders",
        "mailboxes",
    ];
    let schema: Value = serde_json::from_str(intake::manifest::SCHEMA).unwrap();
    let mut problems = Vec::new();
    let mut names = BTreeSet::new();
    for f in functions() {
        let name = f["name"].as_str().unwrap_or("?");
        if !names.insert(name.to_string()) {
            problems.push(format!("{name}: twice"));
        }
        if !matches!(f["kind"].as_str(), Some("host" | "helper")) {
            problems.push(format!("{name}: kind"));
        }
        for key in ["summary", "example"] {
            if f[key].as_str().is_none_or(str::is_empty) {
                problems.push(format!("{name}: no {key}"));
            }
        }
        for p in f["params"].as_array().into_iter().flatten() {
            for key in ["name", "type", "description"] {
                if p[key].as_str().is_none_or(str::is_empty) {
                    problems.push(format!("{name}: a param without {key}"));
                }
            }
        }
        for key in ["type", "description"] {
            if f["returns"][key].as_str().is_none() {
                problems.push(format!("{name}: returns without {key}"));
            }
        }
        for e in f["errors"].as_array().into_iter().flatten() {
            let k = e["kind"].as_str().unwrap_or("?");
            if !kinds.contains(k) || e["when"].as_str().is_none() {
                problems.push(format!("{name}: error {k}"));
            }
        }
        match &f["permission"] {
            Value::Null => {
                if f["kind"] == "host" && f["errors"].to_string().contains("permission_denied") {
                    problems.push(format!("{name}: denies without a permission"));
                }
            }
            p => {
                let m = p["manifest"].as_str().unwrap_or("?");
                let top = m.split('.').next().unwrap_or(m);
                if !permissions.contains(&m) || schema["properties"].get(top).is_none() {
                    problems.push(format!("{name}: permission {m}"));
                }
                if p["description"].as_str().is_none() {
                    problems.push(format!("{name}: permission without description"));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn error_kinds_and_limits_are_the_rust_ones() {
    let s = spec();
    let kinds: BTreeSet<String> = s["errors"]["kinds"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let rust: BTreeSet<String> = ErrorKind::ALL
        .iter()
        .map(|k| k.name().to_string())
        .collect();
    assert_eq!(kinds, rust);
    let mut limits = s["limits"].clone();
    limits.as_object_mut().unwrap().remove("description");
    let limits: Limits = serde_json::from_value(limits).unwrap();
    assert_eq!(limits, Limits::default());
}

#[test]
fn every_example_compiles() {
    let s = spec();
    let mut examples = vec![
        (
            "entry".to_string(),
            s["entry"]["example"].as_str().unwrap().to_string(),
        ),
        (
            "errors".to_string(),
            s["errors"]["example"].as_str().unwrap().to_string(),
        ),
    ];
    for f in functions() {
        examples.push((
            f["name"].as_str().unwrap().to_string(),
            f["example"].as_str().unwrap().to_string(),
        ));
    }
    let bad: Vec<String> = examples
        .iter()
        .filter_map(|(name, code)| compile_check(code).err().map(|e| format!("{name}: {e}")))
        .collect();
    assert!(bad.is_empty(), "{bad:#?}");
}
