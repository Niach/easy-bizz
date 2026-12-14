//! The monthly close checklist over the synthetic month.

mod common;

use accounting::cash;
use accounting::chart::Chart;
use accounting::close::{
    self, BankItem, CloseInputs, ClosingRef, DocumentRef, MissingCashDay, OpeningDays, ZGap,
};
use accounting::{CashClosing, Period, Posting, PostingRules};
use chrono::NaiveDate;
use common::{doc_id, fixture};
use rust_decimal::Decimal;

fn date(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
}

fn month() -> Vec<CashClosing> {
    serde_json::from_str(&std::fs::read_to_string(fixture("z-bons-2026-11.json")).unwrap()).unwrap()
}

#[test]
fn the_month_shows_what_is_missing() {
    let chart = Chart::skr03();
    let closings = month();
    // Book every sure proposal; the review day stays unbooked.
    let postings: Vec<Posting> = closings
        .iter()
        .map(|c| cash::propose(chart, &PostingRules::default(), c))
        .filter(|o| o.is_proposal())
        .flat_map(|o| o.postings().to_vec())
        .collect();
    let mut documents: Vec<DocumentRef> = closings
        .iter()
        .map(|c| DocumentRef {
            id: c.source_document,
            date: c.date,
            label: format!("Z-Bon {}", c.z_number),
        })
        .collect();
    documents.push(DocumentRef {
        id: doc_id("invoice-without-posting"),
        date: date(5),
        label: "Rechnung 4711".into(),
    });
    documents.push(DocumentRef {
        id: doc_id("next-month"),
        date: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        label: "Rechnung 4712".into(),
    });
    let refs: Vec<ClosingRef> = closings.iter().map(ClosingRef::from).collect();
    let bank = vec![
        BankItem {
            id: "stmt-11/1".into(),
            date: date(3),
            amount: Decimal::new(41881, 2),
            purpose: "girocard Gutschrift".into(),
            explained_by: Some(closings[0].source_document),
        },
        BankItem {
            id: "stmt-11/2".into(),
            date: date(9),
            amount: Decimal::new(-8999, 2),
            purpose: "Lastschrift unbekannt".into(),
            explained_by: None,
        },
    ];
    let opening = OpeningDays::mon_to_sat();
    let registers = vec!["KASSE-01".to_owned()];
    let list = close::checklist(CloseInputs {
        period: Period::new(2026, 11),
        documents: &documents,
        postings: &postings,
        opening_days: &opening,
        registers: &registers,
        closings: &refs,
        bank_items: &bank,
    });
    let unbooked: Vec<_> = list
        .unbooked_documents
        .iter()
        .map(|d| d.label.as_str())
        .collect();
    assert_eq!(unbooked, ["Z-Bon 428", "Rechnung 4711"]);
    assert_eq!(
        list.missing_cash_days,
        vec![MissingCashDay {
            register_id: "KASSE-01".into(),
            date: date(14),
        }]
    );
    assert!(list.z_number_gaps.is_empty());
    assert_eq!(list.unexplained_bank_items.len(), 1);
    assert_eq!(list.unexplained_bank_items[0].id, "stmt-11/2");
    assert!(!list.is_complete());
}

#[test]
fn closed_days_and_extra_open_days_count() {
    let mut opening = OpeningDays::mon_to_sat();
    opening.closed.insert(date(14));
    opening.extra_open.insert(date(29)); // a Sunday
    let refs: Vec<ClosingRef> = month().iter().map(ClosingRef::from).collect();
    let missing = close::missing_cash_days(
        Period::new(2026, 11),
        &opening,
        &["KASSE-01".to_owned()],
        &refs,
    );
    assert_eq!(
        missing.iter().map(|m| m.date).collect::<Vec<_>>(),
        [date(29)]
    );
}

#[test]
fn z_number_gaps_are_found_per_register() {
    let r = |reg: &str, z: u64| ClosingRef {
        register_id: reg.into(),
        date: date(2),
        z_number: z.to_string(),
    };
    let gaps = close::z_number_gaps(&[r("A", 1), r("A", 2), r("A", 5), r("B", 7), r("B", 8)]);
    assert_eq!(
        gaps,
        vec![ZGap {
            register_id: "A".into(),
            after: 2,
            next: 5
        }]
    );
}

#[test]
fn an_empty_month_is_complete() {
    let list = close::checklist(CloseInputs {
        period: Period::new(2026, 11),
        documents: &[],
        postings: &[],
        opening_days: &OpeningDays::default(),
        registers: &[],
        closings: &[],
        bank_items: &[],
    });
    assert!(list.is_complete());
}

#[test]
fn alphanumeric_z_numbers_have_no_gaps_to_check() {
    let r = |z: &str| ClosingRef {
        register_id: "A".into(),
        date: date(2),
        z_number: z.into(),
    };
    assert!(close::z_number_gaps(&[r("K1-0001"), r("K1-0009"), r("3")]).is_empty());
}
