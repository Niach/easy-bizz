//! The vault's objects: spaces, persons, documents, links.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use uuid::Uuid;

macro_rules! uuid_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// A new random (v4) id.
            #[must_use]
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            /// The UUID.
            #[must_use]
            pub fn uuid(self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                // Lowercase, hyphenated, 36 characters.
                self.0.hyphenated().fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map(Self)
            }
        }
    };
}

uuid_id!(
    /// A document's stable id: a random UUID v4, lowercase and hyphenated
    /// (36 characters). It never changes, also not when the document moves to
    /// another space, so DATEV can use it as the Beleglink ([`Guid::beleglink`]).
    Guid
);
uuid_id!(
    /// A space's id.
    SpaceId
);
uuid_id!(
    /// A person's id.
    PersonId
);

impl Guid {
    /// The DATEV Beleglink of the document: `BEDI "<GUID>"`.
    #[must_use]
    pub fn beleglink(self) -> String {
        format!("BEDI \"{self}\"")
    }
}

/// A SHA-256 digest, written as 64 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sha256(pub [u8; 32]);

impl Sha256 {
    /// The digest of `bytes`.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(sha2::Sha256::digest(bytes).into())
    }

    /// The hex form.
    #[must_use]
    pub fn hex(&self) -> String {
        hex::encode(self.0)
    }
}

impl fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sha256({})", self.hex())
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

impl FromStr for Sha256 {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = hex::decode(s).map_err(|e| e.to_string())?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "a SHA-256 has 32 bytes".to_string())?;
        Ok(Self(arr))
    }
}

impl Serialize for Sha256 {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Sha256 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// What a space holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpaceKind {
    /// A business: its books, invoices, contracts.
    Business,
    /// One person's documents (an employee's payslips, contract, AU).
    Person {
        /// The person.
        person: PersonId,
    },
}

/// A space: the unit of encryption (one content key) and of sharing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    /// Its id.
    pub id: SpaceId,
    /// Business or person.
    pub kind: SpaceKind,
    /// Display name.
    pub name: String,
    /// The business's VAT ids (USt-IdNr.), used to recognise the owner of an
    /// e-invoice. Empty for a person space.
    #[serde(default)]
    pub vat_ids: Vec<String>,
}

/// A role a person has towards the business.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonRole {
    /// Works for the business.
    Employee,
    /// Buys from it.
    Customer,
    /// Sells to it.
    Supplier,
}

/// A person (natural or legal) the business deals with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// Its id.
    pub id: PersonId,
    /// The business space the person belongs to.
    pub business: SpaceId,
    /// Name.
    pub name: String,
    /// Roles, at least one.
    pub roles: Vec<PersonRole>,
}

/// A typed field value. Money is an exact decimal with its currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum FieldValue {
    /// One line of text.
    String(String),
    /// Free text.
    Text(String),
    /// An ISO date.
    Date(NaiveDate),
    /// An amount in a currency.
    Money(Money),
    /// A plain decimal.
    Decimal(Decimal),
    /// An integer.
    Integer(i64),
    /// Yes or no.
    Boolean(bool),
    /// An IBAN (validated, stored without spaces, upper case).
    Iban(String),
    /// One of the type's `values`.
    Enum(String),
}

impl FieldValue {
    /// The schema type name (`money`, `date`, …).
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            FieldValue::String(_) => "string",
            FieldValue::Text(_) => "text",
            FieldValue::Date(_) => "date",
            FieldValue::Money(_) => "money",
            FieldValue::Decimal(_) => "decimal",
            FieldValue::Integer(_) => "integer",
            FieldValue::Boolean(_) => "boolean",
            FieldValue::Iban(_) => "iban",
            FieldValue::Enum(_) => "enum",
        }
    }

    /// The value as text, for search and display.
    #[must_use]
    pub fn display(&self) -> String {
        match self {
            FieldValue::String(s)
            | FieldValue::Text(s)
            | FieldValue::Iban(s)
            | FieldValue::Enum(s) => s.clone(),
            FieldValue::Date(d) => d.to_string(),
            FieldValue::Money(m) => format!("{} {}", m.amount, m.currency),
            FieldValue::Decimal(d) => d.to_string(),
            FieldValue::Integer(i) => i.to_string(),
            FieldValue::Boolean(b) => b.to_string(),
        }
    }
}

/// An amount of money.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    /// The amount, exact.
    pub amount: Decimal,
    /// ISO 4217 code.
    pub currency: String,
}

/// Typed fields of a document, by field name.
pub type Fields = BTreeMap<String, FieldValue>;

/// Where a document came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    /// The intake extension that put it (`easybizz.intake.upload`, …), or
    /// `manual`.
    pub source: String,
    /// The source's own reference (a file hash, a receipt id): with `source`
    /// it identifies the item, so a second import is a no-op.
    pub source_ref: Option<String>,
    /// When the vault received it.
    pub received_at: DateTime<Utc>,
    /// The original file name, if any.
    pub original_name: Option<String>,
}

/// A stored document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    /// Stable id (DATEV Beleglink).
    pub guid: Guid,
    /// The space it is stored and encrypted in.
    pub space: SpaceId,
    /// Its document type id.
    pub doc_type: String,
    /// SHA-256 of the original bytes, unchanged.
    pub sha256: Sha256,
    /// Size of the original in bytes.
    pub size: u64,
    /// The original's media type. For an e-invoice the XML is the original
    /// (GoBD as amended 14.07.2025); a PDF rendition is linked, not the original.
    pub media_type: String,
    /// The encrypted original in the blob store.
    pub blob: BlobId,
    /// Typed fields.
    pub fields: Fields,
    /// Where it came from.
    pub provenance: Provenance,
    /// The document date: its type's `date_field`, else the day received.
    pub date: NaiveDate,
    /// Why it waits in the owner's inbox; `None` once filed.
    pub inbox: Option<String>,
}

/// The address of a stored blob: SHA-256 of the stored (encrypted) bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BlobId(pub Sha256);

impl fmt::Display for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// What a link points at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum LinkTarget {
    /// Another document.
    Document(Guid),
    /// A booking of the accounting eApp, by its id there.
    Booking(String),
}

/// How two things relate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// A human-readable rendition (the PDF of an e-invoice); not the original.
    Rendition,
    /// An attachment (BG-24 supporting document, delivery note).
    Attachment,
    /// Corrects or cancels the target (credit note → invoice).
    Corrects,
    /// Belongs to the target (receipt → Z-Bon, payslip → Lohnjournal).
    PartOf,
    /// Booked as the target booking.
    BookedAs,
    /// Anything else.
    Related,
}

/// A link from a document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// The document it starts at.
    pub from: Guid,
    /// What it points at.
    pub to: LinkTarget,
    /// How they relate.
    pub kind: LinkKind,
}
