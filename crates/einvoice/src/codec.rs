//! Helpers shared by the CII and UBL codecs: path lookup with namespace
//! prefixes, typed value parsing and formatting.

use std::str::FromStr;

use crate::FormatError;
use crate::extended::Quantity;
use crate::model::{Date, Decimal, Identifier};
use crate::xml::Element;

/// The namespace URI behind a path prefix. CII and UBL use disjoint
/// prefixes, so one table serves both codecs.
fn ns(prefix: &str) -> &'static str {
    match prefix {
        "rsm" => crate::cii::RSM,
        "ram" => crate::cii::RAM,
        "udt" => crate::cii::UDT,
        "qdt" => crate::cii::QDT,
        "cac" => crate::ubl::CAC,
        "cbc" => crate::ubl::CBC,
        other => panic!("unknown path prefix {other}"),
    }
}

fn step(s: &str) -> (&'static str, &str) {
    let (prefix, name) = s.split_once(':').expect("path step needs a prefix");
    (ns(prefix), name)
}

impl Element {
    /// The first element at `path` (`pfx:Name/pfx:Name`, first match per step).
    pub(crate) fn get(&self, path: &str) -> Option<&Element> {
        let mut cur = self;
        for s in path.split('/') {
            let (ns, name) = step(s);
            cur = cur.child(ns, name)?;
        }
        Some(cur)
    }

    /// All elements at `path`, fanning out over every step.
    pub(crate) fn all(&self, path: &str) -> Vec<&Element> {
        let mut cur = vec![self];
        for s in path.split('/') {
            let (ns, name) = step(s);
            cur = cur.iter().flat_map(|e| e.children(ns, name)).collect();
        }
        cur
    }

    /// Trimmed text at `path`, if the element exists.
    pub(crate) fn text_at(&self, path: &str) -> Option<String> {
        self.get(path).map(Element::value)
    }

    /// The element's trimmed text.
    pub(crate) fn value(&self) -> String {
        self.text.trim().to_owned()
    }

    /// Trimmed text at `path`, or a [`FormatError::MissingElement`].
    pub(crate) fn req_text(&self, path: &str) -> Result<String, FormatError> {
        self.text_at(path).ok_or_else(|| self.missing(path))
    }

    /// The element at `path`, or a [`FormatError::MissingElement`].
    pub(crate) fn req(&self, path: &str) -> Result<&Element, FormatError> {
        self.get(path).ok_or_else(|| self.missing(path))
    }

    pub(crate) fn missing(&self, path: &str) -> FormatError {
        FormatError::MissingElement {
            path: format!("{}/{}", self.name, strip_prefixes(path)),
        }
    }

    pub(crate) fn path_of(&self, path: &str) -> String {
        format!("{}/{}", self.name, strip_prefixes(path))
    }

    /// A decimal at `path`, if present.
    pub(crate) fn dec_at(&self, path: &str) -> Result<Option<Decimal>, FormatError> {
        self.get(path)
            .map(|e| parse_decimal(&e.text, &self.path_of(path)))
            .transpose()
    }

    /// A mandatory decimal at `path`.
    pub(crate) fn req_dec(&self, path: &str) -> Result<Decimal, FormatError> {
        self.dec_at(path)?.ok_or_else(|| self.missing(path))
    }

    /// The boolean at `path`, if present.
    pub(crate) fn bool_at(&self, path: &str) -> Result<Option<bool>, FormatError> {
        self.get(path)
            .map(|e| parse_bool(&e.text, &self.path_of(path)))
            .transpose()
    }

    /// The quantity at `path` with its `unitCode`, if present.
    pub(crate) fn quantity_at(&self, path: &str) -> Result<Option<Quantity>, FormatError> {
        Ok(self.dec_at(path)?.map(|value| Quantity {
            value,
            unit_code: Some(self.attr_at(path, "unitCode")).filter(|u| !u.is_empty()),
        }))
    }

