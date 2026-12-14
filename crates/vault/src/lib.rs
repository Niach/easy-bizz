//! The easy-bizz vault: a generic document vault, its own eApp (`app.json`)
//! that other apps can share.
//!
//! - **Document types are data**: `types/*.json` in the shape of
//!   `schema/doctype.schema.json` ([`doctype`]): owner kind, typed fields,
//!   retention per country, who may see them, what gets booked, hints to
//!   recognise them. The built-in German types ship with the crate.
//! - **Objects** ([`model`]): spaces (a business or a person, one content key
//!   each), persons with roles, documents (the original bytes unchanged, their
//!   SHA-256, a stable UUID v4 [`Guid`] that DATEV uses as the Beleglink,
//!   typed fields, provenance), and links to documents and bookings.
//! - **Append-only event log** ([`events`]), hash-chained; the [`Vault`]'s
//!   state is its projection.
//! - **Retention** ([`retention`]): no deletion before the German period
//!   ends; after it the vault proposes deletion (erasure for GDPR data).
//! - **Ports** (traits, each with an in-memory or filesystem impl):
//!   [`store::BlobStore`] (`vault.store`), [`keys::KeyWrap`] + [`keys::Keyring`]
//!   (`keys`), [`search::SearchIndex`] (`search.index`), [`ocr::OcrModel`]
//!   (`ocr/model`, a stub), [`hotfolder::Hotfolder`] (`fs/hotfolder`).
//!
//! ```
//! use vault::{Ports, TypeRegistry, Vault, keys::AeadKeyWrap};
//!
//! let ekey = AeadKeyWrap::generate("owner-ekey");
//! let mut v = Vault::create(TypeRegistry::builtin(), Ports::in_memory(), Box::new(ekey), "Owner")?;
//! let shop = v.create_business_space("Example Shop", &["DE123456789"])?;
//! assert_eq!(v.space(shop).unwrap().name, "Example Shop");
//! # Ok::<(), vault::Error>(())
//! ```

pub mod doctype;
mod error;
pub mod events;
pub mod hotfolder;
pub mod keys;
pub mod model;
pub mod ocr;
pub mod records;
pub mod retention;
pub mod search;
pub mod store;
mod vault;

pub use doctype::{BookingKind, DocType, HolderRole, OwnerKind, TypeRegistry};
pub use error::{Error, Result};
pub use model::{
    Document, FieldValue, Fields, Guid, Link, LinkKind, LinkTarget, Money, Person, PersonId,
    PersonRole, Sha256, Space, SpaceId, SpaceKind,
};
pub use vault::{Added, NewDocument, Ports, Vault};
