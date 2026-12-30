//! Values as documents write them: dates, amounts, IBANs, VAT IDs.

use chrono::NaiveDate;
use rust_decimal::Decimal;

/// Letters and digits only, in lower case: `Rechnungs-Nr.:` is
/// `rechnungsnr`.
pub(crate) fn key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn trim(word: &str) -> &str {
    word.trim_matches(|c: char| ",;:()[]".contains(c))
        .trim_end_matches('.')
}

/// Two decimals after a comma or a point, thousands with the other one:
/// `1.234,56`, `€1,250.00`, `−41,00`, `41,00-`.
pub(crate) fn amount(word: &str) -> Option<Decimal> {
    let word = trim(word);
    let bare: String = word
        .replace("EUR", "")
        .chars()
        .filter(|c| !"€$£*'\u{a0}".contains(*c))
        .collect();
    let minus = |c: char| "-−–".contains(c);
    let negative = bare.starts_with(minus) || bare.ends_with(minus);
    let digits = bare.trim_matches(|c: char| minus(c) || c == '+');
    let (whole, cents) = digits.rsplit_once([',', '.'])?;
    let mark = digits.as_bytes()[whole.len()];
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if cents.len() != 2 || !number(cents) {
        return None;
    }
    let thousands = if mark == b',' { '.' } else { ',' };
    let mut groups = whole.split(thousands);
    let first = groups.next().filter(|g| number(g) && g.len() <= 9)?;
    let mut joined = first.to_string();
    for group in groups {
        if first.len() > 3 || group.len() != 3 || !number(group) {
            return None;
        }
        joined.push_str(group);
    }
    let value: Decimal = format!("{joined}.{cents}").parse().ok()?;
    Some(if negative { -value } else { value })
}

/// `19 %`, `19,00%`: the rate and how many words it takes.
pub(crate) fn percent(words: &[&str]) -> Option<(Decimal, usize)> {
    let first = words.first()?.trim_start_matches('(');
    let (number, taken) = match first.split_once('%') {
        Some((number, _)) => (number, 1),
        None if words.get(1).is_some_and(|w| w.starts_with('%')) => (first, 2),
        None => return None,
    };
    let rate: Decimal = number.replace(',', ".").parse().ok()?;
    (rate >= Decimal::ZERO && rate <= Decimal::ONE_HUNDRED).then_some((rate.normalize(), taken))
}

fn month(word: &str) -> Option<u32> {
    let k = key(word);
    let names = [
        ["jan", "januar", "january"],
        ["feb", "februar", "february"],
        ["mär", "märz", "march"],
        ["apr", "april", "april"],
        ["mai", "mai", "may"],
        ["jun", "juni", "june"],
        ["jul", "juli", "july"],
        ["aug", "august", "august"],
        ["sep", "september", "sept"],
        ["okt", "oktober", "october"],
        ["nov", "november", "november"],
        ["dez", "dezember", "december"],
    ];
    let more = |k: &str| match k {
        "mar" | "mrz" | "maerz" => Some(3),
        "oct" => Some(10),
        "dec" => Some(12),
        _ => None,
    };
    let found = names.iter().position(|n| n.contains(&k.as_str()));
    found.map(|i| i as u32 + 1).or_else(|| more(&k))
}

fn year(text: &str) -> Option<i32> {
    let y: i32 = text.parse().ok()?;
    match text.len() {
        2 => Some(2000 + y),
        4 if (2000..2100).contains(&y) => Some(y),
        _ => None,
    }
}

/// A date at the start of `words`: the date, how many words it takes, and
/// whether day and month are certain.
pub(crate) fn date(words: &[&str]) -> Option<(NaiveDate, usize, bool)> {
    let first = trim(words.first()?);
    // `28.12.2026`, `28. 12. 2026`
    let mut joined = String::new();
    for (i, word) in words.iter().take(3).enumerate() {
        joined.push_str(trim_keep_point(word));
        if let Some(date) = numbers(joined.trim_end_matches('.')) {
            return Some((date.0, i + 1, date.1));
        }
        if !joined.ends_with('.') {
            break;
        }
    }
    let word = |i: usize| words.get(i).map(|w| trim(w));
    let day = |text: &str| -> Option<u32> {
        let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        (digits.len() <= 2).then(|| digits.parse().ok())?
    };
    // `19. Dezember 2026`, `December 19, 2026`
    let (d, m) = match (day(first), month(first)) {
        (Some(d), _) => (d, month(word(1)?)?),
        (None, Some(m)) => (day(word(1)?)?, m),
        _ => return None,
    };
    let date = NaiveDate::from_ymd_opt(year(word(2)?)?, m, d)?;
    Some((date, 3, true))
}

