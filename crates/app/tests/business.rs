//! The business end to end: write invoices, book, export for DATEV, back up.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use easy_bizz_app::{
    Booking, BookingLine, Customer, Details, Direction, Draft, DraftLine, Error, Filter,
    FixedKeyStore, InvoiceId, InvoiceKind, IssueFormat, KeyStore, MasterKey, Period, PostingState,
    Result, Status, TaxFree, Verdict, Workspace, ZugferdPort,
};
use rust_decimal::Decimal;

const CII: &str = "kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml";

fn fixture(path: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pack-de/fixtures");
    std::fs::read_to_string(root.join(path)).unwrap()
}

/// Stands in for ZUGFeRD: `%PDF-1.7\n` followed by the XML, or by nothing.
struct Envelope;

impl ZugferdPort for Envelope {
    fn extract(&self, pdf: &[u8]) -> std::result::Result<Option<Vec<u8>>, String> {
        let rest = pdf.strip_prefix(b"%PDF-1.7\n").ok_or("damaged")?;
        Ok(Some(rest.to_vec()).filter(|r| !r.is_empty()))
    }

    fn create(&self, i: &einvoice::Invoice) -> std::result::Result<Vec<u8>, String> {
        let xml = einvoice::write(i, einvoice::Format::Cii);
        Ok([b"%PDF-1.7\n", xml.as_bytes()].concat())
    }
}

/// A key store of one computer.
#[derive(Default, Clone)]
struct Computer(Arc<Mutex<BTreeMap<String, MasterKey>>>);

impl KeyStore for Computer {
    fn load(&self, id: &str) -> Result<Option<MasterKey>> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }
    fn save(&self, id: &str, key: &MasterKey) -> Result<()> {
        self.0.lock().unwrap().insert(id.into(), key.clone());
        Ok(())
    }
}

fn keys() -> FixedKeyStore {
    FixedKeyStore::new([7; 32])
}

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn create(dir: &Path) -> Workspace {
    let mut ws = Workspace::create_with(dir, &keys(), Arc::new(Envelope)).unwrap();
    let mut s = ws.settings().clone();
    let c = &mut s.company;
    c.name = "Blumen Beispiel".into();
    c.street = "Musterweg 1".into();
    c.post_code = "10115".into();
    c.city = "Berlin".into();
    c.country = "DE".into();
    c.vat_id = "DE123456789".into();
    c.contact_name = "Büro".into();
    c.phone = "030 123456".into();
    c.email = "laden@example.org".into();
    c.iban = "DE75512108001245126199".into();
    s.datev.consultant = Some(1001);
    s.datev.client = Some(1);
    ws.set_settings(s).unwrap();
    ws
}

fn reopen(dir: &Path) -> Workspace {
    Workspace::open_with(dir, &keys(), Arc::new(Envelope)).unwrap()
}

fn line(name: &str, quantity: &str, price: &str, rate: &str) -> DraftLine {
    DraftLine {
        name: name.into(),
        quantity: dec(quantity),
        price: dec(price),
        vat_rate: dec(rate),
        ..DraftLine::default()
    }
}

fn draft() -> Draft {
    Draft {
        customer: Customer {
            name: "Café Muster".into(),
            street: "Beispielstr. 2".into(),
            post_code: "10117".into(),
            city: "Berlin".into(),
            email: "cafe@example.org".into(),
            buyer_reference: "04011000-12345-03".into(),
            ..Customer::default()
        },
        date: Some("2026-03-10".parse().unwrap()),
        delivery_date: Some("2026-03-09".parse().unwrap()),
        payment_days: Some(14),
        lines: vec![
            line("Strauß", "3", "12.50", "7"),
            line("Vase", "1", "20", "19"),
        ],
        ..Draft::default()
    }
}

fn issue(ws: &mut Workspace, mut d: Draft, format: IssueFormat) -> InvoiceId {
    d.format = format;
    assert_eq!(ws.check_draft(&d).unwrap(), []);
    let id = ws.save_draft(d).unwrap();
    ws.issue(id).unwrap()
}

