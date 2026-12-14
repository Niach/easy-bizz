//! Real ZUGFeRD PDFs through the workspace: every profile received, our own
//! issued.

use std::path::PathBuf;

use easy_bizz_app::{
    Customer, Draft, DraftLine, Filter, FixedKeyStore, Imported, InvoiceKind, Status, Verdict,
    Workspace,
};

fn fixture(name: &str) -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    std::fs::read(
        root.join("../einvoice/tests/fixtures/ferd-zugferd-2.5")
            .join(name),
    )
    .unwrap()
}

/// A one-page PDF, with `xml` attached as `factur-x.xml` if given.
fn pdf(xml: Option<&[u8]>) -> Vec<u8> {
    let catalog: &[u8] = match xml {
        Some(_) => {
            b"<</Type/Catalog/Pages 2 0 R/AF[4 0 R]/Names<</EmbeddedFiles<</Names[(factur-x.xml)4 0 R]>>>>>>"
        }
        None => b"<</Type/Catalog/Pages 2 0 R>>",
    };
    let mut objects: Vec<Vec<u8>> = vec![
        catalog.to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]>>".to_vec(),
    ];
    if let Some(xml) = xml {
        objects.push(
            b"<</Type/Filespec/F(factur-x.xml)/UF(factur-x.xml)/AFRelationship/Data/EF<</F 5 0 R>>>>"
                .to_vec(),
        );
        let head = format!(
            "<</Type/EmbeddedFile/Subtype/text#2Fxml/Length {}>>stream\n",
            xml.len()
        );
        objects.push([head.as_bytes(), xml, b"\nendstream"].concat());
    }
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (i, o) in objects.iter().enumerate() {
        xref += &format!("{:010} 00000 n \n", out.len());
        out.extend(format!("{} 0 obj\n", i + 1).into_bytes());
        out.extend(o);
        out.extend(b"\nendobj\n");
    }
    let at = out.len();
    out.extend(xref.into_bytes());
    let size = objects.len() + 1;
    out.extend(
        format!("trailer<</Size {size}/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n").into_bytes(),
    );
    out
}

fn extended() -> Vec<u8> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../einvoice/tests/fixtures/ferd-zugferd-2.5/extended");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "xml"))
        .collect();
    files.sort();
    std::fs::read(&files[0]).unwrap()
}

#[test]
fn pdfs_of_every_profile_are_read_and_none_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let keys = FixedKeyStore::new([7; 32]);
    let mut ws = Workspace::create(dir.path(), &keys).unwrap();

    for (format, xml) in [
        ("ZUGFeRD BASIC", fixture("basic/B01_01_Einfach.xml")),
        ("ZUGFeRD EN 16931", fixture("en16931/E15_01_Miete.xml")),
        ("ZUGFeRD EXTENDED", extended()),
        (
            "XRechnung 3.0",
            fixture(
                "../../../../pack-de/fixtures/kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml",
            ),
        ),
    ] {
        let file = pdf(Some(&xml));
        let outcome = ws.import_bytes("rechnung.pdf", file.clone()).unwrap();
        let Imported::EInvoice { id } = outcome else {
            panic!("{format}: {outcome:?}");
        };
        let d = ws.invoice(id).unwrap();
        assert_eq!(d.row.format.as_deref(), Some(format));
        assert_eq!(d.check.verdict, Verdict::Ok, "{format}: {:?}", d.check);
        assert!(d.content.is_some() && d.row.number.is_some(), "{format}");
        assert_eq!(d.file.media_type, "application/pdf");
        assert_eq!(ws.original(id).unwrap(), file);
    }

    // Not e-invoices by their profile, or PDFs without any data.
    let minimum = fixture("minimum/MINIMUM_Rechnung.xml");
    let wl = fixture("basic-wl/BASIC-WL_Buchungshilfe.xml");
    for (file, part) in [
        (pdf(Some(&minimum)), "MINIMUM"),
        (pdf(Some(&wl)), "BASIC WL"),
        (pdf(None), "normale PDF"),
        (b"%PDF-1.7\ncut".to_vec(), "PDF"),
    ] {
        let outcome = ws.import_bytes("rechnung.pdf", file.clone()).unwrap();
        let Imported::NotEInvoice { id, reason } = outcome else {
            panic!("{part}: {outcome:?}");
        };
        assert!(reason.contains(part), "{part}: {reason}");
        let d = ws.invoice(id).unwrap();
        assert_eq!(d.row.status, Status::Review);
        assert!(!d.row.e_invoice);
        assert_eq!(d.check.verdict, Verdict::NotEInvoice);
        assert_eq!(ws.original(id).unwrap(), file);
    }
    drop(ws);
    let ws = Workspace::open(dir.path(), &keys).unwrap();
    assert_eq!(ws.invoices(&Filter::default()).len(), 8);
}

#[test]
fn our_zugferd_invoice_is_a_valid_pdf_invoice_and_so_is_its_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(dir.path(), &FixedKeyStore::new([7; 32])).unwrap();
    let mut s = ws.settings().clone();
    let c = &mut s.company;
    c.name = "Blumen Beispiel".into();
    c.street = "Musterweg 1".into();
    c.post_code = "10115".into();
    c.city = "Berlin".into();
    c.vat_id = "DE123456789".into();
    c.iban = "DE75512108001245126199".into();
    ws.set_settings(s).unwrap();
    let draft = Draft {
        customer: Customer {
            name: "Café Muster".into(),
            street: "Beispielstr. 2".into(),
            post_code: "10117".into(),
            city: "Berlin".into(),
            ..Customer::default()
        },
        delivery_date: Some("2026-03-09".parse().unwrap()),
        payment_days: Some(14),
        lines: vec![DraftLine {
            name: "Strauß".into(),
            price: "12.50".parse().unwrap(),
            vat_rate: "7".parse().unwrap(),
            ..DraftLine::default()
        }],
        ..Draft::default()
    };
    assert_eq!(ws.check_draft(&draft).unwrap(), []);
    let id = ws.save_draft(draft).unwrap();
    let id = ws.issue(id).unwrap();
    let storno = ws.cancel(id).unwrap();
    for (id, kind) in [
        (id, InvoiceKind::Invoice),
        (storno, InvoiceKind::CreditNote),
    ] {
        let d = ws.invoice(id).unwrap();
        assert_eq!(d.check.verdict, Verdict::Ok, "{:?}", d.check);
        assert_eq!(d.row.format.as_deref(), Some("ZUGFeRD EN 16931"));
        assert_eq!(d.row.kind, kind);
        assert_eq!(d.row.status, Status::Booked);
        assert!(ws.original(id).unwrap().starts_with(b"%PDF-"));
    }
}
