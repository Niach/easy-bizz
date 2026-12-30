//! What layouts mean, without a PDF: lines put on a page by hand.

use docread::{Area, Business, Document, Kind, Known, Line, Other, Page, Source, Suggestion, Word};

/// `(x, y, text)` with x and y in hundredths of the page; every letter is
/// 0.9 wide, a line 1.2 high.
fn page(lines: &[(f32, f32, &str)]) -> Page {
    let line = |&(x, y, text): &(f32, f32, &str)| {
        let mut at = x;
        let words = text.split(' ').map(|w| {
            let width = 0.9 * w.chars().count() as f32;
            let area = Area {
                x: at / 100.0,
                y: y / 100.0,
                w: width / 100.0,
                h: 0.012,
            };
            at += width + 0.9;
            Word {
                text: w.into(),
                area,
            }
        });
        Line {
            words: words.collect(),
            confidence: 1.0,
        }
    };
    Page {
        aspect: 1.414,
        turn: 0,
        slope: 0.0,
        source: Source::Text,
        lines: lines.iter().map(line).collect(),
        unread: 0,
    }
}

fn known() -> Known {
    Known {
        own: Business {
            name: "Laden am Markt GmbH".into(),
            vat_id: "DE111111125".into(),
            iban: String::new(),
        },
        suppliers: Vec::new(),
    }
}

fn read(lines: &[(f32, f32, &str)]) -> Suggestion {
    let document = Document {
        pages: vec![page(lines)],
    };
    docread::suggest(&document, &known())
}

/// A value with a `?` if it is not certain, `-` if there is none.
macro_rules! said {
    ($s:expr, $($field:ident)+) => {
        [$(match &$s.$field {
            Some(v) => format!("{}{}", v.value, if v.sure { "" } else { "?" }),
            None => "-".into(),
        }),+].join(" | ")
    };
}

#[test]
fn values_under_their_labels() {
    let s = read(&[
        (10., 5., "Laden am Markt GmbH"),
        (10., 20., "Rechnung"),
        (10., 25., "Rechnungs-Nr."),
        (30., 25., "Kunden-Nr."),
        (50., 25., "Datum"),
        (70., 25., "Fällig am"),
        (10., 27., "4711"),
        (30., 27., "99812"),
        (50., 27., "01.12.2026"),
        (70., 27., "15.12.2026"),
        (40., 50., "Netto"),
        (60., 50., "MwSt. 19%"),
        (80., 50., "Brutto"),
        (40., 52., "100,00"),
        (60., 52., "19,00"),
        (80., 52., "119,00"),
    ]);
    assert_eq!(
        said!(s, number date due_date),
        "4711 | 2026-12-01 | 2026-12-15"
    );
    assert_eq!(
        said!(s, net vat gross due),
        "100.00 | 19.00 | 119.00 | 119.00"
    );
    // Our own name is not the supplier's.
    assert_eq!(said!(s, supplier), "-");
}

#[test]
fn rates_in_a_table() {
    let s = read(&[
        (10., 20., "Rechnungsnummer: 2026-88"),
        (10., 50., "USt. %"),
        (30., 50., "Zwischensumme (ohne USt.)"),
        (60., 50., "USt."),
        (10., 52., "19 %"),
        (30., 52., "100,00 €"),
        (60., 52., "19,00 €"),
        (10., 54., "7 %"),
        (30., 54., "50,00 €"),
        (60., 54., "3,50 €"),
        (10., 58., "Gesamtpreis"),
        (60., 58., "172,50 €"),
    ]);
    assert_eq!(said!(s, net vat gross), "150.00 | 22.50 | 172.50");
    assert_eq!(s.rates.len(), 2);
}

#[test]
fn a_total_that_does_not_add_up_is_not_certain() {
    let s = read(&[
        (10., 20., "Rechnung Nr. 5"),
        (50., 50., "Netto"),
        (70., 50., "100,00"),
        (50., 52., "19 % MwSt."),
        (70., 52., "19,00"),
        (50., 54., "Gesamtbetrag"),
        (70., 54., "120,00"),
    ]);
    // Neither net nor VAT is filled in from a sum that is wrong.
    assert_eq!(said!(s, net vat gross), "- | - | 120.00");
    assert!(s.rates.is_empty());
}

#[test]
fn included_vat() {
    let s = read(&[
        (10., 20., "Rechnung 2026/7"),
        (50., 50., "Gesamtbetrag inkl. MwSt."),
        (75., 50., "119,00 €"),
        (50., 52., "Darin enthaltene MwSt. 19 %:"),
        (75., 52., "19,00 €"),
    ]);
    assert_eq!(
        said!(s, number net vat gross),
        "2026/7 | 100.00 | 19.00 | 119.00"
    );
}

