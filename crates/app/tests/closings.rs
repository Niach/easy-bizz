//! Daily closings of a till: read from a folder or a file, booked, asked
//! about, handed to the tax adviser. The exports are synthetic.

use std::cell::RefCell;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use chrono::{NaiveDate, TimeDelta, Utc};
use easy_bizz_app::mail::{MailBatch, MailError, MailRequest, MailTransport};
use easy_bizz_app::{
    Ask, ClosingState, Error, FetchJob, Fetched, FixedKeyStore, Period, Runner, TILL, Workspace,
};
use rust_decimal::Decimal;

struct NoMail;

impl MailTransport for NoMail {
    fn fetch(&mut self, _: &MailRequest) -> Result<MailBatch, MailError> {
        panic!("the till reads no mail")
    }
}

fn keys() -> FixedKeyStore {
    FixedKeyStore::new([7; 32])
}

fn create(dir: &Path) -> Workspace {
    let mut ws = Workspace::create(dir, &keys()).unwrap();
    let mut s = ws.settings().clone();
    s.company.name = "Muster Moden GmbH".into();
    s.datev.consultant = Some(1001);
    s.datev.client = Some(1);
    ws.set_settings(s).unwrap();
    ws
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/extensions/till-closings/fixtures/hotfolder/exports")
}

fn run(ws: Workspace, job: &FetchJob) -> (Workspace, Fetched) {
    let ws = RefCell::new(ws);
    let report = job.run(
        &Runner::InProcess,
        &mut NoMail,
        &|f| f(&mut ws.borrow_mut()),
    );
    let mut ws = ws.into_inner();
    ws.fetched(job, &report).unwrap();
    (ws, report)
}

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
}

const NOVEMBER: Period = Period {
    year: 2026,
    month: 11,
};