/// Imports a supplier's invoice to the own company.
fn receive(ws: &mut Workspace, number: &str) -> InvoiceId {
    let xml = fixture(CII)
        .replace("[Buyer name]", "Blumen Beispiel")
        .replace("DE 123456789", "DE 111111125")
        .replace("123456XX", number);
    let id = ws.import_bytes(number, xml.into_bytes()).unwrap().id();
    id.unwrap()
}

fn book(account: u32, rate: &str, gross: &str) -> BookingLine {
    BookingLine {
        account,
        vat_rate: dec(rate),
        gross: dec(gross),
    }
}

#[test]
fn invoices_are_issued_in_every_format_numbered_archived_and_booked() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let mut ids = Vec::new();
    for (i, format) in [
        IssueFormat::Zugferd,
        IssueFormat::XrechnungCii,
        IssueFormat::XrechnungUbl,
    ]
    .into_iter()
    .enumerate()
    {
        let preview = ws.preview(&draft());
        assert!(preview.problems.is_empty(), "{:?}", preview.problems);
        assert_eq!(preview.number, format!("RE-2026-000{}", i + 1));
        // 37.50 at 7 % is 2.625, rounded to 2.63; 20.00 at 19 % is 3.80.
        assert_eq!(preview.net, dec("57.50"));
        assert_eq!(preview.vat, dec("6.43"));
        assert_eq!(preview.gross, dec("63.93"));

        let id = issue(&mut ws, draft(), format);
        let d = ws.invoice(id).unwrap();
        assert_eq!(d.row.number, Some(preview.number));
        assert_eq!(d.row.direction, Direction::Outgoing);
        assert_eq!(d.row.gross, Some(dec("63.93")));
        assert_eq!(d.row.partner.as_deref(), Some("Café Muster"));
        assert!(d.row.e_invoice, "{format:?}: {:?}", d.check);
        assert_eq!(d.row.status, Status::Booked, "{format:?}: {:?}", d.reasons);
        assert_eq!(d.check.rule_errors().count(), 0, "{:?}", d.check);
        if format != IssueFormat::Zugferd {
            assert_eq!(d.check.verdict, Verdict::Ok, "{:?}", d.check);
        }
        ids.push(id);
    }
    assert!(ws.drafts().is_empty());
    assert_eq!(ws.customers().len(), 1);
    let rows = ws.invoices(&Filter::default());
    let originals: Vec<_> = ids.iter().map(|i| ws.original(*i).unwrap()).collect();
    drop(ws);

    let ws = reopen(dir.path());
    assert_eq!(ws.invoices(&Filter::default()), rows);
    for (id, bytes) in ids.iter().zip(originals) {
        assert_eq!(ws.original(*id).unwrap(), bytes);
    }
    assert_eq!(ws.preview(&draft()).number, "RE-2026-0004");
}

#[test]
fn an_incomplete_or_wrong_draft_is_refused_and_uses_no_number() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let id = ws.save_draft(Draft::default()).unwrap();
    let Err(Error::Invalid(problems)) = ws.issue(id) else {
        panic!();
    };
    for field in ["customer.name", "delivery_date", "lines"] {
        assert!(problems.iter().any(|p| p.field == field), "{field}");
    }
    ws.delete_draft(id).unwrap();

    // XRechnung needs the Leitweg-ID, ZUGFeRD does not.
    let mut d = draft();
    d.customer.buyer_reference.clear();
    d.format = IssueFormat::XrechnungCii;
    d.id = ws.save_draft(d.clone()).unwrap();
    let problems = ws.check_draft(&d).unwrap();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].field, "customer.buyer_reference");
    assert!(matches!(ws.issue(d.id), Err(Error::Invalid(_))));
    // What only the rules know: a country that does not exist.
    d.customer.buyer_reference = "04011000-12345-03".into();
    d.customer.country = "QQ".into();
    ws.save_draft(d).unwrap();
    assert!(!ws.check_draft(&ws.drafts()[0]).unwrap().is_empty());
    let e = ws.issue(ws.drafts()[0].id).unwrap_err();
    assert!(matches!(&e, Error::NotIssued(_)), "{e}");
    drop(ws);

    let mut ws = reopen(dir.path());
    assert_eq!(ws.drafts().len(), 1, "the draft is still there");
    assert!(ws.invoices(&Filter::default()).is_empty());
    let mut d = ws.drafts()[0].clone();
    d.customer.country = "DE".into();
    d.format = IssueFormat::Zugferd;
    let id = ws.save_draft(d).unwrap();
    let id = ws.issue(id).unwrap();
    let d = ws.invoice(id).unwrap();
    assert_eq!(d.row.number.as_deref(), Some("RE-2026-0001"));
}

