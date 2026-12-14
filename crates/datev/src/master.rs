//! Master data: Debitoren/Kreditoren (category 16, version 5) and
//! Kontenbeschriftungen (category 20, version 3).
//!
//! Both headers leave the movement fields (15–22) empty, as in DATEV's
//! Debitoren/Kreditoren example header.

use std::collections::BTreeMap;

use accounting::posting::AccountNumber;
use accounting::{Party, PersonalAccount};

use crate::export::{
    self, ExportError, ExportWarning, ExtfFile, Record, Settings, column_line, digits, header_line,
};
use crate::spec::Format;

/// EU member states as DATEV writes them in EU-Land (Greece `EL`, Northern
/// Ireland `XI`).
const EU: [&str; 28] = [
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "EL", "ES", "FI", "FR", "HR", "HU", "IE", "IT",
    "LT", "LU", "LV", "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK", "XI",
];

/// Writes the personal accounts as Debitoren/Kreditoren master data, in
/// account order. `addresses` adds the party's address where known (the
/// register itself keeps only name and VAT identifier).
///
/// Filled: Konto, Name (Adressattyp Unternehmen), Adressattyp `2`
/// (Unternehmen, DATEV's default), Kurzbezeichnung, EU-Land and EU-UStID
/// (from an EU VAT identifier), and the address: Adressart `STR`, Straße,
/// Postleitzahl (digits only, as DATEV allows), Ort, Land.
pub fn debitoren_kreditoren(
    accounts: &[PersonalAccount],
    addresses: &BTreeMap<AccountNumber, Party>,
    settings: &Settings,
) -> Result<ExtfFile, ExportError> {
    settings.check()?;
    let format = Format::DebitorenKreditoren;
    let mut text = header_line(
        format,
        settings,
        settings.fiscal_year_of(settings.created_at.date()),
        None,
    );
    text.push_str(&column_line(format));
    let mut sorted: Vec<&PersonalAccount> = accounts.iter().collect();
    sorted.sort_by_key(|a| a.number);
    let mut warnings = Vec::new();
    for (i, a) in sorted.into_iter().enumerate() {
        let line = i + 3;
        if digits(a.number) != settings.max_account_digits() {
            return Err(ExportError::MasterData(format!(
                "personal account {} must have {} digits (Sachkontenlänge + 1)",
                a.number,
                settings.max_account_digits()
            )));
        }
        let mut r = Record::new(format, line);
        r.set(1, a.number.to_string());
        r.text(2, &a.name, 50, &mut warnings);
        r.set(7, "2");
        let (short, _) = crate::csv::clean_text(&a.name, 15);
        r.set(8, short);
        if let Some(vat) = &a.vat_id {
            match split_vat_id(vat) {
                Some((country, id)) => {
                    r.set(9, country);
                    r.set(10, id);
                }
                None => warnings.push(ExportWarning {
                    line,
                    field: 10,
                    message: format!(
                        "VAT identifier {vat:?} is not an EU one with at most 13 characters after the country code; left out"
                    ),
                }),
            }
        }
        if let Some(p) = addresses.get(&a.number) {
            address(&mut r, p, line, &mut warnings);
        }
        text.push_str(&r.finish());
    }
    Ok(ExtfFile {
        format,
        file_name: export::file_name(format, settings, None),
        bytes: crate::csv::encode(&text),
        warnings,
    })
}

fn address(r: &mut Record, p: &Party, line: usize, warnings: &mut Vec<ExportWarning>) {
    if let Some(street) = p.street.as_deref().filter(|s| !s.trim().is_empty()) {
        r.set(15, "STR");
        r.text(16, street, 36, warnings);
    }
    if let Some(pc) = p
        .post_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if pc.len() <= 10 && pc.chars().all(|c| c.is_ascii_digit()) {
            r.set(18, pc);
        } else {
            warnings.push(ExportWarning {
                line,
                field: 18,
                message: format!(
                    "post code {pc:?} left out: DATEV's Postleitzahl takes at most 10 digits"
                ),
            });
        }
    }
    if let Some(city) = p.city.as_deref().filter(|s| !s.trim().is_empty()) {
        r.text(19, city, 30, warnings);
    }
    if let Some(country) = p.country.as_deref().map(str::trim) {
        if country.len() == 2 && country.chars().all(|c| c.is_ascii_uppercase()) {
            r.set(20, country);
        } else if !country.is_empty() {
            warnings.push(ExportWarning {
                line,
                field: 20,
                message: format!("country {country:?} is not an ISO 3166 code; left out"),
            });
        }
    }
}

/// An EU VAT identifier split into DATEV's EU-Land and EU-UStID.
pub fn split_vat_id(vat: &str) -> Option<(String, String)> {
    let vat = accounting::parties::normalize_vat_id(vat);
    let country = vat.get(..2)?;
    let id = &vat[2..];
    let country = if country == "GR" { "EL" } else { country };
    (EU.contains(&country)
        && !id.is_empty()
        && id.len() <= 13
        && id.chars().all(|c| c.is_ascii_alphanumeric()))
    .then(|| (country.to_owned(), id.to_owned()))
}

/// An individual label of a general-ledger account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountLabel {
    /// The Sachkonto.
    pub account: AccountNumber,
    /// The label, at most 40 characters.
    pub label: String,
    /// The long label, at most 300 characters.
    pub long_label: Option<String>,
}

/// Writes individual account labels as Kontenbeschriftungen (Sprach-ID
/// `de-DE`). Only individually labelled accounts belong here: DATEV's
/// standard labels come with its chart and should not be overwritten.
pub fn kontenbeschriftungen(
    labels: &[AccountLabel],
    settings: &Settings,
) -> Result<ExtfFile, ExportError> {
    settings.check()?;
    let format = Format::Kontenbeschriftungen;
    let mut text = header_line(
        format,
        settings,
        settings.fiscal_year_of(settings.created_at.date()),
        None,
    );
    text.push_str(&column_line(format));
    let mut sorted: Vec<&AccountLabel> = labels.iter().collect();
    sorted.sort_by_key(|l| l.account);
    let mut warnings = Vec::new();
    for (i, l) in sorted.into_iter().enumerate() {
        if l.account == 0 || digits(l.account) > usize::from(settings.sachkontenlaenge) {
            return Err(ExportError::MasterData(format!(
                "account {} is not a Sachkonto of at most {} digits (personal accounts go into Debitoren/Kreditoren)",
                l.account, settings.sachkontenlaenge
            )));
        }
        let mut r = Record::new(format, i + 3);
        r.set(1, l.account.to_string());
        r.text(2, &l.label, 40, &mut warnings);
        r.set(3, "de-DE");
        r.text(
            4,
            l.long_label.as_deref().unwrap_or(&l.label),
            300,
            &mut warnings,
        );
        text.push_str(&r.finish());
    }
    Ok(ExtfFile {
        format,
        file_name: export::file_name(format, settings, None),
        bytes: crate::csv::encode(&text),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vat_ids() {
        assert_eq!(
            split_vat_id("DE 123 456 789"),
            Some(("DE".into(), "123456789".into()))
        );
        assert_eq!(
            split_vat_id("ATU12345678"),
            Some(("AT".into(), "U12345678".into()))
        );
        assert_eq!(split_vat_id("GR123456789").unwrap().0, "EL");
        assert_eq!(split_vat_id("CHE-123.456.789"), None);
        assert_eq!(split_vat_id("DE"), None);
    }
}
