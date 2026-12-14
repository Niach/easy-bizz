//! German wording and formats: numbers, dates and the code lists a reader
//! should not have to know.

use einvoice::model::{Date, Decimal};

/// `1.234,50`: the exact value, with at least `decimals` decimals and a true
/// minus sign.
pub(crate) fn number(value: Decimal, decimals: usize) -> String {
    let text = value.normalize().to_string();
    let (sign, text) = match text.strip_prefix('-') {
        Some(rest) => ("−", rest),
        None => ("", text.as_str()),
    };
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let mut out = String::from(sign);
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(digit);
    }
    if !fraction.is_empty() || decimals > 0 {
        out.push(',');
        out.push_str(fraction);
        out.extend(std::iter::repeat_n(
            '0',
            decimals.saturating_sub(fraction.len()),
        ));
    }
    out
}

/// `1.234,50 €`.
pub(crate) fn money(value: Decimal, currency: &str) -> String {
    format!("{}\u{a0}{}", number(value, 2), currency_sign(currency))
}

pub(crate) fn currency_sign(code: &str) -> &str {
    match code {
        "EUR" => "€",
        other => other,
    }
}

/// `19 %`.
pub(crate) fn percent(value: Decimal) -> String {
    format!("{}\u{a0}%", number(value, 0))
}

/// `31.12.2026`.
pub(crate) fn date(value: Date) -> String {
    value.format("%d.%m.%Y").to_string()
}

/// `01.12.2026 – 31.12.2026`, or the half that is given.
pub(crate) fn period(period: &einvoice::model::Period) -> Option<String> {
    match (period.start, period.end) {
        (Some(a), Some(b)) if a == b => Some(date(a)),
        (Some(a), Some(b)) => Some(format!("{} – {}", date(a), date(b))),
        (Some(a), None) => Some(format!("ab {}", date(a))),
        (None, Some(b)) => Some(format!("bis {}", date(b))),
        (None, None) => None,
    }
}

/// The document title for BT-3 (UNTDID 1001). "Gutschrift" is kept for
/// self-billing, as § 14 (4) no. 10 UStG has it.
pub(crate) fn title(type_code: &str) -> &'static str {
    match type_code {
        "326" => "Teilrechnung",
        "381" | "384" | "83" | "396" => "Rechnungskorrektur",
        "386" => "Vorauszahlungsrechnung",
        "389" | "261" => "Gutschrift",
        "875" => "Abschlagsrechnung",
        "876" => "Teilschlussrechnung",
        "877" => "Schlussrechnung",
        _ => "Rechnung",
    }
}

/// A unit of measure (UN/ECE Rec. 20 and 21). Unknown codes stay as they are.
pub(crate) fn unit(code: &str) -> &str {
    match code {
        "C62" | "H87" | "EA" | "PCE" | "NAR" | "XPP" => "Stk.",
        "HUR" => "Std.",
        "MIN" => "Min.",
        "SEC" => "Sek.",
        "DAY" => "Tag(e)",
        "WEE" => "Woche(n)",
        "MON" => "Monat(e)",
        "QAN" => "Quartal(e)",
        "ANN" => "Jahr(e)",
        "LS" => "pauschal",
        "KGM" => "kg",
        "GRM" => "g",
        "MGM" => "mg",
        "TNE" => "t",
        "LTR" => "l",
        "MLT" => "ml",
        "MTQ" => "m³",
        "MTK" => "m²",
        "MTR" => "m",
        "CMT" => "cm",
        "MMT" => "mm",
        "KMT" | "KTM" => "km",
        "KWH" => "kWh",
        "KWT" => "kW",
        "P1" => "%",
        "PR" => "Paar",
        "SET" => "Set",
        "XBX" => "Kiste",
        "XCT" => "Karton",
        "XPK" | "XPA" => "Paket",
        "XPX" => "Palette",
        "XRO" => "Rolle",
        "XBO" => "Flasche",
        "XBG" => "Beutel",
        "XSA" => "Sack",
        other => other,
    }
}

/// The VAT line of a category (UNCL 5305), without amounts.
pub(crate) fn vat_category(code: &str, rate: Option<Decimal>) -> String {
    let rate = rate.map(percent).unwrap_or_default();
    match code {
        "S" => format!("Umsatzsteuer {rate}").trim_end().to_owned(),
        "AE" => "Umsatzsteuer, Steuerschuldnerschaft des Leistungsempfängers".into(),
        "K" => "Umsatzsteuer, steuerfreie innergemeinschaftliche Lieferung".into(),
        "G" => "Umsatzsteuer, steuerfreie Ausfuhrlieferung".into(),
        "E" => "Umsatzsteuer, steuerfrei".into(),
        "O" => "Umsatzsteuer, nicht steuerbar".into(),
        "Z" => format!("Umsatzsteuer {rate}").trim_end().to_owned(),
        "L" => format!("IGIC {rate}").trim_end().to_owned(),
        "M" => format!("IPSI {rate}").trim_end().to_owned(),
        other => format!("Umsatzsteuer {other} {rate}").trim_end().to_owned(),
    }
}

/// The short VAT column entry of a line.
pub(crate) fn vat_short(code: &str, rate: Option<Decimal>) -> String {
    match (code, rate) {
        ("AE" | "K" | "G" | "E", Some(r)) if r.is_zero() => "steuerfrei".into(),
        ("O", _) => "–".into(),
        (_, Some(r)) => percent(r),
        ("AE" | "K" | "G" | "E", None) => "steuerfrei".into(),
        (other, None) => other.into(),
    }
}