type Rows<'a> = &'a [(&'a str, &'a str, &'a str)];

/// An export with one closing per entry: number, day, (GV_TYP, VAT key,
/// amount) and (ZAHLART_TYP, name, amount).
fn export(closings: &[(&str, &str, Rows, Rows)]) -> Vec<u8> {
    let mut head = String::from("Z_KASSE_ID;Z_ERSTELLUNG;Z_NR;Z_BUCHUNGSTAG;Z_SE_ZAHLUNGEN\r\n");
    let mut cases =
        String::from("Z_KASSE_ID;Z_ERSTELLUNG;Z_NR;GV_TYP;GV_NAME;UST_SCHLUESSEL;Z_UMS_BRUTTO\r\n");
    let mut paid =
        String::from("Z_KASSE_ID;Z_ERSTELLUNG;Z_NR;ZAHLART_TYP;ZAHLART_NAME;Z_ZAHLART_BETRAG\r\n");
    for (number, day, gv, payments) in closings {
        let key = format!("\"K1\";\"{day}T19:00:00+01:00\";\"{number}\"");
        head += &format!("{key};\"{day}\";1,00\r\n");
        for (kind, vat, amount) in *gv {
            cases += &format!("{key};\"{kind}\";\"Lohn Erika Muster\";{vat};{amount}\r\n");
        }
        for (kind, name, amount) in *payments {
            paid += &format!("{key};\"{kind}\";\"{name}\";{amount}\r\n");
        }
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, text) in [
        ("cashpointclosing.csv", head),
        ("businesscases.csv", cases),
        ("payment.csv", paid),
    ] {
        zip.start_file(name, stored).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Reads one export the owner picked.
fn read(mut ws: Workspace, name: &str, bytes: &[u8]) -> (Workspace, Fetched) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(name);
    std::fs::write(&file, bytes).unwrap();
    let job = ws.file_job(TILL, &[file]).unwrap();
    run(ws, &job)
}

#[test]
fn a_folder_is_read_and_booked_once() {
    let dir = tempfile::tempdir().unwrap();
    let exports = tempfile::tempdir().unwrap();
    for file in std::fs::read_dir(fixtures()).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), exports.path().join(file.file_name())).unwrap();
    }
    let mut ws = create(dir.path());
    ws.add_extension(TILL).unwrap();
    assert!(ws.fetch_job(TILL).is_err());
    assert!(ws.due_fetches(Utc::now()).is_empty());
    let nowhere = exports.path().join("x");
    assert!(ws.set_extension_folder(TILL, Some(&nowhere), None).is_err());
    ws.set_extension_folder(TILL, Some(exports.path()), Some(day(3)))
        .unwrap();
    assert_eq!(ws.due_fetches(Utc::now()), [TILL]);

    let job = ws.fetch_job(TILL).unwrap();
    let (mut ws, report) = run(ws, &job);
    assert_eq!((report.new, report.known), (3, 0), "{report:?}");
    assert_eq!(report.problem, None);
    let said = report.remarks.join("\n");
    assert_eq!(report.remarks.len(), 2, "{said}");
    assert!(said.contains("bilder.zip: Das ist kein DSFinV-K-Export"));
    assert!(said.contains("kaputt.zip: Die Datei ist beschädigt"));

    // The older day comes once the owner wants it; nothing comes twice.
    ws.set_extension_folder(TILL, Some(exports.path()), None)
        .unwrap();
    let job = ws.fetch_job(TILL).unwrap();
    let (ws, report) = run(ws, &job);
    assert_eq!((report.new, report.known), (1, 3), "{report:?}");
    let later = Utc::now() + TimeDelta::minutes(31);
    assert_eq!(ws.due_fetches(later), [TILL]);
    let (ws, report) = run(ws, &job);
    assert_eq!((report.new, report.known), (0, 0));
    assert!(report.remarks.is_empty());

    let rows = ws.closings(Some(NOVEMBER));
    let brief: Vec<_> = rows
        .iter()
        .map(|r| (r.date, r.number.as_str(), r.takings, r.state))
        .collect();
    // PayPal has no account yet.
    assert_eq!(
        brief,
        [
            (day(5), "88", dec("42.00"), ClosingState::Booked),
            (day(4), "415", dec("257.60"), ClosingState::Waiting),
            (day(3), "414", dec("96.40"), ClosingState::Booked),
            (day(2), "413", dec("228.65"), ClosingState::Booked),
        ]
    );
    let monday = &rows[3];
    assert_eq!(monday.by_rate[0].label, "19 %");
    assert_eq!(monday.by_rate[0].gross, dec("213.85"));
    assert_eq!(monday.payments.len(), 3);
    assert_eq!(rows[2].others[0].label, "Geld zwischen Kasse und Bank");
    assert_eq!(rows[2].others[0].amount, dec("-100.00"));
    assert!(ws.closing_gaps().is_empty());
    // Closings are no invoices.
    assert!(ws.invoices(&easy_bizz_app::Filter::default()).is_empty());

    drop(ws);
    let ws = Workspace::open(dir.path(), &keys()).unwrap();
    assert_eq!(ws.closings(None), rows);
    std::fs::remove_dir_all(exports.path()).unwrap();
    let (_, report) = run(ws, &job);
    assert!(report.problem.unwrap().text.contains("nicht erreichbar"));
}

