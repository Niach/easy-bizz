//! Which banks there are.

use fints_client::{BankConfig, all_banks, bank_by_blz};

/// A bank with FinTS access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bank {
    /// `Berliner Sparkasse`.
    pub name: String,
    /// The bank code, eight digits.
    pub code: String,
}

impl From<BankConfig> for Bank {
    fn from(b: BankConfig) -> Self {
        Self {
            name: b.name.as_str().to_owned(),
            code: b.blz.as_str().to_owned(),
        }
    }
}

/// The bank with this code.
#[must_use]
pub fn bank(code: &str) -> Option<Bank> {
    config(code).map(Bank::from)
}

/// PIN and data only go over an encrypted line.
pub(crate) fn config(code: &str) -> Option<BankConfig> {
    bank_by_blz(code).filter(|b| b.url.as_str().starts_with("https://"))
}

/// All of them, by name.
#[must_use]
pub fn all() -> Vec<Bank> {
    let all = all_banks().into_iter();
    let mut all: Vec<Bank> = all
        .filter(|b| b.url.as_str().starts_with("https://"))
        .map(Bank::from)
        .collect();
    all.sort_by_cached_key(|b| (b.name.to_lowercase(), b.code.clone()));
    all
}

/// Up to `most` banks for what was typed: words of the name, or the start of
/// the bank code. Those whose name starts with it come first.
#[must_use]
pub fn search(typed: &str, most: usize) -> Vec<Bank> {
    let typed = typed.trim().to_lowercase();
    if typed.is_empty() {
        return Vec::new();
    }
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    let by_code = digits.bytes().all(|b| b.is_ascii_digit());
    let fits = |b: &BankConfig| {
        let name = b.name.as_str().to_lowercase();
        match by_code {
            true => b.blz.as_str().starts_with(&digits),
            false => typed.split_whitespace().all(|w| name.contains(w)),
        }
    };
    let all = all_banks().into_iter();
    let mut found: Vec<Bank> = all
        .filter(|b| b.url.as_str().starts_with("https://") && fits(b))
        .map(Bank::from)
        .collect();
    found.sort_by_cached_key(|b| {
        let name = b.name.to_lowercase();
        (!name.starts_with(&typed), name, b.code.clone())
    });
    found.truncate(most);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banks_are_found_by_name_and_code() {
        let found = search("berliner spark", 5);
        assert_eq!(found[0].name, "Berliner Sparkasse");
        assert_eq!(search("100 500 00", 5)[0], found[0]);
        assert_eq!(bank("10050000").as_ref(), Some(&found[0]));
        assert_eq!(search("sparkasse", 7).len(), 7);
        assert!(search("  ", 5).is_empty());
        assert!(search("gibt es nicht", 5).is_empty());
        assert_eq!(bank("00000000"), None);
        assert!(all().contains(&found[0]));
    }
}
