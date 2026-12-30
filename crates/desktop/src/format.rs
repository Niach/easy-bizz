//! de-DE numbers, money, dates and relative times for every surface.
//!
//! The surfaces carry raw data (`1273.82`, `"2027-01-28"`); eUI picks the
//! value apart and asks this [`Formatter`] for the text. Rounding and digit
//! grouping are eUI's own (its English formatter), only the separators,
//! symbols, names and patterns are German, as CLDR / `Intl` writes them.

use std::sync::LazyLock;

use chrono::{Local, Offset, TimeZone};
use eui_core::format::{
    ByteUnit, DateNames, DateOptions, DateStyle, DateValue, ENGLISH, Formatter, NumberOptions,
    PluralCategory, RelativeUnit, currency_digits, english_names, format_pattern, utc_fields,
};
use rust_decimal::Decimal;

use crate::lang::{self, Language};
use crate::tr;

/// Keeps a value and its unit on one line (`1.273,82 €`).
const NBSP: char = '\u{a0}';

static NAMES: LazyLock<DateNames> = LazyLock::new(|| {
    let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    DateNames {
        months: list(&[
            "Januar",
            "Februar",
            "März",
            "April",
            "Mai",
            "Juni",
            "Juli",
            "August",
            "September",
            "Oktober",
            "November",
            "Dezember",
        ]),
        months_short: list(&[
            "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.",
            "Dez.",
        ]),
        weekdays: list(&[
            "Sonntag",
            "Montag",
            "Dienstag",
            "Mittwoch",
            "Donnerstag",
            "Freitag",
            "Samstag",
        ]),
        weekdays_short: list(&["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"]),
        day_periods: list(&["AM", "PM"]),
    }
});

/// The names in the app's language.
fn names() -> &'static DateNames {
    match lang::current() {
        Language::German => &NAMES,
        Language::English => english_names(),
    }
}

/// The German formatter; in the English app the names are English. Instants are shown in the computer's time zone,
/// calendar days (`yyyy-mm-dd`) never shift.
#[derive(Debug, Clone, Copy, Default)]
pub struct GermanFormatter;

impl Formatter for GermanFormatter {
    fn locale(&self) -> String {
        match lang::current() {
            Language::German => "de-DE".into(),
            Language::English => "en-GB".into(),
        }
    }

    fn number(&self, value: f64, options: NumberOptions) -> String {
        ENGLISH
            .number(value, options)
            .chars()
            .map(|c| match c {
                '-' => '−',
                ',' => '.',
                '.' => ',',
                c => c,
            })
            .collect()
    }

    fn currency(&self, value: f64, code: &str, options: NumberOptions) -> String {
        let code = code.to_uppercase();
        let decimals = options.decimals.unwrap_or_else(|| currency_digits(&code));
        let amount = self.number(
            value,
            NumberOptions {
                decimals: Some(decimals),
                ..options
            },
        );
        let symbol = match code.as_str() {
            "EUR" => "€",
            "USD" => "$",
            "GBP" => "£",
            other => other,
        };
        format!("{amount}{NBSP}{symbol}")
    }

    fn percent(&self, value: f64, decimals: Option<u32>) -> String {
        let english = ENGLISH.percent(value, decimals);
        let digits: String = english
            .trim_end_matches('%')
            .chars()
            .map(|c| match c {
                '-' => '−',
                ',' => '.',
                '.' => ',',
                c => c,
            })
            .collect();
        format!("{digits}{NBSP}%")
    }

    fn date(&self, value: DateValue, options: &DateOptions) -> String {
        let offset = if value.date_only {
            0
        } else {
            self.offset_minutes(value.ms)
        };
        let fields = utc_fields(value.ms + f64::from(offset) * 60_000.0);
        if let Some(pattern) = &options.format {
            return format_pattern(pattern, &fields, names());
        }
        let style = options.style.unwrap_or_default();
        let pattern = match style {
            DateStyle::Short => "dd.MM.yy",
            DateStyle::Medium => "dd.MM.yyyy",
            DateStyle::Long => "d. MMMM yyyy",
            DateStyle::Full => "EEEE, d. MMMM yyyy",
        };
        let date = format_pattern(pattern, &fields, names());
        if !options.time {
            return date;
        }
        let time = format_pattern("HH:mm", &fields, &NAMES);
        match style {
            DateStyle::Short | DateStyle::Medium => format!("{date}, {time}"),
            DateStyle::Long | DateStyle::Full => tr!("{} um {}", date, time),
        }
    }