/// A date as a person types it: `28.12.2026`, `28.12.26`, `2026-12-28`.
#[must_use]
pub fn parse_date(text: &str) -> Option<NaiveDate> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let (day, taken, _) = date(&words)?;
    (taken == words.len()).then_some(day)
}

fn trim_keep_point(word: &str) -> &str {
    word.trim_matches(|c: char| ",;:()[]".contains(c))
}

fn numbers(text: &str) -> Option<(NaiveDate, bool)> {
    let split = |mark: char| -> Option<[&str; 3]> {
        let parts: Vec<&str> = text.split(mark).collect();
        parts.try_into().ok()
    };
    let digits = |s: &str| (!s.is_empty() && s.len() <= 4).then(|| s.parse::<u32>().ok())?;
    if let Some([y, m, d]) = split('-')
        && y.len() == 4
    {
        let date = NaiveDate::from_ymd_opt(year(y)?, digits(m)?, digits(d)?)?;
        return Some((date, true));
    }
    for mark in ['.', '/', '-'] {
        if let Some([d, m, y]) = split(mark) {
            if d.len() > 2 || m.len() > 2 {
                return None;
            }
            let (d, m, y) = (digits(d)?, digits(m)?, year(y)?);
            // Americans put the month first.
            let either = mark == '/' && d <= 12 && m <= 12 && d != m;
            let date = NaiveDate::from_ymd_opt(y, m, d)
                .or_else(|| NaiveDate::from_ymd_opt(y, d, m).filter(|_| mark == '/'))?;
            return Some((date, !either));
        }
    }
    None
}

/// How long an IBAN of this country is.
fn iban_length(country: &str) -> Option<usize> {
    Some(match country {
        "NO" => 15,
        "BE" => 16,
        "DK" | "FI" | "NL" => 18,
        "SI" => 19,
        "AT" | "EE" | "LT" | "LU" => 20,
        "CH" | "HR" | "LI" | "LV" => 21,
        "BG" | "DE" | "GB" | "IE" => 22,
        "CZ" | "ES" | "PT" | "RO" | "SE" | "SK" => 24,
        "FR" | "GR" | "IT" => 27,
        "CY" | "HU" | "PL" => 28,
        "MT" => 31,
        _ => return None,
    })
}

/// Whether the check digits of an IBAN fit; without spaces.
#[must_use]
pub fn iban_is_valid(iban: &str) -> bool {
    if iban.len() < 5
        || !iban.is_ascii()
        || iban_length(&iban[..2]) != Some(iban.len())
        || !iban[2..4].bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let rest = iban[4..].bytes().chain(iban[..4].bytes());
    rest.map(|b| match b {
        b'0'..=b'9' => Some(u32::from(b - b'0')),
        b'A'..=b'Z' => Some(u32::from(b - b'A') + 10),
        _ => None,
    })
    .try_fold(0u32, |sum, n| {
        let n = n?;
        Some((sum * if n > 9 { 100 } else { 10 } + n) % 97)
    }) == Some(1)
}

/// An IBAN at the start of `words`, without spaces, and how many words it
/// takes. Only one whose check digits fit.
pub(crate) fn iban(words: &[&str]) -> Option<(String, usize)> {
    let mut joined = String::new();
    for (i, word) in words.iter().take(9).enumerate() {
        let word = trim(word);
        if !word.is_ascii() || !word.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        joined.push_str(&word.to_ascii_uppercase());
        if joined.len() > 34 || !joined.as_bytes()[0].is_ascii_alphabetic() {
            return None;
        }
        if iban_is_valid(&joined) {
            return Some((joined, i + 1));
        }
    }
    None
}

const VAT_COUNTRIES: [&str; 29] = [
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "EL", "ES", "FI", "FR", "GB", "HR", "HU", "IE",
    "IT", "LT", "LU", "LV", "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK", "XI",
];

/// Whether a German VAT ID's check digit fits (ISO 7064, MOD 11,10).
fn german_vat_id_is_valid(id: &str) -> bool {
    let digits: Vec<u32> = id[2..].chars().filter_map(|c| c.to_digit(10)).collect();
    if digits.len() != 9 || id.len() != 11 {
        return false;
    }
    let product = digits[..8].iter().fold(10, |product, digit| {
        let sum = match (digit + product) % 10 {
            0 => 10,
            sum => sum,
        };
        (2 * sum) % 11
    });
    (11 - product) % 10 == digits[8]
}