#[test]
fn two_numbers_are_a_question() {
    let s = read(&[
        (10., 20., "Rechnungsnummer: A-1"),
        (10., 22., "Rechnungsnummer: A-2"),
    ]);
    assert_eq!(said!(s, number), "A-1?");
}

#[test]
fn another_invoice_is_not_this_one() {
    let s = read(&[
        (10., 20., "Gutschrift"),
        (10., 23., "zur Rechnung RE-7001 vom 01.11.2026"),
        (10., 25., "Belegnummer: GS-3"),
    ]);
    assert_eq!(s.kind, Kind::CreditNote);
    assert!(!s.kind_sure);
    assert_eq!(said!(s, number date), "GS-3 | -");
}

#[test]
fn terms_of_payment() {
    let due = |terms: &str| {
        let s = read(&[
            (10., 20., "Rechnung 77"),
            (10., 22., "Datum: 01.12.2026"),
            (10., 60., terms),
        ]);
        said!(s, due_date)
    };
    assert_eq!(
        due("Zahlbar innerhalb von 14 Tagen ohne Abzug."),
        "2026-12-15?"
    );
    assert_eq!(due("Zahlungsziel: 30 Tage netto"), "2026-12-31?");
    assert_eq!(due("Bitte zahlen Sie bis zum 20.12.2026."), "2026-12-20");
    assert_eq!(
        due("Bei Zahlung bis 08.12.2026 2 % Skonto. Zahlbar bis 31.12.2026."),
        "2026-12-31"
    );
    assert_eq!(due("Zahlbar sofort ohne Abzug."), "2026-12-01?");
    assert_eq!(due("Lieferung innerhalb von 14 Tagen."), "-");
    assert_eq!(due("Vielen Dank für Ihren Einkauf am 02.12.2026."), "-");
}

#[test]
fn a_supplier_is_known_by_its_vat_id() {
    let mut known = known();
    known.suppliers.push(Business {
        name: "Kontor Kaffee KG".into(),
        vat_id: "DE234567894".into(),
        iban: String::new(),
    });
    let lines = page(&[
        (10., 5., "KONTOR"),
        (10., 20., "Rechnung 12"),
        (10., 90., "USt-IdNr.: DE234567894"),
        (50., 90., "Ihre USt-IdNr.: DE111111125"),
    ]);
    let document = Document { pages: vec![lines] };
    let s = docread::suggest(&document, &known);
    assert_eq!(said!(s, supplier vat_id), "Kontor Kaffee KG | DE234567894");
}

#[test]
fn a_misread_check_digit_is_not_certain() {
    let s = read(&[(
        10.,
        90.,
        "USt-IdNr. DE234567895 IBAN DE88 3704 0044 0532 0130 00",
    )]);
    // An account that cannot be right is left out.
    assert_eq!(said!(s, vat_id iban), "DE234567895? | -");
}

#[test]
fn other_currencies_have_no_amounts_in_euro() {
    let s = read(&[
        (10., 20., "Invoice number 88"),
        (50., 50., "Total"),
        (70., 50., "$119.00"),
    ]);
    assert_eq!(s.currency, "USD");
    assert_eq!(said!(s, gross), "-");
}

#[test]
fn an_invoice_that_mentions_other_papers_stays_one() {
    let s = read(&[
        (10., 20., "Rechnung"),
        (10., 23., "Rechnungsnummer: 9"),
        (10., 25., "Lieferschein-Nr. LS-4"),
        (10., 27., "Angebot A-3 vom 01.10.2026"),
        (50., 50., "Rechnungsbetrag"),
        (70., 50., "119,00 €"),
        (
            10.,
            80.,
            "Es gelten unsere Allgemeinen Geschäftsbedingungen.",
        ),
    ]);
    assert_eq!((s.kind, s.kind_sure), (Kind::Invoice, true));
    assert_eq!(said!(s, number date), "9 | -");
}

#[test]
fn a_letter_without_anything_is_no_safe_guess() {
    let s = read(&[
        (10., 20., "Wir ziehen um"),
        (10., 25., "Ab Januar finden Sie uns in der Hafenstraße."),
    ]);
    assert_eq!(s.kind, Kind::Other(Other::Unknown));
    assert!(!Other::Unknown.harmless() && !Other::Reminder.harmless());
    assert!(Other::Terms.harmless());
}
