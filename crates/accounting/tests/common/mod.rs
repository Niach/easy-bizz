//! Shared test helpers: golden files and fixture paths.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use uuid::Uuid;

/// The namespace of the fixtures' vault document GUIDs.
pub const FIXTURE_NAMESPACE: Uuid = Uuid::from_u128(0x6a1c_52f0_8f0e_4c55_9c3b_0e5d_19a7_7e02);

/// A stable vault GUID for a fixture name.
pub fn doc_id(name: &str) -> Uuid {
    Uuid::new_v5(&FIXTURE_NAMESPACE, name.as_bytes())
}

/// `crates/accounting/tests/fixtures/<rel>`.
pub fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel)
}

/// `crates/pack-de/fixtures/<rel>`.
pub fn pack_de_fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pack-de/fixtures")
        .join(rel)
}

/// Compares `value` as pretty JSON with `tests/fixtures/golden/<name>.json`;
/// `UPDATE_GOLDEN=1` rewrites the file instead.
pub fn check_golden(name: &str, value: &impl serde::Serialize) {
    let path = fixture(&format!("golden/{name}.json"));
    let actual = serde_json::to_string_pretty(value).unwrap() + "\n";
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (run with UPDATE_GOLDEN=1)", path.display()));
    assert!(
        expected == actual,
        "{} differs from the golden file; actual:\n{actual}",
        path.display()
    );
}
