//! Accounting's review reasons in German.

use accounting::ReviewReason as R;
use rust_decimal::Decimal;

use crate::view::Reason;

/// An amount as Germans write it, for use inside sentences.
pub(crate) fn amount(a: Decimal) -> String {
    let s = format!("{:.2}", a.abs());
    let (int, frac) = s.split_once('.').unwrap_or((&s, "00"));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    let sign = if a.is_sign_negative() && !a.is_zero() {
        "-"
    } else {
        ""
    };
    format!("{sign}{out},{frac}")
}

pub(crate) fn german(r: &R) -> Reason {
    let text = match r {
        R::ForeignCurrency { currency } => {
            format!("Die Rechnung ist in {currency}, nicht in Euro. Bitte von Hand buchen.")
        }
        R::InvoiceType { .. } => {
            "Diese Rechnungsart wird nicht automatisch gebucht. Bitte von Hand buchen.".into()
        }
        R::NoVatBreakdown => "Auf der Rechnung fehlt die Aufstellung der Umsatzsteuer.".into(),
        R::UnknownSupplier { name, .. } => format!(
            "{name} ist ein neuer Lieferant. Bitte bestätigen, auf welches Konto gebucht wird."
        ),
        R::VatCategory { .. } => {
            "Die Rechnung hat eine besondere Umsatzsteuerart (z. B. Umkehr der Steuerschuld). Bitte das Konto prüfen.".into()
        }
        R::VatRate { rate } => format!(
            "Für den Steuersatz {} % gibt es kein Konto.",
            rate.normalize().to_string().replace('.', ",")
        ),
        R::TaxFree { .. } => {
            "Die Rechnung enthält steuerfreie Beträge. Bitte das Konto prüfen.".into()
        }
        R::TaxRounding { invoice, computed, .. } => format!(
            "Die Umsatzsteuer auf der Rechnung ({} €) weicht von der berechneten ({} €) ab.",
            amount(*invoice),
            amount(*computed)
        ),
        R::Totals { breakdown, total } => format!(
            "Die Beträge nach Steuersätzen ergeben {} €, die Rechnung lautet auf {} €.",
            amount(*breakdown),
            amount(*total)
        ),
        R::Prepaid { amount: a } => format!(
            "Es wurden schon {} € angezahlt. Bitte mit der Anzahlung verrechnen.",
            amount(*a)
        ),
        R::Precision { .. } => "Ein Betrag hat mehr als zwei Nachkommastellen.".into(),
        R::DocumentNumber { .. } => {
            "Die Rechnungsnummer ist für DATEV zu lang und wird gekürzt.".into()
        }
        R::Tax(_) => "Konto und Steuersatz passen nicht zusammen.".into(),
        R::PersonalAccounts => "Es ist keine Kunden- oder Lieferantennummer mehr frei.".into(),
        R::CashDifference { difference, .. } => format!(
            "Umsätze und Zahlungen der Kasse weichen um {} € voneinander ab.",
            amount(*difference)
        ),
        R::CashVatKey { .. } | R::PaymentType { .. } | R::BusinessCase { .. } => {
            "Der Kassenabschluss enthält einen Vorgang, der von Hand gebucht werden muss.".into()
        }
        R::EmptyClosing => "Der Kassenabschluss enthält keine Umsätze.".into(),
        R::Refused { message } if !message.contains("locked") => {
            "Die Buchung ist unvollständig. Bitte von Hand buchen.".into()
        }
        R::Refused { .. } => {
            "Der Monat ist schon abgeschlossen. Bitte mit einem Datum im offenen Monat buchen."
                .into()
        }
        R::Unreadable { .. } => {
            "Die Datei enthält keine lesbaren Rechnungsdaten. Bitte von Hand buchen.".into()
        }
    };
    Reason {
        text,
        original: Some(r.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_amounts() {
        for (a, s) in [
            ("1234567.5", "1.234.567,50"),
            ("-0.5", "-0,50"),
            ("999", "999,00"),
            ("1000", "1.000,00"),
        ] {
            assert_eq!(amount(a.parse().unwrap()), s);
        }
    }
}
