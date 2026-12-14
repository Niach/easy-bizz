//! Golden posting sets for e-invoices of the pack-de fixtures: an incoming
//! (Kreditor) and an outgoing (Debitor) invoice, and an incoming energy bill
//! with two VAT rates and prepayments that goes to review.

mod common;

use accounting::chart::Chart;
use accounting::invoice::{self, Direction};
use accounting::rules::{PostingRules, SupplierAccount, SupplierRule};
use accounting::{Outcome, Party, PersonalAccounts, ReviewReason, Side};
use common::{check_golden, doc_id, pack_de_fixture};
use rust_decimal::Decimal;

const INCOMING: &str = "kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml";
const OUTGOING: &str = "kosit-testsuite/standard/01.05a-INVOICE_ubl.xml";
const ENERGY: &str = "kosit-testsuite/standard/03.01a-INVOICE_uncefact.xml";

fn read(rel: &str) -> einvoice::Invoice {
    let xml = std::fs::read(pack_de_fixture(rel)).unwrap();
    einvoice::read(&xml).unwrap().invoice
}

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

#[test]
fn incoming_invoice_books_on_a_kreditor() {
    let chart = Chart::skr03();
    let inv = read(INCOMING);
    let rules = PostingRules {
        suppliers: vec![SupplierRule {
            supplier: Party::from_seller(&inv.seller).key(),
            account: SupplierAccount::Goods,
        }],
        ..PostingRules::default()
    };
    let mut parties = PersonalAccounts::new(chart.sachkontenlaenge);
    let outcome = invoice::propose(
        chart,
        &rules,
        &mut parties,
        &inv,
        Direction::Incoming,
        doc_id(INCOMING),
    );
    assert!(outcome.is_proposal(), "{:?}", outcome.reasons());
    let [p] = outcome.postings() else {
        panic!("one VAT rate, one posting")
    };
    assert_eq!(p.account, 70000);
    assert_eq!(p.side, Side::Haben);
    assert_eq!(p.contra_account, 3300, "Wareneingang 7 % (AV)");
    assert_eq!(p.bu_key, None, "no BU key on an automatic account");
    assert_eq!(p.amount, dec("336.90"));
    assert_eq!(p.source_document, doc_id(INCOMING));
    check_golden("invoice-incoming-01.01a", &outcome);
}

#[test]
fn outgoing_invoice_books_on_a_debitor() {
    let chart = Chart::skr03();
    let inv = read(OUTGOING);
    let mut parties = PersonalAccounts::new(chart.sachkontenlaenge);
    let outcome = invoice::propose(
        chart,
        &PostingRules::default(),
        &mut parties,
        &inv,
        Direction::Outgoing,
        doc_id(OUTGOING),
    );
    assert!(outcome.is_proposal(), "{:?}", outcome.reasons());
    let [p] = outcome.postings() else {
        panic!("one VAT rate, one posting")
    };
    assert_eq!(p.account, 10000);
    assert_eq!(p.side, Side::Soll);
    assert_eq!(p.contra_account, 8400, "Erlöse 19 % (AM)");
    assert_eq!(p.bu_key, None);
    assert_eq!(p.amount, dec("10555.30"));
    assert_eq!(p.document_field_1, "PRG1502112");
    check_golden("invoice-outgoing-01.05a", &outcome);
}

#[test]
fn unknown_supplier_with_prepayments_goes_to_review_one_line_per_rate() {
    let chart = Chart::skr03();
    let inv = read(ENERGY);
    let mut parties = PersonalAccounts::new(chart.sachkontenlaenge);
    let outcome = invoice::propose(
        chart,
        &PostingRules::default(),
        &mut parties,
        &inv,
        Direction::Incoming,
        doc_id(ENERGY),
    );
    let Outcome::NeedsReview(review) = &outcome else {
        panic!("expected review")
    };
    assert!(matches!(
        review.reasons[0],
        ReviewReason::UnknownSupplier { .. }
    ));
    assert!(
        review
            .reasons
            .iter()
            .any(|r| matches!(r, ReviewReason::Prepaid { .. }))
    );
    let accounts: Vec<_> = review
        .draft
        .iter()
        .map(|p| (p.contra_account, p.amount))
        .collect();
    assert_eq!(
        accounts,
        vec![(3300, dec("115.98")), (3400, dec("688.88"))],
        "one line per VAT rate"
    );
    check_golden("invoice-incoming-03.01a-review", &outcome);
}

#[test]
fn a_rule_account_without_automatic_gets_the_bu_key() {
    let chart = Chart::skr03();
    let inv = read(ENERGY);
    let rules = PostingRules {
        suppliers: vec![SupplierRule {
            supplier: Party::from_seller(&inv.seller).key(),
            account: SupplierAccount::Account(4900),
        }],
        ..PostingRules::default()
    };
    let mut parties = PersonalAccounts::new(chart.sachkontenlaenge);
    let outcome = invoice::propose(
        chart,
        &rules,
        &mut parties,
        &inv,
        Direction::Incoming,
        doc_id(ENERGY),
    );
    let keys: Vec<_> = outcome.postings().iter().map(|p| p.bu_key).collect();
    assert_eq!(keys, vec![Some(8), Some(9)], "Vorsteuer 7 % and 19 %");
}

#[test]
fn credit_note_swaps_the_side_and_same_party_keeps_its_account() {
    let chart = Chart::skr03();
    let mut inv = read(OUTGOING);
    let mut parties = PersonalAccounts::new(chart.sachkontenlaenge);
    let first = invoice::propose(
        chart,
        &PostingRules::default(),
        &mut parties,
        &inv,
        Direction::Outgoing,
        doc_id("a"),
    );
    inv.type_code = "381".into();
    let second = invoice::propose(
        chart,
        &PostingRules::default(),
        &mut parties,
        &inv,
        Direction::Outgoing,
        doc_id("b"),
    );
    let (a, b) = (&first.postings()[0], &second.postings()[0]);
    assert_eq!(a.account, b.account);
    assert_eq!(b.side, Side::Haben);
    let Outcome::Proposal(p) = second else {
        panic!()
    };
    assert_eq!(p.new_personal_account, None, "the account already existed");
}

#[test]
fn foreign_currency_and_reverse_charge_go_to_review() {
    let chart = Chart::skr03();
    let mut inv = read(OUTGOING);
    let mut parties = PersonalAccounts::new(chart.sachkontenlaenge);
    inv.currency_code = "CHF".into();
    let o = invoice::propose(
        chart,
        &PostingRules::default(),
        &mut parties,
        &inv,
        Direction::Outgoing,
        doc_id("chf"),
    );
    assert!(matches!(
        o.reasons(),
        [ReviewReason::ForeignCurrency { .. }]
    ));

    let mut inv = read(OUTGOING);
    inv.vat_breakdown[0].category_code = "AE".into();
    let o = invoice::propose(
        chart,
        &PostingRules::default(),
        &mut parties,
        &inv,
        Direction::Outgoing,
        doc_id("ae"),
    );
    assert!(
        o.reasons()
            .iter()
            .any(|r| matches!(r, ReviewReason::VatCategory { category } if category == "AE"))
    );
}
