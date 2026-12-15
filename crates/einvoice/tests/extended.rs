//! The terms of ZUGFeRD EXTENDED: that they mean what the model says, and
//! what becomes of them in UBL. `coverage.rs` checks that none is lost.

use einvoice::extended::{PartyRole, Quantity};
use einvoice::model::{Date, Decimal};
use einvoice::{Format, Invoice};

fn fixture(path: &str) -> Invoice {
    let path = format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"));
    let invoice = einvoice::read(&std::fs::read(path).unwrap())
        .unwrap()
        .invoice;
    assert!(invoice.has_extension_terms());
    invoice
}

fn sample(name: &str) -> Invoice {
    fixture(&format!("easy-bizz/zugferd/extended/{name}.xml"))
}

fn written(invoice: &Invoice, format: Format) -> Invoice {
    einvoice::read(einvoice::write(invoice, format).as_bytes())
        .unwrap()
        .invoice
}

fn dec(text: &str) -> Decimal {
    text.parse().unwrap()
}

fn day(text: &str) -> Date {
    text.parse().unwrap()
}

#[test]
fn the_discount_date_is_not_the_due_date() {
    let invoice = sample("cash-discount");
    assert_eq!(invoice.due_date, Some(day("2026-12-16")));
    let [early, full] = &invoice.extended.payment_terms[..] else {
        panic!("two payment terms");
    };
    assert_eq!(early.due_date, Some(day("2026-11-26")));
    let discount = early.discount.as_ref().unwrap();
    assert_eq!(discount.base_amount, Some(dec("1142.40")));
    assert_eq!(discount.percentage, Some(dec("2.00")));
    assert_eq!(full.discount, None);

    // Both are there to read.
    let text = invoice.payment_terms.as_deref().unwrap();
    assert!(text.contains("Skonto") && text.contains("ohne Abzug"));

    // The other way round.
    let invoice = sample("cash-discount-last");
    assert_eq!(invoice.due_date, Some(day("2026-12-16")));
}

#[test]
fn a_discount_period_is_read() {
    let invoice = sample("cash-discount");
    let discount = invoice.extended.payment_terms[0].discount.clone().unwrap();
    assert_eq!(discount.base_date, Some(day("2026-11-16")));
    let ten_days = Quantity {
        value: dec("10"),
        unit_code: Some("DAY".into()),
    };
    assert_eq!(discount.period, Some(ten_days));
    assert_eq!(discount.amount, Some(dec("22.85")));
}

#[test]
fn shipping_costs_become_charges_in_ubl() {
    let invoice = sample("shipping-costs");
    let [shipping] = &invoice.extended.logistics_charges[..] else {
        panic!("one charge");
    };
    assert_eq!(shipping.amount, dec("4.90"));

    for format in [Format::UblInvoice, Format::UblCreditNote] {
        let ubl = written(&invoice, format);
        let charge = ubl.charges.last().unwrap();
        assert_eq!(charge.amount, shipping.amount);
        assert_eq!(charge.reason.as_deref(), Some("Versand"));
        assert_eq!(charge.vat_category_code, "S");
        assert_eq!(charge.vat_rate, Some(dec("19")));
        assert_eq!(ubl.due_date, invoice.due_date);
        assert_eq!(ubl.payment_terms, invoice.payment_terms);
    }
}

#[test]
fn price_adjustments_add_up_to_the_discount() {
    let invoice = sample("all-terms");
    let line = &invoice.lines[0];
    let [(false, discount), (true, charge)] = &line.extended.price_adjustments[..] else {
        panic!("a discount and a charge");
    };
    let price = &line.price;
    assert_eq!(price.discount, Some(discount.amount - charge.amount));
    assert_eq!(
        price.net_price.unwrap() + price.discount.unwrap(),
        price.gross_price.unwrap()
    );
}

#[test]
fn every_party_keeps_its_role() {
    let invoice = sample("all-terms");
    let again = written(&invoice, Format::Cii);
    assert_eq!(again, invoice);
    assert_eq!(invoice.extended.parties.len(), 9);
    for (role, party) in &invoice.extended.parties {
        assert_eq!(party.name, format!("{role:?}"));
    }
    let name = |role| {
        let found = invoice.extended.parties.iter().find(|(r, _)| *r == role);
        found.map(|(_, party)| party.name.as_str())
    };
    assert_eq!(name(PartyRole::Invoicee), Some("Invoicee"));
    // What EN 16931 has stays where it was.
    let delivery = invoice.delivery.as_ref().unwrap();
    assert_eq!(delivery.party_name.as_deref(), Some("Beispiel AG, Lager"));
    assert_eq!(invoice.extended.ship_to.name, "");
    assert!(invoice.extended.ship_to.contact.is_some());
}