    fn relative_time(&self, value: i64, unit: RelativeUnit) -> String {
        if lang::current() == Language::English {
            return ENGLISH.relative_time(value, unit);
        }
        let named = match (unit, value) {
            (RelativeUnit::Second, 0) => Some("jetzt"),
            (RelativeUnit::Minute, 0) => Some("in dieser Minute"),
            (RelativeUnit::Hour, 0) => Some("in dieser Stunde"),
            (RelativeUnit::Day, -2) => Some("vorgestern"),
            (RelativeUnit::Day, -1) => Some("gestern"),
            (RelativeUnit::Day, 0) => Some("heute"),
            (RelativeUnit::Day, 1) => Some("morgen"),
            (RelativeUnit::Day, 2) => Some("übermorgen"),
            (RelativeUnit::Week, -1) => Some("letzte Woche"),
            (RelativeUnit::Week, 0) => Some("diese Woche"),
            (RelativeUnit::Week, 1) => Some("nächste Woche"),
            (RelativeUnit::Month, -1) => Some("letzten Monat"),
            (RelativeUnit::Month, 0) => Some("diesen Monat"),
            (RelativeUnit::Month, 1) => Some("nächsten Monat"),
            (RelativeUnit::Year, -1) => Some("letztes Jahr"),
            (RelativeUnit::Year, 0) => Some("dieses Jahr"),
            (RelativeUnit::Year, 1) => Some("nächstes Jahr"),
            _ => None,
        };
        if let Some(named) = named {
            return named.into();
        }
        let count = value.unsigned_abs();
        // Dative, as both "vor" and "in" ask for.
        let (one, many) = match unit {
            RelativeUnit::Second => ("Sekunde", "Sekunden"),
            RelativeUnit::Minute => ("Minute", "Minuten"),
            RelativeUnit::Hour => ("Stunde", "Stunden"),
            RelativeUnit::Day => ("Tag", "Tagen"),
            RelativeUnit::Week => ("Woche", "Wochen"),
            RelativeUnit::Month => ("Monat", "Monaten"),
            RelativeUnit::Year => ("Jahr", "Jahren"),
        };
        let unit = if count == 1 { one } else { many };
        let count = self.number(count as f64, NumberOptions::default());
        let word = if value < 0 { "vor" } else { "in" };
        format!("{word} {count} {unit}")
    }

    fn plural(&self, value: f64) -> PluralCategory {
        if value.abs() == 1.0 {
            PluralCategory::One
        } else {
            PluralCategory::Other
        }
    }

    fn bytes(&self, value: f64, unit: ByteUnit) -> String {
        let decimals = u32::from(value.fract() != 0.0);
        let number = self.number(
            value,
            NumberOptions {
                decimals: Some(decimals),
                grouping: true,
            },
        );
        let unit = match unit {
            ByteUnit::Byte => "Byte",
            ByteUnit::Kilobyte => "kB",
            ByteUnit::Megabyte => "MB",
            ByteUnit::Gigabyte => "GB",
        };
        format!("{number}{NBSP}{unit}")
    }

    /// German has no short form for thousands: `12.000`, then `1,2 Mio.`.
    fn compact(&self, value: f64, code: Option<&str>, decimals: Option<u32>) -> String {
        let (scaled, word) = match value.abs() {
            v if v >= 999_950_000_000.0 => (value / 1e12, "Bio."),
            v if v >= 999_950_000.0 => (value / 1e9, "Mrd."),
            v if v >= 999_950.0 => (value / 1e6, "Mio."),
            _ => {
                let options = NumberOptions {
                    decimals: Some(decimals.unwrap_or(0)),
                    grouping: true,
                };
                return match code {
                    Some(code) => self.currency(value, code, options),
                    None => self.number(value, options),
                };
            }
        };
        let decimals = decimals.unwrap_or(u32::from((scaled * 10.0).round() % 10.0 != 0.0));
        let options = NumberOptions {
            decimals: Some(decimals),
            grouping: true,
        };
        match code {
            // "1,2 €" → "1,2 Mio. €"
            Some(code) => self.currency(scaled, code, options).replacen(
                NBSP,
                &format!("{NBSP}{word}{NBSP}"),
                1,
            ),
            None => format!("{}{NBSP}{word}", self.number(scaled, options)),
        }
    }

    fn offset_minutes(&self, utc_ms: f64) -> i32 {
        Local
            .timestamp_millis_opt(utc_ms as i64)
            .single()
            .map_or(0, |at| at.offset().fix().local_minus_utc() / 60)
    }
}

/// An amount as a person types it: `1.250,00`, `1250`, `1250,5`. A single
/// point reads as a decimal point unless it groups thousands (`12.50` is
/// twelve fifty, `1.250` is one thousand two hundred and fifty), so a slip
/// of the separator never multiplies an amount by a hundred.
pub fn parse_amount(text: &str) -> Option<Decimal> {
    let text: String = text
        .trim()
        .trim_end_matches('€')
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let (whole, cents) = match text.split_once(',') {
        Some((whole, cents)) => (whole, cents),
        None => match text.split_once('.') {
            Some((whole, cents)) if cents.len() != 3 && !cents.contains('.') => {
                return plain(whole, cents);
            }
            _ => (text.as_str(), ""),
        },
    };
    let groups: Vec<&str> = whole.split('.').collect();
    let grouped = groups.len() == 1
        || ((1..=3).contains(&groups[0].len()) && groups[1..].iter().all(|g| g.len() == 3));
    if !grouped {
        return None;
    }
    plain(&groups.concat(), cents)
}

