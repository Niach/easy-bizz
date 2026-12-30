//! Plain PDFs: read in the background, confirmed or sorted out by the owner.

use std::path::Path;

use docread::worker::Reader;
use easy_bizz_app::{Details, Filter, FixedKeyStore, InvoiceId, InvoiceKind, Status, Workspace};
use rust_decimal::Decimal;

const KEY: [u8; 32] = [7; 32];

fn open(dir: &Path) -> Workspace {
    let keys = FixedKeyStore::new(KEY);
    if Workspace::exists(dir) {
        return Workspace::open(dir, &keys).unwrap();
    }
    let mut ws = Workspace::create(dir, &keys).unwrap();
    let mut s = ws.settings().clone();
    s.company.name = "Laden am Markt".into();
    ws.set_settings(s).unwrap();
    ws
}

fn sample(name: &str) -> Vec<u8> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../docread/tests/files");
    std::fs::read(format!("{folder}/{name}.pdf")).unwrap()
}

fn import(ws: &mut Workspace, name: &str) -> InvoiceId {
    let done = ws.import_bytes(&format!("{name}.pdf"), sample(name));
    done.unwrap().id().unwrap()
}

fn read_all(ws: &mut Workspace) {
    while let Some(job) = ws.next_to_read().unwrap() {
        let found = job.run(&Reader::Here);
        ws.read(&job, found).unwrap();
    }
}

/// What a person confirms who agrees with everything.
fn agreed(ws: &Workspace, id: InvoiceId) -> Details {
    let s = ws.suggestion(id).unwrap().clone();
    fn text(v: &Option<easy_bizz_app::Value<String>>) -> String {
        v.as_ref().map(|v| v.value.clone()).unwrap_or_default()
    }
    Details {
        credit_note: s.kind == easy_bizz_app::Kind::CreditNote,
        number: text(&s.number),
        date: s.date.unwrap().value,
        due_date: s.due_date.as_ref().map(|d| d.value),
        partner: text(&s.supplier),
        vat_id: text(&s.vat_id),
        net: s.net.unwrap().value,
        vat: s.vat.unwrap().value,
        due: s.due.map(|d| d.value),
        iban: text(&s.iban),
        reference: text(&s.reference),
    }
}

#[test]
fn what_is_read_counts_only_once_it_is_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let mixed = import(&mut ws, "b_gemischt");
    let flyer = import(&mut ws, "n_werbung");
    let reminder = import(&mut ws, "n_mahnung");
    assert_eq!((ws.queue().total, ws.queue().read), (3, 0));
    read_all(&mut ws);

    // It survives closing the app.
    drop(ws);
    let mut ws = open(dir.path());
    let queue = ws.queue();
    assert_eq!((queue.total, queue.read), (3, 3));
    assert_eq!(queue.sort_out, [flyer, reminder]);
    assert_eq!(queue.review, [mixed]);
    assert!(ws.next_to_read().unwrap().is_none());

    // The list and the search know it, the books and payments do not.
    let rows = |ws: &Workspace, text: &str, open| {
        ws.invoices(&Filter {
            text: Some(text.into()).filter(|t: &String| !t.is_empty()),
            open,
            ..Filter::default()
        })
    };
    let row = rows(&ws, "Kontor", false).pop().unwrap();
    let suggested = row.suggested.clone().unwrap();
    assert_eq!(suggested.gross, Some(Decimal::new(30801, 2)));
    assert_eq!((row.gross, row.amount_due, row.open), (None, None, false));
    assert_eq!(row.status, Status::Review);
    assert!(rows(&ws, "", true).is_empty());
    assert!(ws.postings(None).is_empty());

    // Confirmed: a new supplier is asked for its account, with both rates.
    let details = agreed(&ws, mixed);
    let status = ws.confirm_details(mixed, details).unwrap();
    assert_eq!(status, Status::Review);
    let row = rows(&ws, "Kontor", true).pop().unwrap();
    assert!(row.suggested.is_none() && row.open);
    assert_eq!(row.gross, Some(Decimal::new(30801, 2)));
    let proposal = ws.proposal(mixed).unwrap();
    assert!(proposal.reasons[0].text.contains("neuer Lieferant"));
    let lines: Vec<String> = proposal
        .lines
        .iter()
        .map(|l| format!("{} {}", l.vat_rate, l.gross))
        .collect();
    assert_eq!(lines, ["7 214.00", "19 94.01"]);
    assert!(ws.queue().review.is_empty());

    // The original is what came in.
    assert_eq!(ws.original(mixed).unwrap(), sample("b_gemischt"));
}

