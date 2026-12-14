//! The vault's objects as Exponential app records (`app.json`, formatVersion 6
//! subset): flat JSON objects, one kind per object. Typed fields travel as a
//! JSON string because app records do not nest (apps spec §3.3).

use serde::{Deserialize, Serialize};

use crate::doctype::TypeRegistry;
use crate::model::{Document, LinkTarget, Person, Space, SpaceKind};
use crate::{Link, retention};

/// The app package manifest.
pub const APP_JSON: &str = include_str!("../app.json");

/// The record kinds of `app.json`, in order.
pub const KINDS: &[&str] = &["space", "person", "document", "document_link"];

fn snake<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// A space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceRecord {
    /// UUID.
    pub id: String,
    /// `business` or `person`.
    pub kind: String,
    /// Name.
    pub name: String,
    /// VAT ids.
    pub vat_ids: Vec<String>,
    /// The person of a person space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

impl From<&Space> for SpaceRecord {
    fn from(s: &Space) -> Self {
        let (kind, person) = match &s.kind {
            SpaceKind::Business => ("business", None),
            SpaceKind::Person { person } => ("person", Some(person.to_string())),
        };
        Self {
            id: s.id.to_string(),
            kind: kind.into(),
            name: s.name.clone(),
            vat_ids: s.vat_ids.clone(),
            person,
        }
    }
}

/// A person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonRecord {
    /// UUID.
    pub id: String,
    /// The business space.
    pub business: String,
    /// Name.
    pub name: String,
    /// `employee`, `customer`, `supplier`.
    pub roles: Vec<String>,
}

impl From<&Person> for PersonRecord {
    fn from(p: &Person) -> Self {
        Self {
            id: p.id.to_string(),
            business: p.business.to_string(),
            name: p.name.clone(),
            roles: p.roles.iter().map(snake).collect(),
        }
    }
}

/// A document's metadata (never its bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentRecord {
    /// The stable GUID.
    pub guid: String,
    /// The space.
    pub space: String,
    /// The type id.
    pub doc_type: String,
    /// SHA-256 of the original.
    pub sha256: String,
    /// Size in bytes.
    pub size: u64,
    /// Media type of the original.
    pub media_type: String,
    /// Document date.
    pub date: String,
    /// When received.
    pub received_at: String,
    /// The intake extension.
    pub source: String,
    /// The source's reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    /// The original file name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    /// Why it waits in the inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<String>,
    /// The typed fields as JSON.
    pub fields_json: String,
    /// The last day it must be kept (DE).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_until: Option<String>,
    /// The DATEV Beleglink.
    pub beleglink: String,
}

impl DocumentRecord {
    /// The record of a document.
    #[must_use]
    pub fn new(d: &Document, types: &TypeRegistry) -> Self {
        Self {
            guid: d.guid.to_string(),
            space: d.space.to_string(),
            doc_type: d.doc_type.clone(),
            sha256: d.sha256.hex(),
            size: d.size,
            media_type: d.media_type.clone(),
            date: d.date.to_string(),
            received_at: d.provenance.received_at.to_rfc3339(),
            source: d.provenance.source.clone(),
            source_ref: d.provenance.source_ref.clone(),
            filename: d.provenance.original_name.clone(),
            inbox: d.inbox.clone(),
            fields_json: serde_json::to_string(&d.fields).unwrap_or_default(),
            keep_until: types
                .get(&d.doc_type)
                .map(|t| retention::keep_until_de(d, t).to_string()),
            beleglink: d.guid.beleglink(),
        }
    }
}

/// A link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkRecord {
    /// The document it starts at.
    pub from: String,
    /// `document` or `booking`.
    pub to_kind: String,
    /// The target's id.
    pub to: String,
    /// The link kind.
    pub kind: String,
}

impl From<&Link> for LinkRecord {
    fn from(l: &Link) -> Self {
        let (to_kind, to) = match &l.to {
            LinkTarget::Document(g) => ("document", g.to_string()),
            LinkTarget::Booking(b) => ("booking", b.clone()),
        };
        Self {
            from: l.from.to_string(),
            to_kind: to_kind.into(),
            to,
            kind: snake(&l.kind),
        }
    }
}
