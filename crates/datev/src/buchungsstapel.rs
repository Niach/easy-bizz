//! The EXTF Buchungsstapel (category 21, version 13) of one period.
//!
//! The mapping from [`Posting`] follows the table in
//! [`accounting::posting`]:
//!
//! | # | Column | From |
//! |---|---|---|
//! | 1 | Umsatz | `amount`, two decimals, decimal comma, no sign |
//! | 2 | Soll/Haben-Kennzeichen | `side` (of `account`) |
//! | 7 | Konto | `account` |
//! | 8 | Gegenkonto (ohne BU-Schlüssel) | `contra_account` |
//! | 9 | BU-Schlüssel | `bu_key`, without leading zeros, as in DATEV's sample |
//! | 10 | Belegdatum | `date` as TTMM; the year comes from header field 13 |
//! | 11 | Belegfeld 1 | `document_field_1`, characters DATEV refuses replaced |
//! | 14 | Buchungstext | `text` |
//! | 20 | Beleglink | `source_document` as `BEDI "<GUID>"` |
//! | 114 | Festschreibung | the batch's lock, as in header field 21 |
//! | 118 | Generalumkehr (GU) | `"1"` for a Storno, else `"0"` |
//!
//! WKZ Umsatz stays empty: the header's WKZ (EUR) applies. A Storno keeps
//! the original's BU key and sets GU, as DATEV's sample does ("501" and
//! "501 GU": same BU key, GU 0 and 1).

use accounting::{Buchungsstapel, Posting, Side};
use chrono::Datelike;

use crate::beleglink::beleglink;
use crate::export::{
    self, ExportError, ExportWarning, ExtfFile, Movement, Record, Settings, column_line,
    header_line,
};
use crate::spec::Format;

/// The characters DATEV allows in Belegfeld 1 besides ASCII letters, digits
/// and `_`.
const BELEGFELD_SPECIAL: &str = "$&%*+-/";

/// The longest Belegfeld 1.
const BELEGFELD_1_MAX: usize = 36;
/// The longest Buchungstext.
const BUCHUNGSTEXT_MAX: usize = 60;

/// Writes the batch as an EXTF Buchungsstapel.
///
/// The header's period (Datum vom/bis) is the batch's month, its
/// Festschreibung the batch's lock, its label `easy-bizz MM/YYYY`.
pub fn write(batch: &Buchungsstapel, settings: &Settings) -> Result<ExtfFile, ExportError> {
    settings.check()?;
    let period = batch.period();
    let from = period.first_day();
    let to = period.last_day();
    let fiscal_year = settings.fiscal_year_of(from);
    if settings.fiscal_year_of(to) != fiscal_year {
        return Err(ExportError::FiscalYear(format!(
            "period {period} crosses the start of a fiscal year"
        )));
    }
    let locked = batch.is_locked();
    let movement = Movement {
        from,
        to,
        label: format!("easy-bizz {:02}/{}", period.month, period.year),
        locked,
    };
    let mut text = header_line(
        Format::Buchungsstapel,
        settings,
        fiscal_year,
        Some(&movement),
    );
    text.push_str(&column_line(Format::Buchungsstapel));
    let mut warnings = Vec::new();
    for (i, posting) in batch.postings().iter().enumerate() {
        let record = row(posting, locked, settings, i + 3, &mut warnings)?;
        text.push_str(&record.finish());
    }
    Ok(ExtfFile {
        format: Format::Buchungsstapel,
        file_name: export::file_name(Format::Buchungsstapel, settings, Some(&period.to_string())),
        bytes: crate::csv::encode(&text),
        warnings,
    })
}

fn row(
    p: &Posting,
    locked: bool,
    settings: &Settings,
    line: usize,
    warnings: &mut Vec<ExportWarning>,
) -> Result<Record, ExportError> {
    p.validate()
        .map_err(|error| ExportError::Posting { id: p.id, error })?;
    settings.check_account(p.account)?;
    settings.check_account(p.contra_account)?;
    let mut r = Record::new(Format::Buchungsstapel, line);
    r.set(1, amount(p.amount));
    r.set(
        2,
        match p.side {
            Side::Soll => "S",
            Side::Haben => "H",
        },
    );
    r.set(7, p.account.to_string());
    r.set(8, p.contra_account.to_string());
    if let Some(bu) = p.bu_key {
        r.set(9, bu.to_string());
    }
    r.set(10, format!("{:02}{:02}", p.date.day(), p.date.month()));
    let (belegfeld, changed) = belegfeld_1(&p.document_field_1);
    if changed {
        warnings.push(ExportWarning {
            line,
            field: 11,
            message: format!(
                "Belegfeld 1 {:?} written as {belegfeld:?}: DATEV allows letters, digits and $ & % * + - / only",
                p.document_field_1
            ),
        });
    }
    r.set(11, belegfeld);
    r.text(14, &p.text, BUCHUNGSTEXT_MAX, warnings);
    r.set(20, beleglink(p.source_document));
    r.set(114, if locked { "1" } else { "0" });
    r.set(118, if p.is_storno() { "1" } else { "0" });
    Ok(r)
}

/// An amount as DATEV writes it: two decimals, decimal comma, no sign, no
/// thousands separator.
pub fn amount(a: rust_decimal::Decimal) -> String {
    format!("{:.2}", a.abs().round_dp(2)).replace('.', ",")
}

/// Belegfeld 1 with the characters DATEV refuses replaced: umlauts and ß
/// spelled out, anything else outside letters, digits and `$&%*+-/`
/// becomes `-`; cut to 36 characters. Returns the value and whether it
/// changed.
pub fn belegfeld_1(s: &str) -> (String, bool) {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'Ä' => out.push_str("Ae"),
            'Ö' => out.push_str("Oe"),
            'Ü' => out.push_str("Ue"),
            'ß' => out.push_str("ss"),
            c if c.is_ascii_alphanumeric() || c == '_' || BELEGFELD_SPECIAL.contains(c) => {
                out.push(c)
            }
            _ => out.push('-'),
        }
    }
    let cut: String = out.chars().take(BELEGFELD_1_MAX).collect();
    let changed = cut != s;
    (cut, changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts() {
        assert_eq!(amount("10555.3".parse().unwrap()), "10555,30");
        assert_eq!(amount("0.5".parse().unwrap()), "0,50");
        assert_eq!(amount("1234567.891".parse().unwrap()), "1234567,89");
    }

    #[test]
    fn belegfeld() {
        assert_eq!(belegfeld_1("Rg32029/2024"), ("Rg32029/2024".into(), false));
        assert_eq!(belegfeld_1("RE 2024.001"), ("RE-2024-001".into(), true));
        assert_eq!(belegfeld_1("Größe"), ("Groesse".into(), true));
    }
}
