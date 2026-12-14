//! Document types as data: `types/*.json`, in the shape of
//! `schema/doctype.schema.json`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{FieldValue, Fields, PersonRole};
use crate::retention::Category;

/// The JSON Schema of a document type file.
pub const SCHEMA: &str = include_str!("../schema/doctype.schema.json");

/// The built-in document types, as shipped in `types/`.
pub const BUILTIN: &[(&str, &str)] = &[
    (
        "eingangsrechnung",
        include_str!("../types/eingangsrechnung.json"),
    ),
    (
        "ausgangsrechnung",
        include_str!("../types/ausgangsrechnung.json"),
    ),
    ("kassenbeleg", include_str!("../types/kassenbeleg.json")),
    ("z_bon", include_str!("../types/z_bon.json")),
    ("kontoauszug", include_str!("../types/kontoauszug.json")),
    (
        "lohnabrechnung",
        include_str!("../types/lohnabrechnung.json"),
    ),
    ("lohnjournal", include_str!("../types/lohnjournal.json")),
    (
        "arbeitsvertrag",
        include_str!("../types/arbeitsvertrag.json"),
    ),
    ("au", include_str!("../types/au.json")),
    (
        "lohnsteuerbescheinigung",
        include_str!("../types/lohnsteuerbescheinigung.json"),
    ),
    ("vertrag", include_str!("../types/vertrag.json")),
    (
        "steuerbescheid",
        include_str!("../types/steuerbescheid.json"),
    ),
    ("inventurliste", include_str!("../types/inventurliste.json")),
    ("anlagenkarte", include_str!("../types/anlagenkarte.json")),
];

/// A label in German and English.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Label {
    /// German.
    pub de: String,
    /// English.
    pub en: String,
}

/// Who owns a document of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OwnerKind {
    /// The business.
    Business,
    /// A person in a role (stored in that person's space).
    Person {
        /// The role.
        role: PersonRole,
    },
}

/// A field's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    /// One line.
    String,
    /// Free text.
    Text,
    /// ISO date.
    Date,
    /// Amount + currency.
    Money,
    /// Decimal.
    Decimal,
    /// Integer.
    Integer,
    /// Yes/no.
    Boolean,
    /// IBAN.
    Iban,
    /// One of `values`.
    Enum,
}

impl FieldType {
    /// Every field type, as named in the schema.
    pub const ALL: &[FieldType] = &[
        FieldType::String,
        FieldType::Text,
        FieldType::Date,
        FieldType::Money,
        FieldType::Decimal,
        FieldType::Integer,
        FieldType::Boolean,
        FieldType::Iban,
        FieldType::Enum,
    ];

    /// The schema name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            FieldType::String => "string",
            FieldType::Text => "text",
            FieldType::Date => "date",
            FieldType::Money => "money",
            FieldType::Decimal => "decimal",
            FieldType::Integer => "integer",
            FieldType::Boolean => "boolean",
            FieldType::Iban => "iban",
            FieldType::Enum => "enum",
        }
    }
}

/// A field of a document type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldDef {
    /// Its name.
    pub name: String,
    /// Its type.
    #[serde(rename = "type")]
    pub ty: FieldType,
    /// Its label.
    pub label: Label,
    /// Must be present.
    #[serde(default)]
    pub required: bool,
    /// The allowed values of an enum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
}

/// Retention of a type in one country.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    /// The statutory category.
    pub category: Category,
    /// Years, counted from the end of the anchor date's calendar year.
    pub years: u32,
    /// The date field the period starts from; absent: the document date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_field: Option<String>,
    /// Personal data: erase after the period (GDPR Art. 17).
    #[serde(default)]
    pub gdpr: bool,
    /// The legal basis, for people.
    pub basis: String,
}

/// Retention per country.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionByCountry {
    /// Germany.
    #[serde(rename = "DE")]
    pub de: Retention,
}

/// A key holder role that may see a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HolderRole {
    /// The owner of the business: every space.
    Owner,
    /// The tax adviser: the spaces and periods shared with them.
    Steuerberater,
}

