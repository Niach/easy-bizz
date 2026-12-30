use std::collections::HashMap;

use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::Transaction;

/// What stays the same when the bank tells of a transaction again: in
/// another file, another format, with other spaces and line breaks.
fn face(t: &Transaction) -> (NaiveDate, Decimal, String, String) {
    let plain = |s: &str| {
        let letters = s.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect::<String>()
    };
    let reference = plain(&t.reference);
    let who = match &t.iban {
        Some(iban) => plain(iban),
        None => plain(t.name.as_deref().unwrap_or("")),
    };
    (t.date, t.amount.normalize(), who, reference)
}

/// Those of `new` that are not among `known`, transactions of one account.
///
/// Statements overlap, and two equal purchases on one day are two
/// transactions: of equal ones there are as many as the statement with the
/// most of them says. `new` is therefore one statement at a time.
#[must_use]
pub fn merge<'a>(
    known: impl IntoIterator<Item = &'a Transaction>,
    new: Vec<Transaction>,
) -> Vec<Transaction> {
    let mut there: HashMap<_, usize> = HashMap::new();
    for t in known {
        *there.entry(face(t)).or_default() += 1;
    }
    new.into_iter()
        .filter(|t| match there.get_mut(&face(t)) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .collect()
}
