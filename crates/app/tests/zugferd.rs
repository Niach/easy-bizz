//! Real ZUGFeRD PDFs through the workspace: every profile received, our own
//! issued.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use easy_bizz_app::{
    BundledZugferd, Customer, Draft, DraftLine, Error, Filter, FixedKeyStore, Imported, InvoiceId,
    InvoiceKind, Status, Verdict, Workspace,
};
use flate2::read::ZlibDecoder;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

fn fixture(name: &str) -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    std::fs::read(
        root.join("../einvoice/tests/fixtures/easy-bizz/zugferd")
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

#[test]
fn pdfs_of_every_profile_are_read_and_none_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let keys = FixedKeyStore::new([7; 32]);
    let mut ws = Workspace::create(dir.path(), &keys).unwrap();

    for (format, xml) in [
        ("ZUGFeRD BASIC", fixture("basic/invoice.xml")),
        ("ZUGFeRD EN 16931", fixture("en16931/full.xml")),
        ("ZUGFeRD EXTENDED", fixture("extended/all-terms.xml")),
        (
            "XRechnung 3.0",
            fixture(
                "../../../../../pack-de/fixtures/kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml",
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
    let minimum = fixture("minimum/invoice.xml");
    let wl = fixture("basic-wl/booking-aid.xml");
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

/// The unpacked streams of a PDF of ours, in its order.
fn streams(pdf: &[u8]) -> Vec<Vec<u8>> {
    let find = |from: usize, what: &[u8]| {
        let at = pdf[from..].windows(what.len()).position(|w| w == what);
        at.map(|i| from + i)
    };
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = find(at, b"\nstream\n") {
        let mut data = Vec::new();
        // The metadata is not packed.
        if ZlibDecoder::new(&pdf[start + 8..])
            .read_to_end(&mut data)
            .is_ok()
        {
            out.push(data);
        }
        at = find(start, b"endstream").unwrap();
    }
    out
}

/// The text of a PDF of ours as a reader copies it, one line per piece.
fn text(pdf: &[u8]) -> String {
    let streams = streams(pdf);
    let hex = |s: &str| -> Vec<u16> {
        s.as_bytes()
            .chunks(4)
            .map(|c| u16::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect()
    };
    // Which text a glyph stands for, for the regular and the bold face.
    let faces: Vec<BTreeMap<u16, String>> = streams
        .iter()
        .filter_map(|s| std::str::from_utf8(s).ok())
        .filter(|s| s.contains("beginbfchar"))
        .map(|s| {
            s.lines()
                .filter_map(|l| l.strip_prefix('<')?.strip_suffix('>')?.split_once("> <"))
                .map(|(id, text)| (hex(id)[0], String::from_utf16(&hex(text)).unwrap()))
                .collect()
        })
        .collect();
    let mut out = String::new();
    // A page begins with its text, or with the logo.
    let is_page = |s: &&Vec<u8>| s.starts_with(b"BT\n") || s.starts_with(b"q\n");
    for page in streams.iter().filter(is_page) {
        let mut face = &faces[0];
        let mut rest = page.as_slice();
        while let Some((&c, after)) = rest.split_first() {
            rest = after;
            match c {
                b'/' if rest.starts_with(b"F") => face = &faces[usize::from(rest[1] - b'0')],
                b']' => out.push('\n'),
                b'<' => {
                    let end = rest.iter().position(|c| *c == b'>').unwrap();
                    for id in hex(std::str::from_utf8(&rest[..end]).unwrap()) {
                        out += &face[&id];
                    }
                    rest = &rest[end..];
                }
                b'(' => {
                    let mut bytes = Vec::new();
                    let mut depth = 0;
                    while rest[0] != b')' || depth > 0 {
                        // Balanced ones are not escaped.
                        depth += i32::from(rest[0] == b'(') - i32::from(rest[0] == b')');
                        let (byte, used) = match (rest[0], rest[1]) {
                            (b'\\', b'0'..=b'7') => {
                                let octal = std::str::from_utf8(&rest[1..4]).unwrap();
                                (u8::from_str_radix(octal, 8).unwrap(), 4)
                            }
                            (b'\\', c) => {
                                let plain = match c {
                                    b'n' => b'\n',
                                    b'r' => b'\r',
                                    b't' => b'\t',
                                    b'b' => 8,
                                    b'f' => 12,
                                    c => c,
                                };
                                (plain, 2)
                            }
                            (c, _) => (c, 1),
                        };
                        bytes.push(byte);
                        rest = &rest[used..];
                    }
                    for id in bytes.chunks(2) {
                        out += &face[&u16::from_be_bytes([id[0], id[1]])];
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// A picture file: half transparent, half red.
fn picture(dir: &Path, name: &str, format: ImageFormat) -> PathBuf {
    let file = dir.join(name);
    let image = RgbaImage::from_fn(300, 100, |x, _| {
        Rgba([200, 30, 30, if x < 150 { 0 } else { 255 }])
    });
    let image = DynamicImage::from(image);
    let image = match format {
        ImageFormat::Jpeg => image.to_rgb8().into(),
        _ => image,
    };
    image.save_with_format(&file, format).unwrap();
    file
}

/// Whether the PDF draws a picture.
fn has_picture(pdf: &[u8]) -> bool {
    let of = b"/Subtype /Image";
    pdf.windows(of.len()).any(|w| w == of)
}

/// A workspace of a small shop.
fn shop(dir: &Path) -> Workspace {
    let mut ws = Workspace::create(dir, &FixedKeyStore::new([7; 32])).unwrap();
    let mut s = ws.settings().clone();
    let c = &mut s.company;
    c.name = "Blumen Beispiel".into();
    c.street = "Musterweg 1".into();
    c.post_code = "10115".into();
    c.city = "Berlin".into();
    c.vat_id = "DE123456789".into();
    c.iban = "DE75512108001245126199".into();
    ws.set_settings(s).unwrap();
    ws
}

fn draft() -> Draft {
    Draft {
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
    }
}

#[test]
fn our_zugferd_invoice_is_a_valid_pdf_invoice_and_so_is_its_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = shop(dir.path());
    let draft = draft();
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

fn issue(ws: &mut Workspace, draft: Draft) -> InvoiceId {
    let id = ws.save_draft(draft).unwrap();
    ws.issue(id).unwrap()
}

#[test]
fn the_page_shows_period_order_number_and_description() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = shop(dir.path());
    let mut d = draft();
    d.delivery_date = None;
    d.period_start = Some("2026-02-01".parse().unwrap());
    d.period_end = Some("2026-02-28".parse().unwrap());
    d.order_reference = "B-4711".into();
    d.lines[0].description = "Rosen, langstielig\nmit Schleife".into();
    let id = issue(&mut ws, d);
    let storno = ws.cancel(id).unwrap();
    for id in [id, storno] {
        let text = text(&ws.original(id).unwrap());
        let lines: Vec<&str> = text.lines().collect();
        for expected in [
            "Leistungszeitraum",
            "01.02.2026 – 28.02.2026",
            "Bestellung",
            "B-4711",
            "Strauß",
            "Rosen, langstielig",
            "mit Schleife",
        ] {
            assert!(lines.contains(&expected), "{expected}: {text}");
        }
        assert!(!lines.contains(&"Leistungsdatum"), "{text}");
    }
}

#[test]
fn the_logo_is_on_new_invoices_and_in_the_backup() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let mut ws = shop(&home);
    let before = issue(&mut ws, draft());
    let old = ws.original(before).unwrap();
    assert!(!has_picture(&old));
    // Without a logo, the company's name stands at the head.
    let head = |pdf: &[u8]| text(pdf).lines().next().unwrap().to_owned();
    assert_eq!(head(&old), "Blumen Beispiel");

    for (name, format) in [
        ("logo.jpg", ImageFormat::Jpeg),
        ("logo.png", ImageFormat::Png),
    ] {
        ws.set_logo(&picture(root.path(), name, format)).unwrap();
        let id = issue(&mut ws, draft());
        let pdf = ws.original(id).unwrap();
        assert!(has_picture(&pdf), "{name}");
        assert_ne!(head(&pdf), "Blumen Beispiel");
        assert_eq!(ws.invoice(id).unwrap().check.verdict, Verdict::Ok);
    }
    assert_eq!(ws.original(before).unwrap(), old, "issued is issued");

    // No other file takes its place.
    let logo = ws.logo().unwrap().unwrap();
    let text = root.path().join("logo.txt");
    std::fs::write(&text, "kein Bild").unwrap();
    let cut = root.path().join("cut.png");
    std::fs::write(&cut, &logo[..logo.len() / 2]).unwrap();
    let huge = root.path().join("huge.png");
    std::fs::File::create(&huge)
        .and_then(|f| f.set_len(11 * 1024 * 1024))
        .unwrap();
    for (file, part) in [
        (text, "PNG- oder JPEG"),
        (cut, "PNG- oder JPEG"),
        (huge, "10 MB"),
    ] {
        let refused = ws.set_logo(&file).unwrap_err();
        assert!(matches!(refused, Error::Refused(_)));
        assert!(refused.to_string().contains(part), "{refused}");
    }
    assert_eq!(ws.logo().unwrap().as_ref(), Some(&logo));

    // Sealed in the folder, and back from the backup.
    let stored = std::fs::read(home.join("logo.bin")).unwrap();
    assert!(!stored.windows(4).any(|w| w == b"\x89PNG" || w == b"IHDR"));
    let file = root.path().join("sicherung.zip");
    ws.backup(&file).unwrap();
    let to = root.path().join("neu");
    let keys = FixedKeyStore::new([7; 32]);
    let back = Workspace::restore(&file, &to, &keys, None, Arc::new(BundledZugferd)).unwrap();
    assert_eq!(back.logo().unwrap(), Some(logo));

    ws.remove_logo().unwrap();
    ws.remove_logo().unwrap();
    assert_eq!(ws.logo().unwrap(), None);
    let id = issue(&mut ws, draft());
    assert!(!has_picture(&ws.original(id).unwrap()));
    // The restored one keeps its own.
    assert!(back.logo().unwrap().is_some());

    // A damaged logo is said, and does not stand in the way of the rest.
    std::fs::write(to.join("logo.bin"), &stored[..stored.len() - 1]).unwrap();
    drop(back);
    let mut back = Workspace::open(&to, &keys).unwrap();
    assert!(matches!(back.logo(), Err(Error::Damaged(_))));
    back.remove_logo().unwrap();
    assert!(!has_picture(&back.original(before).unwrap()));
}

#[test]
fn a_cancellation_says_that_there_is_nothing_to_pay() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = shop(dir.path());
    let id = issue(&mut ws, draft());
    let storno = ws.cancel(id).unwrap();
    let page = text(&ws.original(storno).unwrap());
    let has = |line: &str| page.lines().any(|l| l == line);
    for line in [
        "Stornobetrag",
        "Bitte nicht überweisen.",
        "Diese Stornorechnung hebt die Rechnung RE-2026-0001 auf.",
        "Bereits gezahlte Beträge werden verrechnet oder erstattet.",
        "Bankverbindung · Nur zur Information",
        "Referenz der Stornorechnung: RE-2026-0002",
    ] {
        assert!(has(line), "{line}: {page}");
    }
    assert!(!has("Verwendungszweck") && !has("Zahlung"), "{page}");
    // The file for machines says the same.
    let terms = ws.invoice(storno).unwrap().content.unwrap().payment.terms;
    assert!(terms.unwrap().starts_with("Bitte nicht überweisen."));

    // Goods taken back: the money went the other way, nobody was asked to pay.
    let mut back = draft();
    for line in &mut back.lines {
        line.quantity = -line.quantity.abs();
    }
    let id = issue(&mut ws, back);
    let storno = ws.cancel(id).unwrap();
    let page = text(&ws.original(storno).unwrap());
    assert!(!page.contains("überweisen"), "{page}");
    assert!(page.contains("Bereits ausgezahlte Beträge werden verrechnet."));
}