#[test]
fn the_owner_answers_once() {
    let dir = tempfile::tempdir().unwrap();
    let ws = create(dir.path());
    let voucher: Rows = &[
        ("Umsatz", "1", "100,00"),
        ("MehrzweckgutscheinKauf", "5", "25,00"),
    ];
    let mixed: Rows = &[
        ("Umsatz", "1", "50,00"),
        ("Rabatt", "1", "-5,00"),
        ("Umsatz", "6", "10,00"),
        ("MehrzweckgutscheinKauf", "5", "20,00"),
    ];
    let file = export(&[
        ("7", "2026-11-02", voucher, &[("Bar", "Bar", "125,00")]),
        (
            "8",
            "2026-11-03",
            voucher,
            &[("ECKarte", "girocard", "125,00")],
        ),
        ("10", "2026-11-05", mixed, &[("Bar", "Bar", "74,50")]),
        ("11", "2026-11-06", &[("Umsatz", "1", "0,00")], &[]),
    ]);
    // A row of its own total says something is missing: not this one, zero.
    let (ws, report) = read(ws, "november.zip", &file);
    assert_eq!(report.new, 4, "{report:?}");
    let (mut ws, report) = read(ws, "november-2.zip", &file);
    assert_eq!((report.new, report.known), (0, 4));

    let rows = ws.closings(None);
    assert_eq!(rows[0].state, ClosingState::Empty);
    assert_eq!(rows[1].takings, dec("55.00"));
    assert_eq!(rows[1].difference, dec("0.50"));
    let asks: Vec<_> = rows[1].questions.iter().map(|q| q.ask.clone()).collect();
    let kind = Ask::Case("MehrzweckgutscheinKauf".into());
    assert_eq!(asks, [Ask::Sales(6), kind.clone(), Ask::Difference]);
    assert_eq!(rows[1].questions[0].suggested, Some(8100));
    assert_eq!(rows[1].questions[1].suggested, Some(1796));
    assert_eq!(rows[1].questions[1].label, "Gutschein verkauft");
    let gap = &ws.closing_gaps()[0];
    assert_eq!((gap.after, gap.next), (8, 10));

    // The export has to wait for them.
    let november = ws.months().remove(0);
    assert_eq!(november.open_closings.len(), 3);
    assert_eq!(
        ws.export_blockers(NOVEMBER).last().unwrap(),
        "3 Tagesabschlüsse dieses Monats warten noch auf Ihre Prüfung."
    );

    let (monday, thursday) = (rows[3].id, rows[1].id);
    let wrong = ws.confirm_closing(monday, &[(kind.clone(), 1000)], true);
    assert!(matches!(wrong, Err(Error::Invalid(p)) if p[0].field == "accounts.0"));
    let taxed = ws.confirm_closing(monday, &[(kind.clone(), 8400)], true);
    assert!(matches!(taxed, Err(Error::Invalid(_))));
    // Remembered: the next day asks the same and is booked with it.
    let booked = ws.confirm_closing(monday, &[(kind.clone(), 1796)], true);
    assert_eq!(booked.unwrap(), 2);
    let open = ws.confirm_closing(thursday, &[(kind.clone(), 1796)], false);
    assert!(matches!(open, Err(Error::Invalid(p)) if p.len() == 2));
    let answers = [
        (Ask::Sales(6), 8100),
        (kind.clone(), 1796),
        (Ask::Difference, 4900),
    ];
    assert_eq!(ws.confirm_closing(thursday, &answers, false).unwrap(), 1);
    assert!(ws.confirm_closing(thursday, &answers, false).is_err());

    // The till's cash in the books is what it counted.
    let cash: Decimal = ws
        .postings(None)
        .iter()
        .map(|p| match (p.account, p.contra_account, p.side) {
            (1000, _, easy_bizz_app::Side::Soll) | (_, 1000, easy_bizz_app::Side::Haben) => {
                p.amount
            }
            _ => -p.amount,
        })
        .sum();
    assert_eq!(cash, dec("199.50"));

    // Taken back, it asks again with the answer from before, and can be
    // booked anew.
    ws.reopen_closing(monday).unwrap();
    let again = ws.closing(monday).unwrap();
    assert_eq!(again.state, ClosingState::Waiting);
    assert_eq!(again.questions[0].suggested, Some(1796));
    ws.confirm_closing(monday, &[(kind, 1719)], false).unwrap();
    ws.reopen_closing(monday).unwrap();
    ws.set_closing_aside(monday).unwrap();
    assert_eq!(ws.closing(monday).unwrap().state, ClosingState::SetAside);
    assert!(ws.export_blockers(NOVEMBER).is_empty());

    drop(ws);
    let ws = Workspace::open(dir.path(), &keys()).unwrap();
    assert_eq!(ws.closing(monday).unwrap().state, ClosingState::SetAside);
    assert_eq!(ws.closing(rows[0].id).unwrap().state, ClosingState::Empty);
}