#[test]
fn an_issued_invoice_is_corrected_only_by_a_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    for format in [
        IssueFormat::Zugferd,
        IssueFormat::XrechnungCii,
        IssueFormat::XrechnungUbl,
    ] {
        let id = issue(&mut ws, draft(), format);
        let original = ws.original(id).unwrap();
        let storno = ws.cancel(id).unwrap();
        assert_eq!(ws.cancel(id).unwrap(), storno, "only once");
        let s = ws.invoice(storno).unwrap();
        assert_eq!(s.row.kind, InvoiceKind::CreditNote);
        assert_eq!(s.row.cancels, Some(id));
        assert_eq!(s.row.gross, Some(dec("63.93")));
        assert_eq!(s.row.status, Status::Booked, "{format:?}: {:?}", s.reasons);
        assert_eq!(s.check.rule_errors().count(), 0, "{:?}", s.check);
        let o = ws.invoice(id).unwrap();
        assert_eq!(o.row.cancelled_by, Some(storno));
        assert_eq!(o.row.format, s.row.format);
        assert_eq!(ws.original(id).unwrap(), original);
        assert!(matches!(ws.cancel(storno), Err(Error::Refused(_))));
    }
    // Every account is back at zero.
    let mut sum = Decimal::ZERO;
    for p in ws.postings(None) {
        let soll = p.side == easy_bizz_app::Side::Soll;
        sum += if soll { p.amount } else { -p.amount };
    }
    assert_eq!(sum, Decimal::ZERO);
    let received = receive(&mut ws, "L-1");
    assert!(matches!(ws.cancel(received), Err(Error::Refused(_))));
}

#[test]
fn invoices_without_vat_say_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let mut d = draft();
    d.tax_free = Some(TaxFree::IntraEu);
    assert!(
        ws.preview(&d)
            .problems
            .iter()
            .any(|p| p.field == "customer.vat_id")
    );
    d.customer.vat_id = "ATU12345675".into();
    d.customer.country = "AT".into();
    for (t, account) in [
        (TaxFree::IntraEu, 8125),
        (TaxFree::ReverseCharge, 8337),
        (TaxFree::Export, 8120),
    ] {
        d.tax_free = Some(t);
        let id = issue(&mut ws, d.clone(), IssueFormat::XrechnungCii);
        let i = ws.invoice(id).unwrap();
        assert_eq!(i.row.gross, Some(dec("57.50")));
        assert_eq!(i.check.verdict, Verdict::Ok, "{t:?}: {:?}", i.check);
        // Accounting proposes the account, the owner confirms.
        let lines = ws.proposal(id).unwrap().lines;
        assert_eq!(lines, [book(account, "0", "57.50")]);
        let booking = Booking {
            lines,
            ..Booking::default()
        };
        ws.confirm(id, &booking).unwrap();
        assert_eq!(ws.invoice(id).unwrap().row.status, Status::Booked);
    }

    let mut s = ws.settings().clone();
    s.company.small_business = true;
    s.company.vat_id = String::new();
    s.company.tax_number = "29/815/08155".into();
    ws.set_settings(s).unwrap();
    drop(ws);
    let mut ws = reopen(dir.path());
    for format in [IssueFormat::Zugferd, IssueFormat::XrechnungUbl] {
        let id = issue(&mut ws, draft(), format);
        let i = ws.invoice(id).unwrap();
        assert_eq!(i.row.gross, Some(dec("57.50")));
        assert_eq!(i.check.rule_errors().count(), 0, "{:?}", i.check);
        assert_eq!(i.row.status, Status::Booked, "{:?}", i.reasons);
        assert_eq!(ws.proposal(id).unwrap().lines, [book(8192, "0", "57.50")]);
    }
}

