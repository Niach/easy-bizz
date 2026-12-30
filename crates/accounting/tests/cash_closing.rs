//! Z-Bon proposals over the synthetic month (`fixtures/z-bons-2026-11.json`)
//! and the edge cases of the rules.

mod common;

use accounting::cash::{self, CashClosing, PaymentTotal, PaymentType, VatSales};
use accounting::chart::Chart;
use accounting::{Outcome, PostingRules, ReviewReason, Side};
use chrono::NaiveDate;
use common::{check_golden, doc_id, fixture};
use rust_decimal::Decimal;

fn month() -> Vec<CashClosing> {
    serde_json::from_str(&std::fs::read_to_string(fixture("z-bons-2026-11.json")).unwrap()).unwrap()
}

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn closing(sales: &[(u16, &str)], payments: &[(PaymentType, &str)]) -> CashClosing {
    CashClosing {
        date: NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
        register_id: "KASSE-01".into(),
        z_number: "1".into(),
        sales_by_vat_rate: sales
            .iter()
            .map(|(k, g)| VatSales {
                vat_key: *k,
                gross: dec(g),
            })
            .collect(),
        payments_by_type: payments
            .iter()
            .map(|(t, a)| PaymentTotal {
                payment_type: *t,
                name: None,
                amount: dec(a),
            })
            .collect(),
        other_business_cases: Vec::new(),
        source_document: doc_id("z"),
    }
}

#[test]
fn the_month_matches_its_golden_postings() {
    let chart = Chart::skr03();
    let outcomes: Vec<Outcome> = month()
        .iter()
        .map(|c| cash::propose(chart, &PostingRules::default(), c))
        .collect();
    let reviews: Vec<_> = month()
        .iter()
        .zip(&outcomes)
        .filter(|(_, o)| !o.is_proposal())
        .map(|(c, o)| (c.date.to_string(), o.reasons().to_vec()))
        .collect();
    assert_eq!(
        reviews,
        vec![(
            "2026-11-20".to_owned(),
            vec![ReviewReason::PaymentType {
                payment_type: PaymentType::Guthabenkarte
            }]
        )],
        "only the stored-value card day needs review"
    );
    check_golden("z-bons-2026-11", &outcomes);
}

