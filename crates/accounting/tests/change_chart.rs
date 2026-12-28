//! Moving books from one chart to the other.
#![cfg(feature = "intake")]

use accounting::handoff::Books;
use accounting::rules::{PostingRules, SupplierAccount, SupplierRule};
use accounting::{
    Chart, Party, Period, PersonalAccounts, Posting, PostingError, PostingId, Review, Side,
};
use rust_decimal::Decimal;
use uuid::Uuid;

fn posting(contra_account: u32) -> Posting {
    let source_document = Uuid::from_u128(contra_account.into());
    Posting {
        id: PostingId::derive(source_document, "test", 0),
        date: "2027-01-04".parse().unwrap(),
        amount: Decimal::from(119),
        side: Side::Haben,
        account: 70000,
        contra_account,
        bu_key: Some(9),
        document_field_1: "R-1".into(),
        text: "Papier".into(),
        source_document,
        reverses: None,
    }
}

#[test]
fn books_move_to_another_chart_until_a_month_is_locked() {
    let old = Chart::skr03();
    let party = Party {
        name: "Papier Groß".into(),
        ..Party::default()
    };
    let rules = PostingRules {
        suppliers: vec![SupplierRule {
            supplier: party.key(),
            account: SupplierAccount::Account(4930),
        }],
        small_business_revenue: Some(8192),
        ..PostingRules::default()
    };
    let mut books = Books::new(old, rules, PersonalAccounts::new(4));
    // 1000 → 1600 and 1600 → 3300: each number moves once.
    for n in [1000, 1600, 4930] {
        books.ledger.post(posting(n)).unwrap();
    }
    let draft = posting(3400);
    books.reviews.insert(
        draft.source_document,
        Review {
            source_document: draft.source_document,
            reasons: Vec::new(),
            draft: vec![draft.clone()],
            new_personal_account: None,
        },
    );
    let before = books.snapshot();
    books.change_chart(Chart::skr04()).unwrap();
    let contra: Vec<u32> = books.ledger.postings().map(|p| p.contra_account).collect();
    assert_eq!(contra, [1600, 3300, 6815]);
    assert!(books.ledger.postings().all(|p| p.account == 70000));
    assert_eq!(
        books.reviews[&draft.source_document].draft[0].contra_account,
        5400
    );
    assert_eq!(
        books.rules.suppliers[0].account,
        SupplierAccount::Account(6815)
    );
    assert_eq!(books.rules.small_business_revenue, Some(4184));
    // And back, as if nothing had happened.
    books.change_chart(old).unwrap();
    assert_eq!(books.snapshot(), before);

    let january = Period::new(2027, 1);
    books
        .ledger
        .lock(january, "2027-02-01T08:00:00".parse().unwrap());
    let before = books.snapshot();
    assert_eq!(
        books.change_chart(Chart::skr04()),
        Err(PostingError::Locked(january))
    );
    assert_eq!(books.snapshot(), before);
    assert_eq!(books.chart.chart, old.chart);
    books.change_chart(old).unwrap();
}