#[test]
fn the_number_sequence_only_goes_up_and_follows_the_pattern() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let mut s = ws.settings().clone();
    s.invoice_number = "{N}".into();
    ws.set_settings(s.clone()).unwrap();
    ws.set_next_number(118).unwrap();
    assert!(ws.set_next_number(117).is_err());
    drop(ws);
    let mut ws = reopen(dir.path());
    assert_eq!(ws.next_number(), "118");
    issue(&mut ws, draft(), IssueFormat::Zugferd);
    assert_eq!(ws.next_number(), "119");
    s.invoice_number = "Rechnung".into();
    assert!(matches!(ws.set_settings(s), Err(Error::Invalid(_))));
}

#[test]
fn a_received_invoice_is_confirmed_remembered_and_corrected() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let id = receive(&mut ws, "L-1");
    let p = ws.proposal(id).unwrap();
    assert!(!p.reasons.is_empty());
    assert_eq!(
        p.lines.iter().map(|l| l.gross).sum::<Decimal>(),
        dec("336.90")
    );
    assert!(ws.postings(None).is_empty());

    let booking = |lines| Booking {
        lines,
        remember: true,
        ..Booking::default()
    };
    // Nothing is booked halfway.
    for lines in [
        vec![],
        vec![book(4930, "7", "1")],
        vec![book(4930, "7", "336.90"), book(1, "7", "0.00")],
        vec![book(9, "7", "336.90")],
        vec![book(3400, "7", "336.90")],
    ] {
        let r = ws.confirm(id, &booking(lines.clone()));
        assert!(matches!(r, Err(Error::Invalid(_))), "{lines:?}: {r:?}");
        assert!(ws.postings(None).is_empty());
        assert_eq!(ws.invoice(id).unwrap().row.status, Status::Review);
    }
    ws.confirm(id, &booking(vec![book(4930, "7", "336.90")]))
        .unwrap();
    assert_eq!(ws.invoice(id).unwrap().row.status, Status::Booked);
    assert!(ws.confirm(id, &booking(p.lines.clone())).is_err());
    drop(ws);

    // The next one of this supplier is booked the same way without asking.
    let mut ws = reopen(dir.path());
    let next = receive(&mut ws, "L-2");
    let d = ws.invoice(next).unwrap();
    assert_eq!(d.row.status, Status::Booked, "{:?}", d.reasons);
    assert_eq!(
        ws.proposal(next).unwrap().lines,
        [book(4930, "7", "336.90")]
    );

    // A correction reverses and books anew; twice also works.
    for (n, account) in [(1, 4980), (2, 4930)] {
        let lines = vec![book(account, "7", "300"), book(4940, "7", "36.90")];
        let b = Booking {
            lines: lines.clone(),
            ..Booking::default()
        };
        ws.correct(next, &b).unwrap();
        assert_eq!(ws.proposal(next).unwrap().lines, lines);
        let rows: Vec<_> = ws
            .postings(None)
            .into_iter()
            .filter(|p| p.document == next)
            .collect();
        assert_eq!(rows.iter().filter(|r| r.reversal).count(), n * 2 - 1);
        assert_eq!(rows.iter().filter(|r| r.reversed).count(), n * 2 - 1);
    }
    let all = ws.postings(None);
    drop(ws);
    assert_eq!(reopen(dir.path()).postings(None), all);
}

#[test]
fn a_plain_pdf_is_typed_in_and_a_flyer_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let mut pdf = |tail: &str| {
        let bytes = format!("%PDF-1.4{tail}").into_bytes();
        ws.import_bytes("scan.pdf", bytes).unwrap().id().unwrap()
    };
    let (id, flyer) = (pdf("a"), pdf("b"));
    let any = Booking {
        lines: vec![book(3400, "19", "119")],
        ..Booking::default()
    };
    assert!(matches!(ws.confirm(id, &any), Err(Error::Invalid(_))));
    ws.set_details(
        id,
        Details {
            number: "77".into(),
            date: "2026-03-02".parse().unwrap(),
            due_date: None,
            partner: "Großmarkt".into(),
            net: dec("100"),
            vat: dec("19"),
        },
    )
    .unwrap();
    let p = ws.proposal(id).unwrap();
    assert_eq!(p.lines, [book(3400, "19", "119")]);
    ws.confirm(
        id,
        &Booking {
            lines: p.lines,
            ..Booking::default()
        },
    )
    .unwrap();
    assert_eq!(ws.invoice(id).unwrap().row.status, Status::Booked);

    ws.set_aside(flyer).unwrap();
    assert!(ws.set_aside(id).is_err());
    drop(ws);
    let ws = reopen(dir.path());
    assert_eq!(ws.invoices(&Filter::default()).len(), 1);
    assert_eq!(ws.invoice(flyer).unwrap().row.status, Status::SetAside);
}

