//! A made-up invoice that uses most of what a German invoice has, and the
//! vendored fixtures of the `einvoice` crate.
#![allow(dead_code, reason = "each test binary uses a part of it")]

use std::path::{Path, PathBuf};

use einvoice::Invoice;
use einvoice::model::*;

pub fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn day(y: i32, m: u32, d: u32) -> Date {
    Date::from_ymd_opt(y, m, d).unwrap()
}

fn some(s: &str) -> Option<String> {
    Some(s.to_owned())
}

fn line(id: &str, name: &str, description: &str, number: [&str; 3], unit: &str) -> InvoiceLine {
    let [quantity, price, net] = number.map(dec);
    InvoiceLine {
        id: id.into(),
        quantity: Some(quantity),
        unit_code: unit.into(),
        net_amount: Some(net),
        price: PriceDetails {
            net_price: Some(price),
            ..PriceDetails::default()
        },
        vat: LineVat {
            category_code: "S".into(),
            rate: Some(dec("19")),
        },
        item: Item {
            name: name.into(),
            description: (!description.is_empty()).then(|| description.to_owned()),
            ..Item::default()
        },
        ..InvoiceLine::default()
    }
}

/// An invoice of a joinery to a hotel.
pub fn demo() -> Invoice {
    let mut lines = vec![
        line(
            "1",
            "Empfangstresen, Eiche massiv",
            "Maßanfertigung nach Zeichnung vom 12.10.2026, geölt, mit zwei abschließbaren Schubladen",
            ["1", "4850.00", "4850.00"],
            "C62",
        ),
        line(
            "2",
            "Montage vor Ort",
            "",
            ["16.5", "68.00", "1122.00"],
            "HUR",
        ),
        line(
            "3",
            "Garderobenpaneel, Nussbaum furniert",
            "",
            ["7.25", "189.90", "1307.96"],
            "MTK",
        ),
        line(
            "4",
            "Holzschrauben 5 × 60 mm, Edelstahl",
            "",
            ["400", "14.80", "59.20"],
            "C62",
        ),
        line(
            "5",
            "Fachbuch „Holzoberflächen pflegen“",
            "",
            ["2", "24.30", "48.60"],
            "C62",
        ),
    ];
    lines[0].item.sellers_identifier = some("TR-2040");
    lines[0].item.attributes.push(ItemAttribute {
        name: "Breite".into(),
        value: "240 cm".into(),
    });
    lines[2].allowances.push(LineAllowanceCharge {
        amount: dec("68.82"),
        base_amount: Some(dec("1376.78")),
        percentage: Some(dec("5")),
        reason: some("Ausstellungsstück"),
        reason_code: None,
    });
    lines[3].price.base_quantity = Some(dec("100"));
    lines[3].price.base_quantity_unit_code = some("C62");
    lines[4].vat.rate = Some(dec("7"));
    Invoice {
        number: "2026-0417".into(),
        issue_date: day(2026, 12, 1),
        type_code: "380".into(),
        currency_code: "EUR".into(),
        due_date: Some(day(2026, 12, 31)),
        buyer_reference: some("Umbau Empfang"),
        purchase_order_reference: some("B-88123"),
        payment_terms: some("#SKONTO#TAGE=10#PROZENT=2.00#\nZahlbar ohne Abzug bis zum 31.12.2026."),
        notes: vec![Note {
            subject_code: None,
            content_code: None,
            text: "Vielen Dank für Ihren Auftrag. Pflegehinweise zur geölten Oberfläche liegen dem Möbel bei.".into(),
        }],
        seller: Seller {
            name: "Tischlerei Musterholz GmbH".into(),
            vat_identifier: some("DE123456789"),
            tax_registration_identifier: some("201/123/40120"),
            legal_registration_identifier: Some(Identifier::new("HRB 12345, Amtsgericht Musterstadt")),
            additional_legal_information: some("Sitz der Gesellschaft: Musterstadt"),
            electronic_address: Some(Identifier::with_scheme("rechnung@example.com", "EM")),
            address: Some(PostalAddress {
                line1: some("Werkstraße 12"),
                city: some("Musterstadt"),
                post_code: some("12345"),
                country_code: "DE".into(),
                ..PostalAddress::default()
            }),
            contact: Some(Contact {
                name: some("Rechnungsstelle"),
                telephone: some("+49 30 1234567"),
                email: some("rechnung@example.com"),
                ..Contact::default()
            }),
            ..Seller::default()
        },
        buyer: Buyer {
            name: "Hotel Beispielhof GmbH & Co. KG".into(),
            identifiers: vec![Identifier::new("10482")],
            electronic_address: Some(Identifier::with_scheme("einkauf@example.org", "EM")),
            address: Some(PostalAddress {
                line1: some("Lindenallee 3–5"),
                city: some("Beispielstadt"),
                post_code: some("54321"),
                country_code: "DE".into(),
                ..PostalAddress::default()
            }),
            contact: Some(Contact {
                department: some("Einkauf"),
                ..Contact::default()
            }),
            ..Buyer::default()
        },
        delivery: Some(Delivery {
            actual_delivery_date: Some(day(2026, 11, 27)),
            ..Delivery::default()
        }),
        payment_instructions: Some(PaymentInstructions {
            means_code: "58".into(),
            remittance_information: some("2026-0417"),
            credit_transfers: vec![CreditTransfer {
                account_identifier: "DE02120300000000202051".into(),
                account_name: some("Tischlerei Musterholz GmbH"),
                service_provider_identifier: some("BYLADEM1001"),
            }],
            ..PaymentInstructions::default()
        }),
        allowances: vec![AllowanceCharge {
            amount: dec("150.00"),
            vat_category_code: "S".into(),
            vat_rate: Some(dec("19")),
            reason: some("Treuerabatt"),
            ..AllowanceCharge::default()
        }],
        totals: DocumentTotals {
            line_net_total: Some(dec("7387.76")),
            allowance_total: Some(dec("150.00")),
            total_without_vat: dec("7237.76"),
            vat_total: Some(dec("1369.34")),
            total_with_vat: dec("8607.10"),
            prepaid_amount: Some(dec("2000.00")),
            amount_due: dec("6607.10"),
            ..DocumentTotals::default()
        },
        vat_breakdown: vec![
            VatBreakdown {
                taxable_amount: dec("7189.16"),
                tax_amount: dec("1365.94"),
                category_code: "S".into(),
                rate: Some(dec("19")),
                ..VatBreakdown::default()
            },
            VatBreakdown {
                taxable_amount: dec("48.60"),
                tax_amount: dec("3.40"),
                category_code: "S".into(),
                rate: Some(dec("7")),
                ..VatBreakdown::default()
            },
        ],
        lines,
        ..Invoice::default()
    }
}

/// [`demo`] with `count` positions more, at no cost.
pub fn long_demo(count: usize) -> Invoice {
    let mut invoice = demo();
    for i in 0..count {
        let id = (invoice.lines.len() + 1).to_string();
        let mut l = line(
            &id,
            &format!("Musterplatte Nr. {}", i + 1),
            if i % 3 == 0 {
                "Handmuster zur Farbauswahl, ohne Berechnung. Bitte innerhalb von vier Wochen zurücksenden."
            } else {
                ""
            },
            ["1", "0.00", "0.00"],
            "C62",
        );
        l.item.origin_country = some("DE");
        invoice.lines.push(l);
    }
    invoice
}

/// The vendored XML fixtures that read, with their file names.
pub fn fixtures() -> Vec<(String, Invoice)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../einvoice/tests/fixtures");
    let mut dirs = vec![root];
    let mut files: Vec<PathBuf> = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "xml") {
                files.push(path);
            }
        }
    }
    files.sort();
    assert!(files.len() > 100);
    files
        .into_iter()
        .map(|path| {
            let document = einvoice::read(&std::fs::read(&path).unwrap()).unwrap();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            (name, document.invoice)
        })
        .collect()
}