/// A VAT ID at the start of `words`: without spaces, how many words it takes
/// and whether it is certain. Only German ones can be checked.
pub(crate) fn vat_id(words: &[&str]) -> Option<(String, usize, bool)> {
    let mut joined = String::new();
    let mut found = None;
    for (i, word) in words.iter().take(6).enumerate() {
        let word = trim(word).replace(['.', '-'], "");
        // `ATU12345678 IBAN`: the next word is another one.
        let digit = word.bytes().any(|b| b.is_ascii_digit());
        if word.is_empty() || !word.is_ascii() || (i > 0 && !digit) {
            break;
        }
        joined.push_str(&word.to_ascii_uppercase());
        let country = joined.get(..2)?;
        if !VAT_COUNTRIES.contains(&country)
            || joined.len() > 14
            || !joined.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            break;
        }
        if country == "DE" {
            if joined.len() == 11 && joined[2..].bytes().all(|b| b.is_ascii_digit()) {
                let valid = german_vat_id_is_valid(&joined);
                return Some((joined, i + 1, valid));
            }
        } else if joined.len() >= 10 && joined[2..].bytes().filter(u8::is_ascii_digit).count() >= 6
        {
            found = Some((joined.clone(), i + 1, true));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_in_german_and_english() {
        let is = |text: &str, value: &str| {
            assert_eq!(amount(text), Some(value.parse().unwrap()), "{text}");
        };
        is("1.234,56", "1234.56");
        is("1,234.56", "1234.56");
        is("€1,250.00", "1250.00");
        is("214,20€", "214.20");
        is("−41,00", "-41.00");
        is("41,00-", "-41.00");
        is("1234.50", "1234.50");
        is("0,00", "0");
        for no in [
            "28.12.2026",
            "1.23,45",
            "12",
            "10.12",
            "1,5",
            "R-28,41",
            "1234.567,00",
        ] {
            // `10.12` could be one: a day is told by its place, not its look.
            assert!(amount(no).is_none() || no == "10.12", "{no}");
        }
    }

    #[test]
    fn dates_in_all_spellings() {
        let day = |text: &str| {
            let words: Vec<&str> = text.split(' ').collect();
            date(&words).map(|(d, n, sure)| (d.to_string(), n, sure))
        };
        let is = |text, date: &str, n, sure| {
            assert_eq!(day(text), Some((date.to_string(), n, sure)), "{text}");
        };
        is("28.12.2026", "2026-12-28", 1, true);
        is("28.12.26", "2026-12-28", 1, true);
        is("28. 12. 2026", "2026-12-28", 3, true);
        is("2026-12-28", "2026-12-28", 1, true);
        is("19. Dezember 2026", "2026-12-19", 3, true);
        is("3 December 2026", "2026-12-03", 3, true);
        is("December 3, 2026", "2026-12-03", 3, true);
        is("1. Mär. 2027", "2027-03-01", 3, true);
        is("03/12/2026", "2026-12-03", 1, false);
        is("12/28/2026", "2026-12-28", 1, true);
        for no in [
            "31.02.2026",
            "1.234,56",
            "2026",
            "12.2026",
            "0471/12345",
            "10 Tage 2026",
        ] {
            assert_eq!(day(no), None, "{no}");
        }
    }

    #[test]
    fn only_an_iban_with_fitting_check_digits() {
        let words = |t: &'static str| t.split(' ').collect::<Vec<_>>();
        let (iban, n) = super::iban(&words("DE89 3704 0044 0532 0130 00 BIC")).unwrap();
        assert_eq!((iban.as_str(), n), ("DE89370400440532013000", 6));
        assert_eq!(super::iban(&words("DE88 3704 0044 0532 0130 00")), None);
        assert_eq!(super::iban(&words("Musterbank")), None);
    }

    #[test]
    fn a_german_vat_id_is_checked() {
        assert_eq!(
            vat_id(&["DE123456788"]),
            Some(("DE123456788".into(), 1, true))
        );
        assert_eq!(
            vat_id(&["DE", "123", "456", "789"]),
            Some(("DE123456789".into(), 4, false))
        );
        assert_eq!(
            vat_id(&["ATU12345678", "IBAN"]),
            Some(("ATU12345678".into(), 1, true))
        );
        assert_eq!(vat_id(&["DE89370400440532013000"]), None);
        assert_eq!(vat_id(&["Der"]), None);
    }
}
