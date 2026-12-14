//! The ledger: booking, period lock (Festschreibung) and Storno.

mod common;

use accounting::chart::Chart;
use accounting::posting::PostingId;
use accounting::{Ledger, Period, Posting, PostingError, Side};
use chrono::NaiveDate;
use common::doc_id;
use rust_decimal::Decimal;
use uuid::Uuid;

fn date(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

fn posting(n: usize, d: NaiveDate) -> Posting {
    Posting {
        id: PostingId::derive(doc_id("doc"), "test", n),
        date: d,
        amount: Decimal::new(11900, 2),
        side: Side::Soll,
        account: 1000,
        contra_account: 8400,
        bu_key: None,
        document_field_1: "Z1".into(),
        text: "Z-Bon 1".into(),
        source_document: doc_id("doc"),
        reverses: None,
    }
}

fn lock_time() -> chrono::NaiveDateTime {
    date(12, 10).and_hms_opt(9, 0, 0).unwrap()
}

#[test]
fn a_locked_period_refuses_new_postings() {
    let mut ledger = Ledger::new();
    ledger.post(posting(0, date(11, 2))).unwrap();
    ledger.lock(Period::new(2026, 11), lock_time());
    assert!(ledger.is_locked(Period::new(2026, 11)));
    assert_eq!(
        ledger.post(posting(1, date(11, 3))),
        Err(PostingError::Locked(Period::new(2026, 11)))
    );
    // The next period is open.
    ledger.post(posting(2, date(12, 1))).unwrap();
    // Locking again keeps the first time.
    ledger.lock(
        Period::new(2026, 11),
        lock_time() + chrono::Duration::days(1),
    );
    assert_eq!(
        ledger.batch(Period::new(2026, 11)).unwrap().locked_at(),
        Some(lock_time())
    );
}

#[test]
fn corrections_are_storno_postings_in_an_open_period() {
    let mut ledger = Ledger::new();
    let id = ledger.post(posting(0, date(11, 2))).unwrap();
    ledger.lock(Period::new(2026, 11), lock_time());

    // Not into the locked period.
    assert_eq!(
        ledger.reverse(id, date(11, 30)),
        Err(PostingError::Locked(Period::new(2026, 11)))
    );
    // Not before the original.
    assert_eq!(
        ledger.reverse(id, date(11, 1)),
        Err(PostingError::StornoBeforeOriginal)
    );
    let storno = ledger.reverse(id, date(12, 1)).unwrap();
    let s = ledger.get(storno).unwrap();
    assert_eq!(s.reverses, Some(id));
    assert_eq!(
        (s.account, s.contra_account, s.side),
        (1000, 8400, Side::Soll)
    );
    assert_eq!(s.text, "Storno Z-Bon 1");
    assert_eq!(s.source_document, doc_id("doc"));
    // The original is untouched; the balance is back to zero.
    assert_eq!(ledger.get(id).unwrap(), &posting(0, date(11, 2)));
    assert_eq!(ledger.balance(1000, date(12, 31)), Decimal::ZERO);
    assert_eq!(ledger.balance(1000, date(11, 30)), Decimal::new(11900, 2));
    // Only once, and never a Storno of a Storno.
    assert_eq!(
        ledger.reverse(id, date(12, 2)),
        Err(PostingError::AlreadyReversed(id))
    );
    assert_eq!(
        ledger.reverse(storno, date(12, 2)),
        Err(PostingError::ReverseStorno(storno))
    );
}

#[test]
fn every_posting_needs_a_source_document_and_valid_fields() {
    let mut ledger = Ledger::new();
    let mut p = posting(0, date(11, 2));
    p.source_document = Uuid::nil();
    assert_eq!(ledger.post(p), Err(PostingError::NoSourceDocument));

    let mut p = posting(0, date(11, 2));
    p.amount = Decimal::new(-1, 0);
    assert!(matches!(ledger.post(p), Err(PostingError::Amount(_))));

    let mut p = posting(0, date(11, 2));
    p.amount = Decimal::new(1001, 3);
    assert!(matches!(ledger.post(p), Err(PostingError::Amount(_))));

    let mut p = posting(0, date(11, 2));
    p.contra_account = 1000;
    assert_eq!(ledger.post(p), Err(PostingError::SameAccount(1000)));

    let mut p = posting(0, date(11, 2));
    p.document_field_1 = "X".repeat(37);
    assert!(matches!(
        ledger.post(p),
        Err(PostingError::DocumentField1(_))
    ));

    ledger.post(posting(0, date(11, 2))).unwrap();
    assert!(matches!(
        ledger.post(posting(0, date(11, 2))),
        Err(PostingError::Duplicate(_))
    ));
}

#[test]
fn post_all_is_all_or_nothing() {
    let mut ledger = Ledger::new();
    let mut bad = posting(1, date(11, 3));
    bad.source_document = Uuid::nil();
    assert!(ledger.post_all(vec![posting(0, date(11, 2)), bad]).is_err());
    assert_eq!(ledger.postings().count(), 0);
}

#[test]
fn the_ledger_round_trips_through_json_and_keeps_refusing_duplicates() {
    let mut ledger = Ledger::new();
    ledger.post(posting(0, date(11, 2))).unwrap();
    ledger.lock(Period::new(2026, 11), lock_time());
    let json = serde_json::to_string(&ledger).unwrap();
    let mut back: Ledger = serde_json::from_str(&json).unwrap();
    assert_eq!(back, ledger);
    assert!(matches!(
        back.post(posting(0, date(12, 2))),
        Err(PostingError::Duplicate(_))
    ));
    assert!(back.is_locked(Period::new(2026, 11)));
}

#[test]
fn a_month_of_z_bons_books_and_locks() {
    let chart = Chart::skr03();
    let closings: Vec<accounting::CashClosing> = serde_json::from_str(
        &std::fs::read_to_string(common::fixture("z-bons-2026-11.json")).unwrap(),
    )
    .unwrap();
    let mut ledger = Ledger::new();
    for c in &closings {
        let o = accounting::cash::propose(chart, &accounting::PostingRules::default(), c);
        if o.is_proposal() {
            ledger.post_all(o.postings().to_vec()).unwrap();
        }
    }
    let batch = ledger.batch(Period::new(2026, 11)).unwrap();
    assert!(batch.postings().len() > 80);
    // Every non-cash payment left the Kasse; Geldtransit got the card and
    // banked cash.
    assert!(ledger.balance(1360, date(11, 30)) > Decimal::ZERO);
    ledger.lock(Period::new(2026, 11), lock_time());
    assert!(ledger.batch(Period::new(2026, 11)).unwrap().is_locked());
}