#[test]
fn an_export_that_contradicts_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let ws = create(dir.path());
    let sold: Rows = &[("Umsatz", "1", "100,00")];
    let first = export(&[("7", "2026-11-02", sold, &[("Bar", "Bar", "100,00")])]);
    let (ws, _) = read(ws, "a.zip", &first);
    let other = export(&[
        (
            "7",
            "2026-11-02",
            &[("Umsatz", "1", "90,00")],
            &[("Bar", "Bar", "90,00")],
        ),
        ("8", "2026-11-03", &[], &[]),
        ("9", "2026-11-04", &[("Umsatz", "1", "viel")], &[]),
        ("10", "2026-11-05", sold, &[("Bar", "Bar", "100,00")]),
    ]);
    let (ws, report) = read(ws, "b.zip", &other);
    assert_eq!((report.new, report.problem), (1, None));
    assert_eq!(
        report.remarks,
        [
            "Nicht übernommen: Abschluss 7 vom 02.11.2026: Er ist schon mit anderen Zahlen vorhanden. Der vorhandene bleibt unverändert.",
            "Nicht übernommen: Abschluss 8 aus b.zip: Die Angaben sind unvollständig oder nicht lesbar.",
            "Nicht übernommen: Abschluss 9 aus b.zip: Die Angaben sind unvollständig oder nicht lesbar.",
        ]
    );
    assert_eq!(ws.closings(None)[1].takings, dec("100.00"));
    let (_, report) = read(ws, "Bon.pdf", b"%PDF");
    assert_eq!(
        report.remarks,
        ["Nicht übernommen: Bon.pdf: Das ist kein DSFinV-K-Export einer Kasse."]
    );
}

#[test]
fn the_tax_adviser_gets_the_closings() {
    let dir = tempfile::tempdir().unwrap();
    let ws = create(dir.path());
    let sold: Rows = &[("Umsatz", "1", "119,00"), ("Umsatz", "2", "10,70")];
    let paid: Rows = &[("Bar", "Bar", "29,70"), ("ECKarte", "girocard", "100,00")];
    let (mut ws, _) = read(ws, "a.zip", &export(&[("7", "2026-11-02", sold, paid)]));
    let out = tempfile::tempdir().unwrap();
    let record = ws.datev_export(NOVEMBER, out.path()).unwrap();
    assert_eq!((record.postings, record.documents), (3, 1));
    assert_eq!(ws.closings(None)[0].state, ClosingState::Locked);
    let package = std::fs::read(&record.files[2]).unwrap();
    let mut package = zip::ZipArchive::new(Cursor::new(package)).unwrap();
    let names: Vec<String> = package
        .file_names()
        .map(|n| n.unwrap().to_string())
        .collect();
    assert!(names.iter().any(|n| n.ends_with(".txt")), "{names:?}");
    assert!(package.by_index(0).is_ok());

    // A closing for the handed over month is booked in the next one.
    let late = export(&[(
        "8",
        "2026-11-03",
        &[("Umsatz", "1", "10,00")],
        &[("Bar", "Bar", "10,00")],
    )]);
    let (mut ws, report) = read(ws, "b.zip", &late);
    assert_eq!(report.new, 1);
    let row = ws.closings(None).remove(0);
    assert_eq!(row.state, ClosingState::Waiting);
    let december = NaiveDate::from_ymd_opt(2026, 12, 1);
    assert_eq!((row.questions.len(), row.booked_on), (0, december));
    assert!(ws.export_blockers(NOVEMBER).is_empty());
    assert_eq!(ws.confirm_closing(row.id, &[], false).unwrap(), 1);
    assert_eq!(ws.closing(row.id).unwrap().state, ClosingState::Booked);
    // No name from the export is kept.
    assert!(!ws.postings(None).iter().any(|p| p.text.contains("Erika")));
}