fn plain(whole: &str, cents: &str) -> Option<Decimal> {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(cents) {
        return None;
    }
    format!("{whole}.{cents}0").parse().ok()
}

#[cfg(test)]
mod tests {
    use eui_core::format::{format_date_value, parse_number};
    use serde_json::json;

    use super::*;

    const DE: GermanFormatter = GermanFormatter;

    fn decimals(n: u32) -> NumberOptions {
        NumberOptions {
            decimals: Some(n),
            grouping: true,
        }
    }

    fn date(value: &str, style: DateStyle) -> String {
        let options = DateOptions {
            style: Some(style),
            ..Default::default()
        };
        format_date_value(&DE, &json!(value), &options)
    }

    #[test]
    fn money() {
        let eur = |v| DE.currency(v, "EUR", NumberOptions::default());
        assert_eq!(eur(1273.82), "1.273,82\u{a0}€");
        assert_eq!(eur(-54.9), "−54,90\u{a0}€");
        assert_eq!(eur(0.0), "0,00\u{a0}€");
        assert_eq!(eur(1_234_567.005), "1.234.567,01\u{a0}€");
        assert_eq!(
            DE.currency(1500.0, "jpy", NumberOptions::default()),
            "1.500\u{a0}JPY"
        );
    }

    #[test]
    fn numbers_and_percents() {
        assert_eq!(DE.number(1234.5, NumberOptions::default()), "1.234,5");
        assert_eq!(DE.number(1234.5, decimals(2)), "1.234,50");
        assert_eq!(DE.percent(0.19, None), "19\u{a0}%");
        assert_eq!(DE.percent(0.075, Some(1)), "7,5\u{a0}%");
        assert_eq!(DE.bytes(1.5, ByteUnit::Megabyte), "1,5\u{a0}MB");
    }

    #[test]
    fn typed_numbers_read_back() {
        assert_eq!(parse_number(&DE, "1.273,82"), Some(1273.82));
        assert_eq!(parse_number(&DE, "0,5"), Some(0.5));
    }

    #[test]
    fn typed_amounts() {
        let amount = |text: &str| parse_amount(text).map(|a| a.normalize().to_string());
        for (typed, read) in [
            ("1.250,00", "1250"),
            ("1250", "1250"),
            ("1250,5 €", "1250.5"),
            ("1.250", "1250"),
            ("12.50", "12.5"),
            ("1.234.567,89", "1234567.89"),
            ("0,01", "0.01"),
        ] {
            assert_eq!(amount(typed).as_deref(), Some(read), "{typed}");
        }
        for typed in ["", "abc", "-5", "1,2,3", "12.50,00", "1.2.3", ",5"] {
            assert_eq!(amount(typed), None, "{typed}");
        }
    }

    #[test]
    fn dates() {
        assert_eq!(date("2027-01-28", DateStyle::Medium), "28.01.2027");
        assert_eq!(date("2027-01-28", DateStyle::Short), "28.01.27");
        assert_eq!(date("2027-03-01", DateStyle::Long), "1. März 2027");
        assert_eq!(
            date("2027-01-28", DateStyle::Full),
            "Donnerstag, 28. Januar 2027"
        );
        // No date is no text, never a made-up day.
        assert_eq!(date("", DateStyle::Medium), "");
        let month = DateOptions {
            format: Some("MMMM yyyy".into()),
            ..Default::default()
        };
        assert_eq!(
            format_date_value(&DE, &json!("2027-01-01"), &month),
            "Januar 2027"
        );
    }

    #[test]
    fn relative_times() {
        assert_eq!(DE.relative_time(-1, RelativeUnit::Day), "gestern");
        assert_eq!(DE.relative_time(-3, RelativeUnit::Day), "vor 3 Tagen");
        assert_eq!(DE.relative_time(1, RelativeUnit::Hour), "in 1 Stunde");
        assert_eq!(DE.relative_time(-5, RelativeUnit::Month), "vor 5 Monaten");
    }

    #[test]
    fn compact_amounts() {
        assert_eq!(DE.compact(12_000.0, None, None), "12.000");
        assert_eq!(DE.compact(1_200_000.0, None, None), "1,2\u{a0}Mio.");
        assert_eq!(
            DE.compact(3_000_000_000.0, Some("EUR"), None),
            "3\u{a0}Mrd.\u{a0}€"
        );
    }
}
