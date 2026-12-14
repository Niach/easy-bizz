//! Personal accounts (Personenkonten): Debitoren for customers, Kreditoren
//! for suppliers, derived from invoice parties.
//!
//! A personal account has one digit more than the Sachkontenlänge: for the
//! standard length 4, Debitoren are 10000–69999 and Kreditoren 70000–99999.
//! A party is recognised by its [`PartyKey`]: the VAT identifier when it has
//! one, else a hash of its name and address. [`PersonalAccounts`] hands out
//! the next free number the first time it sees a key and the same number
//! every time after, so the assignment is stable as long as the register is
//! kept (it is a record kind of the app, `personal_account`).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::chart::personal_ranges;
use crate::posting::AccountNumber;

/// How a party is recognised.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum PartyKey {
    /// The VAT identifier, upper case without spaces, dots or dashes
    /// (`vat:DE123456789`).
    VatId(String),
    /// The first 128 bits of SHA-256 over the normalized name and address,
    /// hex (`hash:…`).
    NameAddress(String),
}

impl From<PartyKey> for String {
    fn from(key: PartyKey) -> String {
        key.to_string()
    }
}

impl TryFrom<String> for PartyKey {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        if let Some(v) = s.strip_prefix("vat:") {
            Ok(PartyKey::VatId(v.to_owned()))
        } else if let Some(h) = s.strip_prefix("hash:") {
            Ok(PartyKey::NameAddress(h.to_owned()))
        } else {
            Err(format!("party key {s:?} is neither vat: nor hash:"))
        }
    }
}

impl std::fmt::Display for PartyKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PartyKey::VatId(v) => write!(f, "vat:{v}"),
            PartyKey::NameAddress(h) => write!(f, "hash:{h}"),
        }
    }
}

/// A business partner as an invoice names it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Party {
    /// Name (BT-27 / BT-44).
    pub name: String,
    /// VAT identifier (BT-31 / BT-48).
    pub vat_id: Option<String>,
    /// Address line 1.
    pub street: Option<String>,
    /// Post code.
    pub post_code: Option<String>,
    /// City.
    pub city: Option<String>,
    /// Country code.
    pub country: Option<String>,
}

fn address_fields(
    address: Option<&einvoice::model::PostalAddress>,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    match address {
        Some(a) => (
            a.line1.clone(),
            a.post_code.clone(),
            a.city.clone(),
            Some(a.country_code.clone()).filter(|c| !c.is_empty()),
        ),
        None => (None, None, None, None),
    }
}

impl Party {
    /// The seller of an invoice (BG-4).
    pub fn from_seller(seller: &einvoice::model::Seller) -> Party {
        let (street, post_code, city, country) = address_fields(seller.address.as_ref());
        Party {
            name: seller.name.clone(),
            vat_id: seller.vat_identifier.clone(),
            street,
            post_code,
            city,
            country,
        }
    }

    /// The buyer of an invoice (BG-7).
    pub fn from_buyer(buyer: &einvoice::model::Buyer) -> Party {
        let (street, post_code, city, country) = address_fields(buyer.address.as_ref());
        Party {
            name: buyer.name.clone(),
            vat_id: buyer.vat_identifier.clone(),
            street,
            post_code,
            city,
            country,
        }
    }

    /// The key the party is recognised by.
    pub fn key(&self) -> PartyKey {
        if let Some(vat) = self.vat_id.as_deref().map(normalize_vat_id)
            && !vat.is_empty()
        {
            return PartyKey::VatId(vat);
        }
        let fold = |s: Option<&str>| {
            s.unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        };
        let canonical = [
            fold(Some(&self.name)),
            fold(self.street.as_deref()),
            fold(self.post_code.as_deref()),
            fold(self.city.as_deref()),
            fold(self.country.as_deref()),
        ]
        .join("\n");
        let digest = Sha256::digest(canonical.as_bytes());
        let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
        PartyKey::NameAddress(hex)
    }
}

/// A VAT identifier upper case, without spaces, dots or dashes.
pub fn normalize_vat_id(vat: &str) -> String {
    vat.chars()
        .filter(|c| !c.is_whitespace() && *c != '.' && *c != '-')
        .flat_map(char::to_uppercase)
        .collect()
}

/// Debitor or Kreditor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartyRole {
    /// A customer (outgoing invoices).
    Debitor,
    /// A supplier (incoming invoices).
    Kreditor,
}

/// One assigned personal account (the DATEV Debitoren/Kreditoren master
/// data row).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalAccount {
    /// The account number.
    pub number: AccountNumber,
    /// Debitor or Kreditor.
    pub role: PartyRole,
    /// How the party is recognised.
    pub key: PartyKey,
    /// The party's name when first seen.
    pub name: String,
    /// The party's VAT identifier, normalized.
    pub vat_id: Option<String>,
}

