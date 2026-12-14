//! The Exponential Apps package manifest of the eApp (`app.json`): a
//! formatVersion 6 subset (id, name, version, formatVersion and the record
//! kinds with flat JSON Schemas, see Exponential's `docs/spec/apps.md`
//! §2–3). Screens and actions come later.

/// The manifest, embedded.
pub const MANIFEST: &str = include_str!("../app.json");

/// The package format version the manifest targets.
pub const FORMAT_VERSION: u64 = 6;

/// The record kinds the manifest declares.
pub const RECORD_KINDS: &[&str] = &[
    "posting",
    "batch",
    "personal_account",
    "supplier_rule",
    "review_item",
    "cash_closing",
    "bank_item",
];

/// The parsed manifest.
pub fn manifest() -> serde_json::Value {
    serde_json::from_str(MANIFEST).expect("app.json parses")
}