#[test]
fn a_month_is_exported_for_datev_and_locked() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let march = Period::new(2026, 3);
    let refused = |r: Result<_>| matches!(r, Err(Error::Refused(_)));
    assert!(refused(ws.datev_export(march, out.path())), "empty month");
    let issued = issue(&mut ws, draft(), IssueFormat::Zugferd);
    let mut pdf = |tail: &str| {
        let bytes = format!("%PDF-1.4{tail}").into_bytes();
        ws.import_bytes("scan.pdf", bytes).unwrap().id().unwrap()
    };
    let open = pdf("open");
    let details = Details {
        number: "77".into(),
        date: "2026-03-02".parse().unwrap(),
        due_date: None,
        partner: "Großmarkt".into(),
        net: dec("100"),
        vat: dec("19"),
    };
    ws.set_details(open, details).unwrap();
    assert!(refused(ws.datev_export(march, out.path())), "open review");
    assert_eq!(ws.export_blockers(march).len(), 1);
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    let m = ws.months().into_iter().find(|m| m.month == march).unwrap();
    assert_eq!((m.open.len(), m.locked_at), (1, None));
    ws.confirm(
        open,
        &Booking {
            lines: ws.proposal(open).unwrap().lines,
            ..Booking::default()
        },
    )
    .unwrap();

    assert!(ws.export_blockers(march).is_empty());
    let record = ws.datev_export(march, out.path()).unwrap();
    assert_eq!((record.files.len(), record.documents), (3, 2));
    let reports: Vec<_> = record
        .files
        .iter()
        .map(|f| {
            let bytes = std::fs::read(f).unwrap();
            if f.extension().unwrap() == "zip" {
                datev::validate_package(&bytes)
            } else {
                datev::validate_extf(&bytes)
            }
        })
        .collect();
    assert!(reports.iter().all(datev::Report::is_ok));
    assert!(datev::check_beleglinks(&reports[0], &reports[2]).is_empty());
    assert_eq!(ws.invoice(issued).unwrap().row.status, Status::Locked);
    drop(ws);

    // Still locked; a correction goes into the next open month.
    let mut ws = reopen(dir.path());
    let before = ws.postings(Some(march));
    assert!(before.iter().all(|p| p.state == PostingState::Locked));
    let p = ws.proposal(issued).unwrap();
    assert_eq!(p.date, "2026-04-01".parse().unwrap());
    let mut booking = Booking {
        date: None,
        lines: p.lines,
        remember: false,
    };
    assert!(matches!(
        ws.correct(issued, &booking),
        Err(Error::Invalid(_))
    ));
    booking.date = Some(p.date);
    ws.correct(issued, &booking).unwrap();
    assert_eq!(ws.postings(Some(march)).len(), before.len());
    assert_eq!(ws.postings(Some(march.next())).len(), 4);
    let m = ws.months().into_iter().find(|m| m.month == march).unwrap();
    assert_eq!(m.export.as_ref(), Some(&record));
    assert!(m.locked_at.is_some());
    // The same month again, for a lost file.
    let again = ws.datev_export(march, &out.path().join("again")).unwrap();
    assert_eq!(again.postings, record.postings);
}

