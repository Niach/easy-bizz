//! The SKR03 data: consistent, cited, and the automatic-account rule.

use accounting::chart::{AutomaticFunction, Chart, TaxDirection, TaxMismatch};
use rust_decimal::Decimal;

fn rate(n: i64) -> Decimal {
    Decimal::from(n)
}

#[test]
fn the_chart_is_consistent_and_cites_its_sources() {
    let chart = Chart::skr03();
    assert_eq!(chart.check(), Vec::<String>::new());
    assert!(chart.sources.iter().any(|s| s.url.contains("datev.de")));
    assert!(!chart.unverified.is_empty(), "the gaps are listed");
    assert_eq!(chart.sachkontenlaenge, 4);
    assert_eq!(chart.debitor_range(), 10000..=69999);
    assert_eq!(chart.kreditor_range(), 70000..=99999);
    for a in &chart.accounts {
        assert!(a.source.is_some(), "account {} has no source", a.number);
    }
}

#[test]
fn the_shop_accounts_are_there() {
    let chart = Chart::skr03();
    for (n, name) in [
        (1000, "Kasse"),
        (1200, "Bank"),
        (1360, "Geldtransit"),
        (1571, "Abziehbare Vorsteuer 7 %"),
        (1576, "Abziehbare Vorsteuer 19 %"),
        (1730, "Kreditkartenabrechnung"),
        (1771, "Umsatzsteuer 7 %"),
        (1776, "Umsatzsteuer 19 %"),
        (3300, "Wareneingang 7 % Vorsteuer"),
        (3400, "Wareneingang 19 % Vorsteuer"),
        (8300, "Erlöse 7 % USt"),
        (8400, "Erlöse 19 % USt"),
    ] {
        assert_eq!(chart.account(n).map(|a| a.name.as_str()), Some(name));
    }
    let auto = chart.account(8400).unwrap().automatic.as_ref().unwrap();
    assert_eq!(auto.function, AutomaticFunction::OutputVat);
    assert_eq!(auto.tax_account, Some(1776));
    let auto = chart.account(3400).unwrap().automatic.as_ref().unwrap();
    assert_eq!(auto.function, AutomaticFunction::InputVat);
    assert_eq!(auto.tax_account, Some(1576));
}

#[test]
fn automatic_accounts_take_no_bu_key() {
    let chart = Chart::skr03();
    assert_eq!(
        chart.bu_key_for(8400, TaxDirection::Output, rate(19)),
        Ok(None)
    );
    assert_eq!(
        chart.bu_key_for(8300, TaxDirection::Output, rate(7)),
        Ok(None)
    );
    assert_eq!(
        chart.bu_key_for(3400, TaxDirection::Input, rate(19)),
        Ok(None)
    );
    assert_eq!(
        chart.bu_key_for(3300, TaxDirection::Input, rate(7)),
        Ok(None)
    );
    assert_eq!(
        chart.bu_key_for(8290, TaxDirection::Output, rate(0)),
        Ok(None)
    );
    assert!(matches!(
        chart.bu_key_for(8400, TaxDirection::Output, rate(7)),
        Err(TaxMismatch::AutomaticMismatch { .. })
    ));
    assert!(matches!(
        chart.bu_key_for(3400, TaxDirection::Output, rate(19)),
        Err(TaxMismatch::AutomaticMismatch { .. })
    ));
}

#[test]
fn other_accounts_take_the_key_of_the_rate() {
    let chart = Chart::skr03();
    assert_eq!(
        chart.bu_key_for(4930, TaxDirection::Input, rate(19)),
        Ok(Some(9))
    );
    assert_eq!(
        chart.bu_key_for(4930, TaxDirection::Input, rate(7)),
        Ok(Some(8))
    );
    assert_eq!(
        chart.bu_key_for(8200, TaxDirection::Output, rate(19)),
        Ok(Some(3))
    );
    assert_eq!(
        chart.bu_key_for(8200, TaxDirection::Output, rate(7)),
        Ok(Some(2))
    );
    assert_eq!(
        chart.bu_key_for(3200, TaxDirection::Input, rate(0)),
        Ok(None)
    );
    assert!(matches!(
        chart.bu_key_for(4930, TaxDirection::Input, rate(16)),
        Err(TaxMismatch::NoTaxKey { .. })
    ));
    assert!(matches!(
        chart.bu_key_for(4711, TaxDirection::Input, rate(19)),
        Err(TaxMismatch::UnknownAccount(4711))
    ));
}

#[test]
fn the_tax_keys_post_to_the_vat_accounts() {
    let chart = Chart::skr03();
    let accounts: Vec<_> = [2, 3, 8, 9]
        .into_iter()
        .map(|k| chart.tax_key(k).unwrap().tax_account)
        .collect();
    assert_eq!(accounts, [Some(1771), Some(1776), Some(1571), Some(1576)]);
}