    /// An attribute of the element at `path`, trimmed; empty if absent.
    pub(crate) fn attr_at(&self, path: &str, attr: &str) -> String {
        self.get(path)
            .and_then(|e| e.attr(attr))
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    /// The text at `path` as an identifier whose scheme is in `scheme_attr`.
    pub(crate) fn ident_at(&self, path: &str, scheme_attr: &str) -> Option<Identifier> {
        self.get(path).map(|e| e.ident(scheme_attr))
    }

    /// This element as an identifier whose scheme is in `scheme_attr`.
    pub(crate) fn ident(&self, scheme_attr: &str) -> Identifier {
        Identifier {
            value: self.value(),
            scheme: self.attr(scheme_attr).map(|s| s.trim().to_owned()),
        }
    }
}

fn strip_prefixes(path: &str) -> String {
    path.split('/')
        .map(|s| s.split_once(':').map_or(s, |(_, n)| n))
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn parse_decimal(text: &str, path: &str) -> Result<Decimal, FormatError> {
    let t = text.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    Decimal::from_str_exact(t)
        .or_else(|_| Decimal::from_str(t))
        .map_err(|_| FormatError::InvalidValue {
            path: path.to_owned(),
            value: text.to_owned(),
            expected: "decimal",
        })
}

/// Parses `YYYYMMDD` (UN/CEFACT format 102).
pub(crate) fn parse_date_102(text: &str, path: &str) -> Result<Date, FormatError> {
    let t = text.trim();
    let err = || FormatError::InvalidValue {
        path: path.to_owned(),
        value: text.to_owned(),
        expected: "date (YYYYMMDD)",
    };
    if t.len() != 8 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return Err(err());
    }
    Date::parse_from_str(t, "%Y%m%d").map_err(|_| err())
}

/// Parses `YYYY-MM-DD` (xs:date), ignoring a time zone suffix.
pub(crate) fn parse_date_iso(text: &str, path: &str) -> Result<Date, FormatError> {
    let t = text.trim();
    let err = || FormatError::InvalidValue {
        path: path.to_owned(),
        value: text.to_owned(),
        expected: "date (YYYY-MM-DD)",
    };
    let day = t.get(..10).ok_or_else(err)?;
    let zone = &t[10..];
    if !(zone.is_empty()
        || zone == "Z"
        || (zone.len() == 6 && (zone.starts_with('+') || zone.starts_with('-'))))
    {
        return Err(err());
    }
    Date::parse_from_str(day, "%Y-%m-%d").map_err(|_| err())
}

pub(crate) fn date_102(d: Date) -> String {
    d.format("%Y%m%d").to_string()
}

pub(crate) fn date_iso(d: Date) -> String {
    d.format("%Y-%m-%d").to_string()
}

pub(crate) fn parse_bool(text: &str, path: &str) -> Result<bool, FormatError> {
    match text.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(FormatError::InvalidValue {
            path: path.to_owned(),
            value: text.to_owned(),
            expected: "boolean",
        }),
    }
}

/// Payment terms (BT-20) as written: XRechnung demands a line break after
/// every cash discount line (`#SKONTO#…#`, BR-DE-18), also after the last,
/// where reading trims it.
pub(crate) fn payment_terms(terms: &str) -> String {
    let last = terms.lines().last().unwrap_or_default().trim();
    let structured = last.len() > 1 && last.starts_with('#') && last.ends_with('#');
    if structured && !terms.ends_with('\n') {
        format!("{terms}\n")
    } else {
        terms.to_owned()
    }
}

/// BT-8 as the model holds it (UNTDID 2005) and as CII writes it (UNTDID
/// 2475): invoice date, delivery date, date of payment.
const TAX_POINT_DATE_CODES: &[(&str, &str)] = &[("3", "5"), ("35", "29"), ("432", "72")];

/// A CII `ram:DueDateTypeCode` as BT-8. Other codes stay as written.
pub(crate) fn tax_point_code_from_cii(code: String) -> String {
    TAX_POINT_DATE_CODES
        .iter()
        .find(|(_, cii)| *cii == code)
        .map_or(code, |(model, _)| (*model).to_owned())
}

/// BT-8 as a CII `ram:DueDateTypeCode`. Other codes stay as written.
pub(crate) fn tax_point_code_to_cii(code: &str) -> &str {
    TAX_POINT_DATE_CODES
        .iter()
        .find(|(model, _)| *model == code)
        .map_or(code, |(_, cii)| cii)
}

/// `Some(x)` unless every field of `x` equals its default.
pub(crate) fn non_default<T: Default + PartialEq>(x: T) -> Option<T> {
    (x != T::default()).then_some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_cash_discounts_with_a_line_break() {
        let skonto = "#SKONTO#TAGE=14#PROZENT=2.25#";
        assert_eq!(payment_terms(skonto), format!("{skonto}\n"));
        let closed = format!("30 Tage\n{skonto}\n");
        assert_eq!(payment_terms(&closed), closed);
        let text = format!("{skonto}\n30 Tage");
        assert_eq!(payment_terms(&text), text);
        assert_eq!(payment_terms("#"), "#");
    }

    #[test]
    fn translates_the_tax_point_date_code() {
        for (model, cii) in [("3", "5"), ("35", "29"), ("432", "72"), ("99", "99")] {
            assert_eq!(tax_point_code_from_cii(cii.to_owned()), model);
            assert_eq!(tax_point_code_to_cii(model), cii);
        }
    }

    #[test]
    fn parses_values() {
        assert_eq!(
            parse_decimal(" 100.50 ", "p").unwrap().to_string(),
            "100.50"
        );
        assert_eq!(parse_decimal("-3", "p").unwrap().to_string(), "-3");
        assert!(parse_decimal("1,5", "p").is_err());
        assert_eq!(
            parse_date_102("20240229", "p").unwrap(),
            Date::from_ymd_opt(2024, 2, 29).unwrap()
        );
        assert!(parse_date_102("2024-02-29", "p").is_err());
        assert!(parse_date_102("20230229", "p").is_err());
        assert_eq!(
            parse_date_iso("2024-02-29+01:00", "p").unwrap(),
            Date::from_ymd_opt(2024, 2, 29).unwrap()
        );
        assert!(parse_date_iso("2024-2-29", "p").is_err());
        assert!(parse_bool("true", "p").unwrap());
        assert!(parse_bool("yes", "p").is_err());
    }
}
