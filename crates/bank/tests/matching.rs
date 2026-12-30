//! Which payment belongs to which invoice.

use bank::{Certainty, Match, OpenInvoice, Transaction, Why, suggest};
use chrono::NaiveDate;
use rust_decimal::Decimal;

fn d(text: &str) -> Decimal {
    text.parse().unwrap()
}

fn day(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
}

const PAPER: &str = "DE62210500001234567890";
const GLASS: &str = "DE22200411110123456789";

/// Two suppliers, one of them with a credit note, and a customer.
fn open() -> Vec<OpenInvoice<u32>> {
    let one = |id, amount: &str, number: &str, name: &str, iban: Option<&str>| OpenInvoice {
        id,
        amount: d(amount),
        number: number.into(),
        date: day(1),
        name: name.into(),
        iban: iban.map(Into::into),
    };
    vec![
        one(1, "-214.20", "R-2841", "Nordpapier GmbH", Some(PAPER)),
        one(2, "-100.00", "R-2850", "Nordpapier GmbH", Some(PAPER)),
        one(
            3,
            "-476.00",
            "2026/0931",
            "Glaswerk Alster e.K.",
            Some(GLASS),
        ),
        one(4, "48.79", "GS-184", "Glaswerk Alster e.K.", Some(GLASS)),
        one(5, "938.56", "RE-2026-0004", "Hotel am Park GmbH", None),
        one(6, "119.00", "17", "Café Sonnenschein", None),
    ]
}

fn paid(amount: &str, name: &str, iban: Option<&str>, reference: &str) -> Option<Match<u32>> {
    let payment = Transaction {
        date: day(20),
        amount: d(amount),
        currency: "EUR".into(),
        name: Some(name.into()),
        iban: iban.map(Into::into),
        reference: reference.into(),
        kind: None,
    };
    suggest(&payment, &open())
}

/// Ids, amounts and discounts.
fn parts(m: &Match<u32>) -> Vec<(u32, String, String)> {
    let part = |p: &bank::Part<u32>| (p.id, p.amount.to_string(), p.discount.to_string());
    m.parts.iter().map(part).collect()
}

#[test]
fn number_and_amount_are_certain() {
    let m = paid("938.56", "Hotel am Park", None, "RE 2026-0004").unwrap();
    assert_eq!(parts(&m), [(5, "938.56".into(), "0".into())]);
    assert_eq!(m.certainty, Certainty::Certain);
    assert_eq!(m.why, [Why::Number, Why::Amount, Why::Name]);
    // Somebody else pays: worth a look.
    let m = paid("938.56", "Erika Muster", None, "RE-2026-0004").unwrap();
    assert_eq!(m.certainty, Certainty::Check);
    assert_eq!(m.why, [Why::Number, Why::Amount]);
}

#[test]
fn the_direction_must_fit() {
    assert_eq!(paid("214.20", "Nordpapier", Some(PAPER), "R-2841"), None);
}

#[test]
fn one_payment_for_several_invoices() {
    let m = paid("-314.20", "Nordpapier", Some(PAPER), "R-2841, R-2850").unwrap();
    assert_eq!(m.parts.len(), 2);
    assert_eq!(m.why[..2], [Why::Number, Why::Amount]);
    assert!(m.why.contains(&Why::Together));
    // Without the numbers only the sum says so.
    let m = paid("-314.20", "Nordpapier", Some(PAPER), "Dezember").unwrap();
    assert_eq!(m.parts.len(), 2);
    assert_eq!(m.certainty, Certainty::Check);
}

#[test]
fn a_cash_discount_is_seen() {
    // 2 % of 214.20 are 4.28.
    let m = paid("-209.92", "Nordpapier", Some(PAPER), "R-2841 abzgl. Skonto").unwrap();
    assert_eq!(parts(&m), [(1, "-209.92".into(), "-4.28".into())]);
    assert_eq!(m.certainty, Certainty::Check);
    assert!(m.why.contains(&Why::Discount));
    // On both of them, and without a number.
    let m = paid("-307.92", "Nordpapier", None, "R-2841 R-2850").unwrap();
    assert_eq!(m.parts.len(), 2);
    assert!(paid("-209.92", "Nordpapier", Some(PAPER), "").is_some());
}

#[test]
fn part_of_an_invoice() {
    let m = paid("-150", "Nordpapier", Some(PAPER), "Anzahlung R-2841").unwrap();
    assert_eq!(parts(&m), [(1, "-150".into(), "0".into())]);
    assert!(m.why.contains(&Why::Less) && m.certainty == Certainty::Check);
    let m = paid("-300", "Nordpapier", Some(PAPER), "R-2841").unwrap();
    assert_eq!(parts(&m), [(1, "-214.20".into(), "0".into())]);
    assert!(m.why.contains(&Why::More) && m.certainty == Certainty::Check);
}

#[test]
fn a_credit_note_is_deducted() {
    let m = paid("-427.21", "Glaswerk Alster", Some(GLASS), "2026/0931").unwrap();
    assert_eq!(m.parts.len(), 2);
    assert!(m.why.contains(&Why::CreditNote) && m.certainty == Certainty::Check);
    let m = paid("-427.21", "Glaswerk Alster", Some(GLASS), "").unwrap();
    assert!(m.why.contains(&Why::CreditNote));
    let m = paid("-427.21", "Glaswerk Alster", None, "2026/0931 GS-184").unwrap();
    assert_eq!(m.why[..2], [Why::Number, Why::Amount]);
    // And one that is paid out.
    let m = paid("48.79", "Glaswerk Alster", Some(GLASS), "Gutschrift").unwrap();
    assert_eq!(parts(&m), [(4, "48.79".into(), "0".into())]);
}

#[test]
fn a_short_number_needs_the_partner() {
    let m = paid("119", "Cafe Sonnenschein", None, "Rechnung 17").unwrap();
    assert_eq!(m.certainty, Certainty::Certain);
    let m = paid("119", "Erika Muster", None, "Tisch 17").unwrap();
    assert_eq!((m.certainty, m.why), (Certainty::Check, vec![Why::Amount]));
}

#[test]
fn what_is_not_clear_is_left_to_the_person() {
    assert_eq!(paid("-900", "Vermieter", None, "Miete Dezember"), None);
    assert_eq!(paid("-33", "Nordpapier", Some(PAPER), ""), None);
    // The same amount twice from one partner.
    let mut twice = open();
    twice.push(OpenInvoice {
        id: 7,
        number: "R-2899".into(),
        ..twice[0].clone()
    });
    let payment = Transaction {
        date: day(20),
        amount: d("-214.20"),
        currency: "EUR".into(),
        name: None,
        iban: Some(PAPER.into()),
        reference: String::new(),
        kind: None,
    };
    assert_eq!(suggest(&payment, &twice), None);
    let dollars = Transaction {
        currency: "USD".into(),
        reference: "R-2841".into(),
        ..payment
    };
    assert_eq!(suggest(&dollars, &twice), None);
}