#[test]
fn a_backup_opens_on_another_computer_with_the_recovery_key() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let file = root.path().join("sicherung.zip");
    let mut ws = create(&home);
    issue(&mut ws, draft(), IssueFormat::Zugferd);
    receive(&mut ws, "L-1");
    ws.save_draft(draft()).unwrap();
    assert!(ws.backup(&home.join("x.zip")).is_err());
    ws.backup(&file).unwrap();
    ws.backup(&file).unwrap();
    let rows = ws.invoices(&Filter::default());
    let postings = ws.postings(None);
    let recovery = ws.recovery_key();
    drop(ws);

    let other = Computer::default();
    let to = root.path().join("neu/daten");
    let restore = |from: &Path, to: &Path, key: Option<&str>| {
        Workspace::restore(from, to, &other, key, Arc::new(Envelope))
    };
    assert!(matches!(restore(&file, &to, None), Err(Error::KeyMissing)));
    let wrong = MasterKey::generate().unwrap().recovery();
    assert!(matches!(
        restore(&file, &to, Some(&wrong)),
        Err(Error::WrongKey)
    ));
    assert!(matches!(
        restore(&file, &home, Some(&recovery)),
        Err(Error::Exists(_))
    ));

    // A damaged or cut backup leaves nothing behind.
    let bytes = std::fs::read(&file).unwrap();
    let mut flipped = bytes.clone();
    flipped[bytes.len() / 2] ^= 1;
    for (name, bad) in [("a", &flipped[..]), ("b", &bytes[..bytes.len() / 2])] {
        let path = root.path().join(name);
        std::fs::write(&path, bad).unwrap();
        assert!(restore(&path, &to, Some(&recovery)).is_err());
        let left = std::fs::read_dir(to.parent().unwrap());
        assert!(left.is_ok_and(|d| d.count() == 0) || !to.parent().unwrap().exists());
    }

    let ws = restore(&file, &to, Some(&recovery)).unwrap();
    assert_eq!(ws.invoices(&Filter::default()), rows);
    assert_eq!(ws.postings(None), postings);
    assert_eq!(ws.drafts().len(), 1);
    ws.verify().unwrap();
    drop(ws);
    // This computer knows the key now.
    Workspace::open_with(&to, &other, Arc::new(Envelope)).unwrap();
}

#[test]
fn a_remembered_supplier_is_booked_for_every_waiting_invoice() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let first = receive(&mut ws, "A-1");
    let second = receive(&mut ws, "A-2");
    let aside = receive(&mut ws, "A-3");
    ws.set_aside(aside).unwrap();
    let status = |ws: &Workspace, id| ws.invoice(id).unwrap().row.status;
    assert_eq!(status(&ws, second), Status::Review);
    let proposal = ws.proposal(first).unwrap();
    let mut booking = Booking {
        date: Some(proposal.date),
        lines: proposal.lines,
        remember: false,
    };
    ws.confirm(first, &booking).unwrap();
    assert_eq!(ws.accept_like(first).unwrap(), 0, "not remembered");
    assert_eq!(status(&ws, second), Status::Review);
    booking.remember = true;
    ws.correct(first, &booking).unwrap();
    assert_eq!(ws.accept_like(first).unwrap(), 1);
    assert_eq!(status(&ws, second), Status::Booked);
    assert_eq!(status(&ws, aside), Status::SetAside);
}

#[test]
fn the_same_invoice_in_another_file_is_not_booked_on_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(dir.path());
    let first = receive(&mut ws, "A-1");
    let proposal = ws.proposal(first).unwrap();
    let booking = Booking {
        date: Some(proposal.date),
        lines: proposal.lines,
        remember: true,
    };
    ws.confirm(first, &booking).unwrap();
    // The supplier is known: booked right away, but for the copy.
    let known = receive(&mut ws, "A-2");
    assert_eq!(ws.invoice(known).unwrap().row.status, Status::Booked);
    let booked = ws.postings(None).len();
    let pdf = [b"%PDF-1.7\n", &ws.original(first).unwrap()[..]].concat();
    let copy = ws.import_bytes("A-1.pdf", pdf).unwrap().id().unwrap();
    assert_eq!(ws.accept_like(first).unwrap(), 0);
    let detail = ws.invoice(copy).unwrap();
    assert_eq!(detail.row.status, Status::Review);
    assert_eq!(detail.row.duplicate_of, Some(first));
    assert!(detail.reasons[0].text.contains("mit der Nummer A-1"));
    assert_eq!(ws.postings(None).len(), booked);
    // It stays the owner's decision.
    ws.confirm(copy, &booking).unwrap();
    assert_eq!(ws.invoice(copy).unwrap().row.duplicate_of, None);
}