/// A payment means (UNTDID 4461).
pub(crate) fn payment_means(code: &str) -> Option<&'static str> {
    Some(match code {
        "10" => "Barzahlung",
        "20" => "Scheck",
        "30" | "31" | "42" => "Überweisung",
        "58" => "SEPA-Überweisung",
        "48" => "Kartenzahlung",
        "49" => "Lastschrift",
        "54" => "Kreditkarte",
        "55" => "Debitkarte",
        "57" => "Laufende Vereinbarung (Dauerauftrag)",
        "59" => "SEPA-Lastschrift",
        "68" => "Online-Zahlungsdienst",
        "97" => "Verrechnung",
        _ => return None,
    })
}

/// Country names for the addresses most German invoices go to; other
/// countries keep their code.
pub(crate) fn country(code: &str) -> &str {
    match code {
        "AT" => "Österreich",
        "AU" => "Australien",
        "BE" => "Belgien",
        "BG" => "Bulgarien",
        "BR" => "Brasilien",
        "CA" => "Kanada",
        "CH" => "Schweiz",
        "CN" => "China",
        "CY" => "Zypern",
        "CZ" => "Tschechien",
        "DE" => "Deutschland",
        "DK" => "Dänemark",
        "EE" => "Estland",
        "ES" => "Spanien",
        "FI" => "Finnland",
        "FR" => "Frankreich",
        "GB" => "Vereinigtes Königreich",
        "GR" => "Griechenland",
        "HR" => "Kroatien",
        "HU" => "Ungarn",
        "IE" => "Irland",
        "IN" => "Indien",
        "IS" => "Island",
        "IT" => "Italien",
        "JP" => "Japan",
        "KR" => "Südkorea",
        "LI" => "Liechtenstein",
        "LT" => "Litauen",
        "LU" => "Luxemburg",
        "LV" => "Lettland",
        "MC" => "Monaco",
        "MT" => "Malta",
        "NL" => "Niederlande",
        "NO" => "Norwegen",
        "PL" => "Polen",
        "PT" => "Portugal",
        "RO" => "Rumänien",
        "RS" => "Serbien",
        "SE" => "Schweden",
        "SI" => "Slowenien",
        "SK" => "Slowakei",
        "TR" => "Türkei",
        "UA" => "Ukraine",
        "US" => "Vereinigte Staaten",
        other => other,
    }
}

/// An IBAN in groups of four, anything else as it is.
pub(crate) fn account(id: &str) -> String {
    let b = id.as_bytes();
    let iban = (15..=34).contains(&b.len())
        && b.iter().all(u8::is_ascii_alphanumeric)
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..4].iter().all(u8::is_ascii_digit);
    if !iban {
        return id.to_owned();
    }
    b.chunks(4)
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join("\u{a0}")
}

/// Payment terms as text. XRechnung writes cash discounts as
/// `#SKONTO#TAGE=14#PROZENT=2.00#BASISBETRAG=100.00#`; those lines become
/// sentences, everything else stays.
pub(crate) fn payment_terms(terms: &str, currency: &str) -> String {
    terms
        .lines()
        .map(|line| discount(line.trim(), currency).unwrap_or_else(|| line.trim().to_owned()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn discount(line: &str, currency: &str) -> Option<String> {
    let mut parts = line.strip_prefix('#')?.strip_suffix('#')?.split('#');
    let kind = parts.next()?;
    let (mut days, mut rate, mut base) = (None, None, None);
    for part in parts {
        let (key, value) = part.split_once('=')?;
        let value: Decimal = value.trim().parse().ok()?;
        match key {
            "TAGE" => days = Some(value),
            "PROZENT" => rate = Some(value),
            "BASISBETRAG" => base = Some(value),
            _ => return None,
        }
    }
    let days = number(days?, 0);
    let days = match days.as_str() {
        "1" => "1 Tag".to_owned(),
        _ => format!("{days} Tagen"),
    };
    let rate = percent(rate?);
    let base = base
        .map(|b| format!(" auf {}", money(b, currency)))
        .unwrap_or_default();
    match kind {
        "SKONTO" => Some(format!(
            "{rate} Skonto{base} bei Zahlung innerhalb von {days}"
        )),
        "VERZUG" => Some(format!("{rate} Verzugszinsen{base} nach {days}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_numbers() {
        let n = |s: &str, d| number(s.parse().unwrap(), d);
        assert_eq!(n("1234567.5", 2), "1.234.567,50");
        assert_eq!(n("-1234.5678", 2), "−1.234,5678");
        assert_eq!(n("100.000", 0), "100");
        assert_eq!(n("999", 2), "999,00");
        assert_eq!(n("-0.00", 2), "0,00");
        assert_eq!(n("0.005", 2), "0,005");
        assert_eq!(money("5".parse().unwrap(), "EUR"), "5,00\u{a0}€");
    }

    #[test]
    fn reads_cash_discounts() {
        assert_eq!(
            payment_terms("#SKONTO#TAGE=14#PROZENT=2.25#\nNetto 30 Tage", "EUR"),
            "2,25\u{a0}% Skonto bei Zahlung innerhalb von 14 Tagen\nNetto 30 Tage"
        );
        assert_eq!(
            payment_terms("#SKONTO#TAGE=1#PROZENT=3.00#BASISBETRAG=1200.00#", "EUR"),
            "3\u{a0}% Skonto auf 1.200,00\u{a0}€ bei Zahlung innerhalb von 1 Tag"
        );
        assert_eq!(payment_terms("#FREI#", "EUR"), "#FREI#");
    }

    #[test]
    fn groups_ibans() {
        assert_eq!(
            account("DE02120300000000202051"),
            "DE02\u{a0}1203\u{a0}0000\u{a0}0000\u{a0}2020\u{a0}51"
        );
        assert_eq!(account("Konto 12"), "Konto 12");
    }
}