#[test]
fn a_known_supplier_is_booked_on_confirming() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let first = import(&mut ws, "a_normal");
    read_all(&mut ws);
    let details = agreed(&ws, first);
    ws.confirm_details(first, details.clone()).unwrap();
    let lines = ws.proposal(first).unwrap().lines;
    let booking = easy_bizz_app::Booking {
        lines,
        remember: true,
        ..Default::default()
    };
    ws.confirm(first, &booking).unwrap();
    assert_eq!(ws.invoice(first).unwrap().row.status, Status::Booked);

    // The next one of this supplier: its VAT ID says who it is.
    let second = import(&mut ws, "s_a_gut");
    read_all(&mut ws);
    let supplier = ws.suggestion(second).unwrap().supplier.clone().unwrap();
    assert!(supplier.sure);
    // The same number again waits, whatever is confirmed.
    let same = ws.confirm_details(second, details.clone()).unwrap();
    assert_eq!(same, Status::Review);
    assert!(ws.invoice(second).unwrap().row.duplicate_of.is_some());
    let next = Details {
        number: "R-2842".into(),
        ..details
    };
    assert_eq!(ws.confirm_details(second, next).unwrap(), Status::Booked);
    assert_eq!(ws.postings(None).len(), 2);
    let accounts: Vec<u32> = ws.postings(None).iter().map(|p| p.account).collect();
    assert_eq!(accounts[0], accounts[1]);
}

#[test]
fn a_credit_note_goes_the_other_way() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let id = import(&mut ws, "c_gutschrift");
    read_all(&mut ws);
    let details = agreed(&ws, id);
    ws.confirm_details(id, details).unwrap();
    let row = ws.invoice(id).unwrap().row;
    assert_eq!(row.kind, InvoiceKind::CreditNote);
    assert_eq!(row.gross, Some(Decimal::new(4879, 2)));
    assert!(!row.open);
}

#[test]
fn sorting_out_deletes_nothing_and_can_be_undone() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let terms = import(&mut ws, "n_agb");
    let offer = import(&mut ws, "n_angebot");
    read_all(&mut ws);
    ws.set_aside(terms).unwrap();
    ws.keep_for_review(&[offer]).unwrap();
    let queue = ws.queue();
    assert_eq!((queue.sort_out.len(), queue.review), (0, vec![offer]));
    assert_eq!(ws.original(terms).unwrap(), sample("n_agb"));

    ws.take_back(&[terms]).unwrap();
    assert_eq!(ws.queue().sort_out, [terms]);
    // The same file again is a copy, not another one to read.
    let copy = ws.import_bytes("agb.pdf", sample("n_agb")).unwrap();
    assert_eq!(copy.id(), Some(terms));
}

#[test]
fn a_file_that_cannot_be_read_waits_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let broken = ws.import_bytes("kaputt.pdf", b"%PDF-1.4 kaputt".to_vec());
    let broken = broken.unwrap().id().unwrap();
    read_all(&mut ws);
    let queue = ws.queue();
    assert_eq!((queue.total, queue.read), (1, 1));
    assert!(queue.review.is_empty() && queue.sort_out.is_empty());
    assert!(ws.suggestion(broken).is_none());
    assert_eq!(ws.invoice(broken).unwrap().row.status, Status::Review);
}

#[test]
fn wrong_details_are_named() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = open(dir.path());
    let id = import(&mut ws, "a_normal");
    read_all(&mut ws);
    let details = Details {
        iban: "DE00 1234".into(),
        number: " ".into(),
        ..agreed(&ws, id)
    };
    let Err(easy_bizz_app::Error::Invalid(problems)) = ws.confirm_details(id, details) else {
        panic!("taken");
    };
    let fields: Vec<&str> = problems.iter().map(|p| p.field.as_str()).collect();
    assert_eq!(fields, ["number", "iban"]);
    // Still a suggestion.
    assert_eq!(ws.queue().review, [id]);
}