/// The register is full: every number of the range is taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no free {0:?} account left")]
pub struct RangeExhausted(pub PartyRole);

/// The register of personal accounts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalAccounts {
    sachkontenlaenge: u8,
    accounts: Vec<PersonalAccount>,
}

impl PersonalAccounts {
    /// An empty register for a chart with `sachkontenlaenge`.
    pub fn new(sachkontenlaenge: u8) -> Self {
        PersonalAccounts {
            sachkontenlaenge,
            accounts: Vec::new(),
        }
    }

    /// A register restored from its rows.
    pub fn from_accounts(sachkontenlaenge: u8, accounts: Vec<PersonalAccount>) -> Self {
        PersonalAccounts {
            sachkontenlaenge,
            accounts,
        }
    }

    /// Every assigned account.
    pub fn accounts(&self) -> &[PersonalAccount] {
        &self.accounts
    }

    /// The account range of `role`.
    pub fn range(&self, role: PartyRole) -> std::ops::RangeInclusive<AccountNumber> {
        let (d, k) = personal_ranges(self.sachkontenlaenge);
        match role {
            PartyRole::Debitor => d,
            PartyRole::Kreditor => k,
        }
    }

    /// The account of `party` as `role`, if assigned.
    pub fn lookup(&self, role: PartyRole, party: &Party) -> Option<&PersonalAccount> {
        let key = party.key();
        self.accounts
            .iter()
            .find(|a| a.role == role && a.key == key)
    }

    /// The account of `party` as `role`; assigns the next free number the
    /// first time. Returns the account and whether it is new.
    pub fn assign(
        &mut self,
        role: PartyRole,
        party: &Party,
    ) -> Result<(AccountNumber, bool), RangeExhausted> {
        if let Some(a) = self.lookup(role, party) {
            return Ok((a.number, false));
        }
        let range = self.range(role);
        let next = self
            .accounts
            .iter()
            .filter(|a| a.role == role)
            .map(|a| a.number)
            .max()
            .map_or(*range.start(), |n| n + 1);
        if !range.contains(&next) {
            return Err(RangeExhausted(role));
        }
        self.accounts.push(PersonalAccount {
            number: next,
            role,
            key: party.key(),
            name: party.name.clone(),
            vat_id: party.vat_id.as_deref().map(normalize_vat_id),
        });
        Ok((next, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn party(name: &str, vat: Option<&str>) -> Party {
        Party {
            name: name.into(),
            vat_id: vat.map(Into::into),
            street: Some("Hauptstraße 1".into()),
            post_code: Some("80331".into()),
            city: Some("München".into()),
            country: Some("DE".into()),
        }
    }

    #[test]
    fn vat_id_wins_and_is_normalized() {
        assert_eq!(
            party("A", Some("de 123.456-789")).key(),
            PartyKey::VatId("DE123456789".into())
        );
    }

    #[test]
    fn name_hash_ignores_case_and_spacing() {
        let a = party("Bäckerei  Huber GmbH", None);
        let mut b = party("bäckerei huber gmbh ", None);
        assert_eq!(a.key(), b.key());
        b.city = Some("Augsburg".into());
        assert_ne!(a.key(), b.key());
    }

    #[test]
    fn assignment_is_stable_and_per_role() {
        let mut reg = PersonalAccounts::new(4);
        let a = party("A", Some("DE111111111"));
        let b = party("B", None);
        assert_eq!(reg.assign(PartyRole::Kreditor, &a), Ok((70000, true)));
        assert_eq!(reg.assign(PartyRole::Kreditor, &b), Ok((70001, true)));
        assert_eq!(reg.assign(PartyRole::Kreditor, &a), Ok((70000, false)));
        assert_eq!(reg.assign(PartyRole::Debitor, &a), Ok((10000, true)));
        let json = serde_json::to_string(&reg).unwrap();
        let mut back: PersonalAccounts = serde_json::from_str(&json).unwrap();
        assert_eq!(back.assign(PartyRole::Kreditor, &b), Ok((70001, false)));
    }

    #[test]
    fn range_exhaustion_is_an_error() {
        let mut reg = PersonalAccounts::new(4);
        reg.accounts.push(PersonalAccount {
            number: 99999,
            role: PartyRole::Kreditor,
            key: PartyKey::VatId("X".into()),
            name: "X".into(),
            vat_id: None,
        });
        assert_eq!(
            reg.assign(PartyRole::Kreditor, &party("Y", None)),
            Err(RangeExhausted(PartyRole::Kreditor))
        );
    }
}