/// What the accounting eApp books from a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookingKind {
    /// Archived only.
    None,
    /// Kreditor invoice.
    IncomingInvoice,
    /// Debitor invoice.
    OutgoingInvoice,
    /// A single cash receipt.
    CashReceipt,
    /// A daily closing (Kassenbuch).
    CashClosing,
    /// Bank transactions.
    BankStatement,
    /// One payslip.
    Payroll,
    /// The month's payroll postings.
    PayrollJournal,
    /// A fixed asset.
    Asset,
}

impl BookingKind {
    /// Every kind, as named in the schema.
    pub const ALL: &[BookingKind] = &[
        BookingKind::None,
        BookingKind::IncomingInvoice,
        BookingKind::OutgoingInvoice,
        BookingKind::CashReceipt,
        BookingKind::CashClosing,
        BookingKind::BankStatement,
        BookingKind::Payroll,
        BookingKind::PayrollJournal,
        BookingKind::Asset,
    ];
}

/// Hints to recognise a type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recognition {
    /// An EN 16931 e-invoice of this type; the XML is the original.
    #[serde(default)]
    pub einvoice: bool,
    /// Media types it comes as.
    #[serde(default)]
    pub media_types: Vec<String>,
    /// Words in its text.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Lower-case substrings of its file name.
    #[serde(default)]
    pub filename: Vec<String>,
}

/// A document type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocType {
    /// The schema reference of the file.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Stable id.
    pub id: String,
    /// Name.
    pub label: Label,
    /// Who owns it.
    pub owner: OwnerKind,
    /// Its typed fields.
    pub fields: Vec<FieldDef>,
    /// The field that dates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_field: Option<String>,
    /// Retention per country.
    pub retention: RetentionByCountry,
    /// Who may see it.
    pub visible_to: Vec<HolderRole>,
    /// What gets booked from it.
    pub booking: BookingKind,
    /// How to recognise it.
    pub recognition: Recognition,
}

impl DocType {
    /// Reads and checks one type file.
    pub fn parse(json: &str) -> Result<Self> {
        let t: DocType = serde_json::from_str(json).map_err(|e| Error::DocType {
            id: "?".into(),
            message: e.to_string(),
        })?;
        t.check()?;
        Ok(t)
    }

    fn err(&self, message: impl Into<String>) -> Error {
        Error::DocType {
            id: self.id.clone(),
            message: message.into(),
        }
    }

