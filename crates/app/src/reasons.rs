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

/// What intake says about a file that is there twice.
pub(crate) const DUPLICATE: &str = "the same file is already in the vault";

/// The same invoice in another file, such as once as XML and once as PDF.
pub(crate) fn same_number(seller: &str, number: &str) -> String {
    format!(
        "Von {seller} gibt es schon eine Rechnung mit der Nummer {number}. Bitte nicht doppelt buchen."
    )
}

/// Why a document waits that accounting has not seen: our stages say it in
/// German, intake itself in English.
pub(crate) fn inbox(reason: &str) -> Reason {
    let text = match reason {
        DUPLICATE => {
            "Diese Rechnung ist schon vorhanden. Bitte nicht noch einmal buchen, sondern beiseitelegen."
        }
        "owner unsure" | "which business?" | "which person?" => {
            "Es ist nicht klar, zu wem die Rechnung gehört."
        }
        german => {
            return Reason {
                text: german.into(),
                short: short(german).into(),
                original: None,
            };
        }
    };
    Reason {
        text: text.into(),
        short: short(text).into(),
        original: Some(reason.into()),
    }
}

/// What our stages say, in a few words.
fn short(text: &str) -> &'static str {
    const SAID: &[(&str, &str)] = &[
        ("schon vorhanden", "Möglicherweise doppelt"),
        ("gibt es schon eine Rechnung", "Möglicherweise doppelt"),
        ("Empfänger", "Empfänger prüfen"),
        ("zu wem die Rechnung gehört", "Empfänger prüfen"),
        ("Ihre Firma", "Empfänger prüfen"),
        ("normale PDF", "Keine E-Rechnung"),
        ("Formatfehler", "Formatfehler"),
        ("gegen die Regeln", "Angaben prüfen"),
    ];
    let known = SAID.iter().find(|(part, _)| text.contains(part));
    known.map_or("Bitte prüfen", |(_, short)| short)
}

/// Accounting's reasons in a few words.
fn short_reason(r: &R) -> &'static str {
    match r {
        R::ForeignCurrency { .. } => "Fremdwährung",
        R::InvoiceType { .. } => "Besondere Rechnungsart",
        R::UnknownSupplier { .. } => "Neuer Lieferant",
        R::VatCategory { .. } => "Besondere Umsatzsteuer",
        R::TaxFree { .. } => "Steuerfreie Beträge",
        R::NoVatBreakdown | R::VatRate { .. } | R::TaxRounding { .. } | R::Tax(_) => {
            "Umsatzsteuer prüfen"
        }
        R::Totals { .. } | R::Precision { .. } => "Beträge prüfen",
        R::Prepaid { .. } => "Anzahlung verrechnen",
        R::DocumentNumber { .. } => "Lange Rechnungsnummer",
        R::CashDifference { .. }
        | R::CashVatKey { .. }
        | R::PaymentType { .. }
        | R::BusinessCase { .. }
        | R::EmptyClosing => "Kassenabschluss prüfen",
        R::Refused { message } if message.contains("locked") => "Monat abgeschlossen",
        R::Unreadable { .. } => "Beträge fehlen",
        R::PersonalAccounts | R::Refused { .. } => "Von Hand buchen",
    }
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
        short: short_reason(r).into(),
        original: Some(r.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_has_a_short_form() {
        let short = |reason: &str| inbox(reason).short;
        assert_eq!(short(DUPLICATE), "Möglicherweise doppelt");
        assert_eq!(short(&same_number("A", "1")), "Möglicherweise doppelt");
        assert_eq!(short("owner unsure"), "Empfänger prüfen");
        assert_eq!(
            short("Das ist eine normale PDF ohne E-Rechnung."),
            "Keine E-Rechnung"
        );
        assert_eq!(short("Etwas Neues."), "Bitte prüfen");
    }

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