#[test]
fn sales_go_through_the_kasse_and_cards_out_of_it() {
    let chart = Chart::skr03();
    let c = closing(
        &[(1, "119.00"), (2, "10.70")],
        &[
            (PaymentType::Bar, "29.70"),
            (PaymentType::EcKarte, "60.00"),
            (PaymentType::Kreditkarte, "40.00"),
        ],
    );
    let o = cash::propose(chart, &PostingRules::default(), &c);
    assert!(o.is_proposal(), "{:?}", o.reasons());
    let lines: Vec<_> = o
        .postings()
        .iter()
        .map(|p| {
            (
                p.account,
                p.side,
                p.contra_account,
                p.amount.to_string(),
                p.bu_key,
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            (1000, Side::Soll, 8400, "119.00".into(), None),
            (1000, Side::Soll, 8300, "10.70".into(), None),
            (1360, Side::Soll, 1000, "60.00".into(), None),
            (1730, Side::Soll, 1000, "40.00".into(), None),
        ]
    );
    assert!(o.postings().iter().all(|p| p.document_field_1 == "Z1"));
}

#[test]
fn payment_accounts_can_be_overridden() {
    let chart = Chart::skr03();
    let mut rules = PostingRules::default();
    rules.payments.insert(PaymentType::Kreditkarte, 1360);
    rules
        .payments
        .insert(PaymentType::ElZahlungsdienstleister, 1360);
    let c = closing(
        &[(1, "100.00")],
        &[
            (PaymentType::Kreditkarte, "60.00"),
            (PaymentType::ElZahlungsdienstleister, "40.00"),
        ],
    );
    let o = cash::propose(chart, &rules, &c);
    assert!(o.is_proposal(), "{:?}", o.reasons());
    assert!(o.postings()[1..].iter().all(|p| p.account == 1360));
}

#[test]
fn a_cash_difference_goes_to_review() {
    let chart = Chart::skr03();
    let c = closing(&[(1, "100.00")], &[(PaymentType::Bar, "99.50")]);
    let o = cash::propose(chart, &PostingRules::default(), &c);
    assert_eq!(
        o.reasons(),
        &[ReviewReason::CashDifference {
            sales: dec("100.00"),
            payments: dec("99.50"),
            difference: dec("0.50"),
        }]
    );
}

#[test]
fn average_rates_and_unknown_cases_go_to_review() {
    let chart = Chart::skr03();
    let mut c = closing(&[(3, "50.00")], &[(PaymentType::Bar, "40.00")]);
    c.other_business_cases.push(accounting::BusinessCaseTotal {
        kind: "TrinkgeldAN".into(),
        vat_key: Some(5),
        gross: dec("-10.00"),
    });
    let o = cash::propose(chart, &PostingRules::default(), &c);
    assert_eq!(
        o.reasons(),
        &[
            ReviewReason::CashVatKey { key: 3 },
            ReviewReason::BusinessCase {
                kind: "TrinkgeldAN".into()
            },
        ]
    );
}

#[test]
fn returns_exceeding_sales_flip_the_side() {
    let chart = Chart::skr03();
    let c = closing(&[(1, "-20.00")], &[(PaymentType::Bar, "-20.00")]);
    let o = cash::propose(chart, &PostingRules::default(), &c);
    assert!(o.is_proposal());
    assert_eq!(o.postings()[0].side, Side::Haben);
    assert_eq!(o.postings()[0].amount, dec("20.00"));
}

#[test]
fn the_vat_keys_follow_the_date() {
    let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
    assert_eq!(cash::dsfinvk_vat_rate(1, d(2026, 1, 1)), Some(dec("19")));
    assert_eq!(cash::dsfinvk_vat_rate(1, d(2020, 8, 1)), Some(dec("16")));
    assert_eq!(cash::dsfinvk_vat_rate(2, d(2020, 8, 1)), Some(dec("5")));
    assert_eq!(cash::dsfinvk_vat_rate(11, d(2020, 8, 1)), Some(dec("19")));
    assert_eq!(
        cash::dsfinvk_vat_rate(8, d(2026, 1, 1)),
        Some(Decimal::ZERO)
    );
    assert_eq!(cash::dsfinvk_vat_rate(6, d(2026, 1, 1)), None);
}

#[test]
fn closings_round_trip_dsfinvk_names() {
    let json = serde_json::to_value(closing(&[], &[(PaymentType::EcKarte, "1.00")])).unwrap();
    assert_eq!(json["payments_by_type"][0]["payment_type"], "ECKarte");
}

#[test]
fn an_alphanumeric_z_number_is_kept_and_a_numeric_one_read_as_text() {
    let mut c = closing(&[(1, "11.90")], &[(PaymentType::Bar, "11.90")]);
    c.z_number = "K1-0413".into();
    let o = cash::propose(Chart::skr03(), &PostingRules::default(), &c);
    assert!(o.is_proposal(), "{:?}", o.reasons());
    assert_eq!(o.postings()[0].document_field_1, "ZK1-0413");
    assert_eq!(o.postings()[0].text, "Z-Bon K1-0413 Kasse KASSE-01");

    // DSFinV-K 2.x payloads write Z_NR as a number.
    let mut json = serde_json::to_value(&c).unwrap();
    assert_eq!(json["z_number"], "K1-0413");
    json["z_number"] = 413.into();
    let read: CashClosing = serde_json::from_value(json).unwrap();
    assert_eq!(read.z_number, "413");
}

#[test]
fn the_owner_names_the_accounts_the_chart_does_not_know() {
    let chart = Chart::skr03();
    let mut c = closing(
        &[(1, "119.00"), (6, "20.00")],
        &[
            (PaymentType::Bar, "134.00"),
            (PaymentType::Guthabenkarte, "10.00"),
        ],
    );
    for (kind, vat_key, gross) in [
        ("MehrzweckgutscheinKauf", None, "25.00"),
        ("Pfand", Some(1), "1.19"),
        ("TrinkgeldAN", None, "0.00"),
    ] {
        c.other_business_cases.push(accounting::BusinessCaseTotal {
            kind: kind.into(),
            vat_key,
            gross: dec(gross),
        });
    }
    let asked = cash::propose(chart, &PostingRules::default(), &c);
    assert_eq!(asked.reasons().len(), 5, "{:?}", asked.reasons());

    let mut rules = PostingRules::default();
    rules.sales.insert(6, 8100);
    rules.payments.insert(PaymentType::Guthabenkarte, 1796);
    rules
        .business_cases
        .insert("MehrzweckgutscheinKauf".into(), 1796);
    rules.business_cases.insert("Pfand".into(), 8200);
    let one = cash::propose(chart, &rules, &c);
    assert!(matches!(
        one.reasons(),
        [ReviewReason::CashDifference { .. }]
    ));

    let done = cash::propose_with(chart, &rules, &c, Some(4900));
    assert!(done.is_proposal(), "{:?}", done.reasons());
    let last = done.postings().last().unwrap();
    // 21.19 less in the drawer than sold.
    assert_eq!((last.side, last.amount), (Side::Haben, dec("21.19")));
    // What stays in the Kasse is what the register counted.
    let cash_now: Decimal = done.postings().iter().map(|p| p.effect_on(1000)).sum();
    assert_eq!(cash_now, dec("134.00"));
    // VAT follows the case: 19 % on an account without a rate needs a key.
    let deposit = done.postings().iter().find(|p| p.amount == dec("1.19"));
    assert_eq!(deposit.unwrap().bu_key, Some(3));

    // An account with another VAT rate is refused.
    rules.business_cases.insert("Pfand".into(), 8300);
    let refused = cash::propose_with(chart, &rules, &c, Some(4900));
    assert!(matches!(refused.reasons(), [ReviewReason::Tax(_)]));
}
