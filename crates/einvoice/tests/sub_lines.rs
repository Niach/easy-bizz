//! Invoice lines made up of other lines, and third-party payments: the
//! XRechnung extension in UBL, ZUGFeRD EXTENDED in CII.

use einvoice::model::{InvoiceLine, ThirdPartyPayment};
use einvoice::{Format, Invoice};

fn fixture(path: &str) -> Invoice {
    let path = format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"));
    let invoice = einvoice::read(&std::fs::read(path).unwrap())
        .unwrap()
        .invoice;
    assert!(invoice.has_extension_terms());
    invoice
}

fn extension(name: &str) -> Invoice {
    fixture(&format!(
        "kosit-xrechnung-testsuite/business-cases/extension/{name}"
    ))
}

fn written(invoice: &Invoice, format: Format) -> Invoice {
    einvoice::read(einvoice::write(invoice, format).as_bytes())
        .unwrap()
        .invoice
}

/// `(depth, BT-126)` of every line.
fn outline(invoice: &Invoice) -> Vec<(usize, &str)> {
    invoice
        .all_lines()
        .into_iter()
        .map(|(depth, line)| (depth, line.id.as_str()))
        .collect()
}

#[test]
fn ubl_sub_invoice_lines_are_read() {
    let invoice = extension("04.01a-INVOICE_ubl.xml");
    assert_eq!(
        outline(&invoice),
        [
            (0, "1"),
            (1, "1 1"),
            (2, "1 1 1"),
            (2, "1 1 2"),
            (2, "1 1 3"),
            (1, "1 2"),
            (2, "1 2 1"),
            (2, "1 2 2"),
            (0, "2"),
            (1, "2 1"),
            (2, "2 1 1"),
            (2, "2 1 2"),
            (1, "2 2"),
            (2, "2 2 1"),
            (2, "2 2 2"),
        ]
    );
    for (_, line) in invoice.all_lines() {
        if !line.sub_lines.is_empty() {
            let sum = line.sub_lines.iter().filter_map(|l| l.net_amount).sum();
            assert_eq!(line.net_amount, Some(sum), "{}", line.id);
        }
    }
}

#[test]
fn sub_lines_survive_in_every_syntax() {
    for name in ["04.01a", "04.02a", "04.03a", "04.04a"] {
        let invoice = extension(&format!("{name}-INVOICE_ubl.xml"));
        assert!(invoice.all_lines().len() > invoice.lines.len(), "{name}");
        assert_eq!(written(&invoice, Format::UblCreditNote), invoice, "{name}");
        let cii = written(&invoice, Format::Cii);
        assert_eq!(outline(&cii), outline(&invoice), "{name}");
        for (_, line) in cii.all_lines() {
            let code = line.status_reason_code.as_deref();
            let group = !line.sub_lines.is_empty();
            assert_eq!(code == Some("GROUP"), group, "{name}: {}", line.id);
        }
    }
}

#[test]
fn zugferd_extended_hierarchy_is_read() {
    let invoice = fixture("easy-bizz/zugferd/extended/sub-lines.xml");
    let all = invoice.all_lines();
    let depths: Vec<_> = all.iter().map(|(d, l)| (*d, l.id.as_str())).collect();
    assert_eq!(
        depths,
        [(0, "1"), (1, "2"), (2, "3"), (2, "4"), (1, "5"), (0, "6")]
    );
    assert!(all.iter().all(|(_, l)| l.status_reason_code.is_some()));
    assert_eq!(
        outline(&written(&invoice, Format::UblInvoice)),
        outline(&invoice)
    );
}

/// CII of lines `(BT-126, parent)`.
fn lines(lines: &[(String, Option<String>)]) -> Invoice {
    let invoice = extension("04.01a-INVOICE_ubl.xml");
    let xml = einvoice::write(
        &Invoice {
            lines: lines
                .iter()
                .map(|(id, _)| InvoiceLine {
                    id: format!("<{id}>"),
                    ..InvoiceLine::default()
                })
                .collect(),
            ..invoice
        },
        Format::Cii,
    );
    let xml = lines.iter().fold(xml, |xml, (id, parent)| {
        let parent = parent
            .as_ref()
            .map(|p| format!("<ram:ParentLineID>{p}</ram:ParentLineID>"))
            .unwrap_or_default();
        xml.replace(
            &format!("&lt;{id}&gt;</ram:LineID>"),
            &format!("{id}</ram:LineID>{parent}"),
        )
    });
    einvoice::read(xml.as_bytes()).unwrap().invoice
}

#[test]
fn odd_cii_hierarchies_keep_every_line() {
    let line = |id: &str, parent: &str| {
        let parent = (!parent.is_empty()).then(|| parent.to_owned());
        (id.to_owned(), parent)
    };
    // A sub-line before its parent.
    let before = lines(&[line("b", "a"), line("a", "")]);
    assert_eq!(outline(&before), [(0, "a"), (1, "b")]);
    // No such parent; its own parent; a cycle with a line below it.
    let broken = lines(&[
        line("a", "x"),
        line("b", "b"),
        line("c", "d"),
        line("d", "c"),
        line("e", "d"),
        line("f", "a"),
    ]);
    assert_eq!(
        outline(&broken),
        [(0, "a"), (1, "f"), (0, "b"), (0, "c"), (0, "d"), (0, "e")]
    );
    // Absurdly deep.
    let chain: Vec<_> = (0..500)
        .map(|i| (format!("l{i}"), (i > 0).then(|| format!("l{}", i - 1))))
        .collect();
    assert_eq!(lines(&chain).all_lines().len(), 500);
}

#[test]
fn deeply_nested_ubl_lines_do_not_overflow_the_stack() {
    let invoice = extension("04.01a-INVOICE_ubl.xml");
    let deep = |depth: usize| {
        let mut line = invoice.lines[0].clone();
        line.sub_lines.clear();
        for _ in 0..depth {
            line = InvoiceLine {
                sub_lines: vec![line.clone()],
                ..line
            };
            line.sub_lines[0].id = "sub".into();
        }
        einvoice::write(
            &Invoice {
                lines: vec![line],
                ..invoice.clone()
            },
            Format::UblInvoice,
        )
    };
    let doc = einvoice::read(deep(100).as_bytes()).unwrap();
    assert_eq!(doc.invoice.all_lines().len(), 101);
    assert!(einvoice::read(deep(200).as_bytes()).is_err());
}

#[test]
fn third_party_payments() {
    let invoice = extension("05.01a-INVOICE_ubl.xml");
    let payments = &invoice.third_party_payments;
    assert_eq!(
        payments
            .iter()
            .map(|p| (p.payment_type.as_deref(), p.amount.to_string()))
            .collect::<Vec<_>>(),
        [
            (Some("MobilesBezahlen"), "19.96".to_owned()),
            (Some("MobilesBezahlen"), "10.00".to_owned())
        ]
    );
    // CII has no element for the type.
    let without_type: Vec<_> = payments
        .iter()
        .map(|p| ThirdPartyPayment {
            payment_type: None,
            ..p.clone()
        })
        .collect();
    let cii = written(&invoice, Format::Cii);
    assert_eq!(cii.third_party_payments, without_type);
}
