//! The pipeline every source shares: validate → recognise and assign the
//! owner → the owner's inbox if unsure → hand-off for a posting proposal.

use vault::{BookingKind, Fields, Guid, Link, OwnerKind, SpaceId, SpaceKind, Vault};

use crate::error::Result;

/// What an extension puts: `intake.put(original_bytes, type, fields,
/// source_ref)`.
#[derive(Debug, Clone)]
pub struct Put {
    /// The original bytes; stored unchanged.
    pub original: Vec<u8>,
    /// The document type, if the extension knows it; `None` lets the
    /// recognisers decide.
    pub doc_type: Option<String>,
    /// Typed fields the extension read.
    pub fields: Fields,
    /// The source's own id of the item (a receipt id, a file hash): a second
    /// put with the same ref is a no-op.
    pub source_ref: String,
    /// The original's media type.
    pub media_type: String,
    /// Its file name.
    pub filename: Option<String>,
    /// A structured posting payload for accounting, handed off with the
    /// [`PostingRequest`] (e.g. a POS closing in accounting's `CashClosing`
    /// shape). `None` lets accounting read the fields alone.
    pub posting: Option<serde_json::Value>,
}

/// The validation result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Validation {
    /// Fine.
    Ok,
    /// Stored, but a person must look at it (it goes to the inbox).
    Warn(String),
    /// Not stored: not what the source claims (e.g. not an e-invoice).
    Reject(String),
}

/// A validation stage.
pub trait Validate: Send {
    /// Whether this validator handles the put.
    fn applies(&self, put: &Put) -> bool;
    /// Checks it.
    fn validate(&self, put: &Put) -> Validation;
}

/// A recogniser's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recognition {
    /// The document type.
    pub doc_type: String,
    /// The space it belongs to, if known.
    pub space: Option<SpaceId>,
    /// Whether the owner is certain; unsure goes to the inbox.
    pub sure: bool,
    /// Why unsure.
    pub reason: Option<String>,
    /// Fields the recogniser read (merged under the extension's own).
    pub fields: Fields,
}

/// A recognition stage.
pub trait Recognise: Send {
    /// The type and owner, or `None` if this recogniser cannot tell.
    fn recognise(&self, put: &Put, vault: &Vault) -> Option<Recognition>;
}

/// The fallback: the extension's own type; a business type goes to the only
/// business space (sure) or the first one (unsure); a person's type always
/// needs a person to pick the owner.
#[derive(Debug, Default, Clone, Copy)]
pub struct ByDeclaredType;

impl Recognise for ByDeclaredType {
    fn recognise(&self, put: &Put, vault: &Vault) -> Option<Recognition> {
        let doc_type = put.doc_type.clone()?;
        let t = vault.types().get(&doc_type)?;
        let businesses: Vec<SpaceId> = vault
            .spaces()
            .filter(|s| s.kind == SpaceKind::Business)
            .map(|s| s.id)
            .collect();
        let (space, sure, reason) = match (t.owner, businesses.as_slice()) {
            (OwnerKind::Business, [only]) => (Some(*only), true, None),
            (OwnerKind::Business, _) => (None, false, Some("which business?".to_string())),
            (OwnerKind::Person { .. }, _) => (None, false, Some("which person?".to_string())),
        };
        Some(Recognition {
            doc_type,
            space,
            sure,
            reason,
            fields: Fields::new(),
        })
    }
}

/// What the accounting eApp receives to propose a posting. Accounting
/// implements [`PostingHandoff`]; intake only hands off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostingRequest {
    /// The document.
    pub guid: Guid,
    /// Its space.
    pub space: SpaceId,
    /// Its type.
    pub doc_type: String,
    /// What to book.
    pub booking: BookingKind,
    /// Its fields.
    pub fields: Fields,
    /// The DATEV Beleglink.
    pub beleglink: String,
    /// The extension's posting payload ([`Put::posting`]), if any.
    pub payload: Option<serde_json::Value>,
    /// The original bytes (an e-invoice's XML), unchanged.
    pub original: Vec<u8>,
}

/// What accounting did with a [`PostingRequest`]; intake records it in the
/// vault.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Handoff {
    /// The bookings of the document, by their id in accounting: each one a
    /// `booked_as` link.
    pub bookings: Vec<String>,
    /// Further links (a receipt `part_of` its closing).
    pub links: Vec<Link>,
    /// Why a person must look (the rules were unsure, the period is
    /// locked): the document goes back to the owner's inbox.
    pub review: Option<String>,
}

/// The hand-off point to accounting.
pub trait PostingHandoff: Send {
    /// Receives a filed document with a booking kind.
    fn propose(&mut self, request: &PostingRequest) -> Result<Handoff>;
}

/// No accounting attached: nothing is proposed.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoPosting;

impl PostingHandoff for NoPosting {
    fn propose(&mut self, _: &PostingRequest) -> Result<Handoff> {
        Ok(Handoff::default())
    }
}

/// The stages, in order.
#[derive(Default)]
pub struct Pipeline {
    /// Validators; every applicable one runs, the worst result wins.
    pub validators: Vec<Box<dyn Validate>>,
    /// Recognisers; the first answer wins, [`ByDeclaredType`] is the last.
    pub recognisers: Vec<Box<dyn Recognise>>,
}

impl Pipeline {
    pub(crate) fn validate(&self, put: &Put) -> Validation {
        let mut result = Validation::Ok;
        for v in self.validators.iter().filter(|v| v.applies(put)) {
            match v.validate(put) {
                r @ Validation::Reject(_) => return r,
                w @ Validation::Warn(_) => result = w,
                Validation::Ok => {}
            }
        }
        result
    }

    pub(crate) fn recognise(&self, put: &Put, vault: &Vault) -> Option<Recognition> {
        self.recognisers
            .iter()
            .find_map(|r| r.recognise(put, vault))
            .or_else(|| ByDeclaredType.recognise(put, vault))
    }
}