    /// The rules the JSON Schema cannot say.
    fn check(&self) -> Result<()> {
        let ident = |s: &str| {
            s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && s.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        };
        if !ident(&self.id) {
            return Err(self.err("id must match ^[a-z][a-z0-9_]*$"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for f in &self.fields {
            if !ident(&f.name) {
                return Err(self.err(format!("field {} is not an identifier", f.name)));
            }
            if !seen.insert(f.name.as_str()) {
                return Err(self.err(format!("field {} twice", f.name)));
            }
            match (f.ty, &f.values) {
                (FieldType::Enum, Some(v)) if !v.is_empty() => {}
                (FieldType::Enum, _) => {
                    return Err(self.err(format!("enum field {} needs values", f.name)));
                }
                (_, Some(_)) => {
                    return Err(self.err(format!("only enum fields take values ({})", f.name)));
                }
                _ => {}
            }
        }
        let date_field = |name: &str, what: &str| match self.field(name) {
            Some(f) if f.ty == FieldType::Date => Ok(()),
            _ => Err(self.err(format!("{what} {name} is not a date field"))),
        };
        if let Some(d) = &self.date_field {
            date_field(d, "date_field")?;
        }
        let r = &self.retention.de;
        if let Some(a) = &r.anchor_field {
            date_field(a, "anchor_field")?;
        }
        let min = r.category.min_years_de();
        if r.years < min {
            return Err(self.err(format!(
                "retention DE {} years is below the statutory {min} for {:?}",
                r.years, r.category
            )));
        }
        if self.visible_to.is_empty() || !self.visible_to.contains(&HolderRole::Owner) {
            return Err(self.err("visible_to must include owner"));
        }
        Ok(())
    }

    /// A field by name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&FieldDef> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Checks typed fields against this type: known names, matching types,
    /// enum values, IBAN checksums, required fields present. Normalises IBANs.
    pub fn check_fields(&self, fields: &mut Fields) -> Result<()> {
        self.check_field_values(fields)?;
        self.check_required(fields)
    }

    /// The required fields are present.
    pub fn check_required(&self, fields: &Fields) -> Result<()> {
        for def in self.fields.iter().filter(|f| f.required) {
            if !fields.contains_key(&def.name) {
                return Err(Error::Field {
                    doc_type: self.id.clone(),
                    field: def.name.clone(),
                    message: "required".into(),
                });
            }
        }
        Ok(())
    }

    /// Like [`DocType::check_fields`] without requiring fields: what an
    /// inbox document may hold until a person completes and files it.
    pub fn check_field_values(&self, fields: &mut Fields) -> Result<()> {
        let bad = |field: &str, message: String| Error::Field {
            doc_type: self.id.clone(),
            field: field.to_string(),
            message,
        };
        for (name, value) in fields.iter_mut() {
            let def = self
                .field(name)
                .ok_or_else(|| bad(name, "no such field".into()))?;
            if value.type_name() != def.ty.name() {
                return Err(bad(
                    name,
                    format!("is {}, expected {}", value.type_name(), def.ty.name()),
                ));
            }
            match value {
                FieldValue::Enum(v) => {
                    let values = def.values.as_deref().unwrap_or_default();
                    if !values.contains(v) {
                        return Err(bad(name, format!("{v} is not one of {values:?}")));
                    }
                }
                FieldValue::Iban(v) => {
                    *v = normalise_iban(v).ok_or_else(|| bad(name, "invalid IBAN".into()))?;
                }
                FieldValue::Money(m)
                    if m.currency.len() != 3
                        || !m.currency.chars().all(|c| c.is_ascii_uppercase()) =>
                {
                    return Err(bad(
                        name,
                        format!("currency {} is not ISO 4217", m.currency),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Upper case without spaces, if the ISO 13616 checksum holds.
#[must_use]
pub fn normalise_iban(iban: &str) -> Option<String> {
    let s: String = iban
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if !(15..=34).contains(&s.len()) || !s.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let (head, tail) = s.split_at(4);
    let mut rem: u32 = 0;
    for c in tail.chars().chain(head.chars()) {
        // Letters count as two digits (A = 10 … Z = 35).
        let v = c.to_digit(36)?;
        rem = (rem * if v >= 10 { 100 } else { 10 } + v) % 97;
    }
    (rem == 1).then_some(s)
}

/// The known document types.
#[derive(Debug, Clone, Default)]
pub struct TypeRegistry {
    types: BTreeMap<String, DocType>,
}

impl TypeRegistry {
    /// The built-in types.
    ///
    /// # Panics
    ///
    /// If a shipped type file is invalid; the crate's tests read them all.
    #[must_use]
    pub fn builtin() -> Self {
        let mut r = Self::default();
        for (id, json) in BUILTIN {
            let t = DocType::parse(json).unwrap_or_else(|e| panic!("types/{id}.json: {e}"));
            assert_eq!(&t.id, id, "types/{id}.json has id {}", t.id);
            r.types.insert(t.id.clone(), t);
        }
        r
    }

    /// Adds a type (an extension's own); refuses an id that exists.
    pub fn add(&mut self, t: DocType) -> Result<()> {
        t.check()?;
        if self.types.contains_key(&t.id) {
            return Err(Error::DocType {
                id: t.id,
                message: "already defined".into(),
            });
        }
        self.types.insert(t.id.clone(), t);
        Ok(())
    }

    /// Adds every `*.json` of a directory.
    pub fn load_dir(&mut self, dir: &Path) -> Result<usize> {
        let mut n = 0;
        let mut paths: Vec<_> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        for p in paths {
            self.add(DocType::parse(&std::fs::read_to_string(&p)?)?)?;
            n += 1;
        }
        Ok(n)
    }

    /// A type by id.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&DocType> {
        self.types.get(id)
    }

    /// A type by id, or [`Error::UnknownType`].
    pub fn require(&self, id: &str) -> Result<&DocType> {
        self.get(id).ok_or_else(|| Error::UnknownType(id.into()))
    }

    /// Every type, by id.
    pub fn iter(&self) -> impl Iterator<Item = &DocType> {
        self.types.values()
    }
}
