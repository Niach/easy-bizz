//! The SKR04 data, and moving books from one chart to the other.

use accounting::chart::{Chart, TaxDirection};
use rust_decimal::Decimal;

#[test]
fn the_chart_is_consistent_and_cites_its_sources() {
    let chart = Chart::skr04();
    assert_eq!(chart.check(), Vec::<String>::new());
    assert!(chart.sources.iter().any(|s| s.url.contains("datev.de")));
    for a in &chart.accounts {
        assert!(a.source.is_some(), "account {} has no source", a.number);
    }
    for (n, name) in [
        (1460, "Geldtransit"),
        (1600, "Kasse"),
        (1800, "Bank"),
        (3806, "Umsatzsteuer 19 %"),
        (4400, "Erlöse 19 % USt"),
        (5400, "Wareneingang 19 % Vorsteuer"),
        (6815, "Bürobedarf"),
    ] {
        assert_eq!(chart.account(n).map(|a| a.name.as_str()), Some(name));
    }
}

#[test]
fn every_account_has_its_counterpart_and_the_same_tax() {
    let (a, b) = (Chart::skr03(), Chart::skr04());
    assert_eq!(a.accounts.len(), b.accounts.len());
    for old in &a.accounts {
        let n = a.counterpart(old.number, b).unwrap();
        assert_eq!(b.counterpart(n, a), Some(old.number));
        let new = b.account(n).unwrap();
        assert_eq!(old.name, new.name);
        let tax =
            |x: &accounting::chart::Account| x.automatic.clone().map(|t| (t.function, t.rate));
        assert_eq!(tax(old), tax(new), "{n}");
        assert_eq!(a.income.contains(old.number), b.income.contains(n), "{n}");
        assert_eq!(
            a.expenses.contains(old.number),
            b.expenses.contains(n),
            "{n}"
        );
        for direction in [TaxDirection::Input, TaxDirection::Output] {
            for rate in [0, 7, 19].map(Decimal::from) {
                assert_eq!(
                    a.bu_key_for(old.number, direction, rate).ok(),
                    b.bu_key_for(n, direction, rate).ok(),
                    "{n}"
                );
            }
        }
    }
    // The roles follow the same pairs.
    let numbers = |c: &Chart| -> Vec<u32> {
        fn leaves(v: &serde_json::Value, out: &mut Vec<u32>) {
            match v {
                serde_json::Value::Object(o) => o.values().for_each(|v| leaves(v, out)),
                v => out.push(v.as_u64().unwrap() as u32),
            }
        }
        let mut out = Vec::new();
        leaves(&serde_json::to_value(&c.roles).unwrap(), &mut out);
        out
    };
    let moved: Vec<u32> = numbers(a)
        .into_iter()
        .map(|n| a.counterpart(n, b).unwrap())
        .collect();
    assert_eq!(moved, numbers(b));
}
