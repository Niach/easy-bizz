//! The mailbox extension over a workspace: added, set up, fetched, removed.
//! The mail server is a stand-in; `ext-runtime` tests the real client.

use std::cell::RefCell;
use std::path::PathBuf;

use chrono::{TimeDelta, Utc};
use easy_bizz_app::mail::{
    MailAttachment, MailBatch, MailError, MailMessage, MailRequest, MailTransport,
};
use easy_bizz_app::{
    Error, Extension, Fetched, Filter, FixedKeyStore, MailAccount, Runner, Workspace,
};

const IMAP: &str = "easybizz.intake.imap";
const PDF: &[u8] = b"%PDF-1.4\nsynthetic\n%%EOF\n";

fn keys() -> FixedKeyStore {
    FixedKeyStore::new([7; 32])
}

fn invoice(number: u32) -> Vec<u8> {
    let file = format!("imap-intake/fixtures/imap/rechnung-2026-{number}.xml");
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/extensions");
    std::fs::read(folder.join(file)).unwrap()
}

/// One attachment per message, or the same error every time.
#[derive(Default)]
struct Mailbox {
    files: Vec<(&'static str, Vec<u8>)>,
    error: Option<&'static str>,
    asked: Vec<MailRequest>,
}

impl MailTransport for Mailbox {
    fn fetch(&mut self, request: &MailRequest) -> Result<MailBatch, MailError> {
        self.asked.push(request.clone());
        if let Some(e) = self.error {
            return Err(MailError(e.into()));
        }
        let after = request.after.map_or(0, |p| p.uid);
        let messages = (1u32..)
            .zip(&self.files)
            .filter(|(uid, _)| *uid > after)
            .map(|(uid, (name, bytes))| MailMessage {
                uid,
                subject: format!("Rechnung {uid}"),
                date: None,
                skipped: None,
                attachments: vec![MailAttachment {
                    filename: (*name).into(),
                    media_type: if name.ends_with(".pdf") {
                        "application/pdf"
                    } else {
                        "application/xml"
                    },
                    content: Ok(bytes.clone()),
                }],
            })
            .collect();
        Ok(MailBatch {
            uid_validity: 1,
            messages,
            last_uid: self.files.len().try_into().unwrap(),
            pending: 0,
        })
    }
}

fn account() -> MailAccount {
    MailAccount {
        server: " IMAP.example.org ".into(),
        folder: "INBOX".into(),
        username: "laden@example.org".into(),
    }
}

fn create(dir: &tempfile::TempDir) -> Workspace {
    let mut ws = Workspace::create(dir.path(), &keys()).unwrap();
    let mut s = ws.settings().clone();
    s.company.name = "Muster GmbH".into();
    ws.set_settings(s).unwrap();
    ws
}

fn imap(ws: &Workspace) -> Extension {
    let mut all = ws.extensions().unwrap();
    all.retain(|e| e.id == IMAP);
    all.remove(0)
}

fn fetch(ws: Workspace, mailbox: &mut Mailbox) -> (Workspace, Fetched) {
    let job = ws.fetch_job(IMAP).unwrap();
    let ws = RefCell::new(ws);
    let report = job.run(&Runner::InProcess, mailbox, &|f| f(&mut ws.borrow_mut()));
    let mut ws = ws.into_inner();
    ws.fetched(&job, &report).unwrap();
    (ws, report)
}

fn fields(e: Error) -> Vec<String> {
    match e {
        Error::Invalid(problems) => problems.into_iter().map(|p| p.field).collect(),
        e => panic!("{e}"),
    }
}

#[test]
fn a_mailbox_is_set_up_and_fetched_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(&dir);
    let offer = imap(&ws);
    assert!(!offer.added && offer.account.is_none());
    assert!(ws.set_mail_account(IMAP, &account(), "geheim").is_err());
    ws.add_extension(IMAP).unwrap();
    assert!(ws.fetch_job(IMAP).is_err());
    assert!(ws.due_fetches(Utc::now()).is_empty());
    ws.set_mail_account(IMAP, &account(), "geheim").unwrap();
    assert_eq!(ws.due_fetches(Utc::now()), [IMAP]);

    // Known from the list already: not a second time.
    ws.import_bytes("101.xml", invoice(101)).unwrap();
    let mut mailbox = Mailbox {
        files: vec![
            ("rechnung-101.xml", invoice(101)),
            ("rechnung-102.xml", invoice(102)),
            ("bericht.xml", b"<feedback/>".to_vec()),
        ],
        ..Mailbox::default()
    };
    let (ws, report) = fetch(ws, &mut mailbox);
    assert_eq!(report.problem, None);
    assert_eq!(report.new, 1);
    assert_eq!(ws.invoices(&Filter::default()).len(), 2);
    let asked = &mailbox.asked[0];
    assert_eq!((asked.host.as_str(), asked.port), ("imap.example.org", 993));
    assert_eq!(asked.username, "laden@example.org");
    assert_eq!(asked.password, "geheim");

    // Closed and opened again: the account is there and the next fetch goes
    // on where this one stopped.
    drop(ws);
    let ws = Workspace::open(dir.path(), &keys()).unwrap();
    let e = imap(&ws);
    assert_eq!(
        e.account,
        Some(MailAccount {
            server: "imap.example.org".into(),
            ..account()
        })
    );
    assert_eq!(e.last, Some(report));
    assert!(ws.due_fetches(Utc::now()).is_empty());
    assert_eq!(ws.due_fetches(Utc::now() + TimeDelta::minutes(31)), [IMAP]);
    let books = ws.invoices(&Filter::default());
    mailbox.files.push(("ohne-daten.pdf", PDF.to_vec()));
    let (ws, report) = fetch(ws, &mut mailbox);
    assert_eq!(report.new, 1);
    assert_eq!(mailbox.asked.last().unwrap().after.unwrap().uid, 3);
    assert_eq!(ws.invoices(&Filter::default()).len(), books.len() + 1);
}

#[test]
fn a_stored_password_stays_with_its_server() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(&dir);
    ws.add_extension(IMAP).unwrap();
    let empty = ws.set_mail_account(IMAP, &MailAccount::default(), "");
    let wrong = fields(empty.unwrap_err());
    assert_eq!(wrong, ["server", "folder", "username", "password"]);
    for server in ["laden@example.org", "imap.example.org:143", "imap example"] {
        let account = MailAccount {
            server: server.into(),
            ..account()
        };
        let refused = ws.set_mail_account(IMAP, &account, "geheim").unwrap_err();
        assert_eq!(fields(refused), ["server"], "{server}");
    }
    ws.set_mail_account(IMAP, &account(), "geheim").unwrap();
    // Another folder of the same account needs no password again.
    let folder = MailAccount {
        folder: "Rechnungen".into(),
        ..account()
    };
    ws.set_mail_account(IMAP, &folder, "").unwrap();
    let elsewhere = MailAccount {
        server: "imap.example.com".into(),
        ..account()
    };
    let refused = ws.set_mail_account(IMAP, &elsewhere, "").unwrap_err();
    assert_eq!(fields(refused), ["password"]);
    let mut mailbox = Mailbox::default();
    let (_, report) = fetch(ws, &mut mailbox);
    assert_eq!(report.problem, None);
    assert_eq!(mailbox.asked[0].folder, "Rechnungen");
    assert_eq!(mailbox.asked[0].password, "geheim");
}

#[test]
fn a_refused_login_is_not_tried_again_on_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(&dir);
    ws.add_extension(IMAP).unwrap();
    ws.set_mail_account(IMAP, &account(), "falsch").unwrap();
    let mut mailbox = Mailbox {
        error: Some("imap.example.org refused the login: no"),
        ..Mailbox::default()
    };
    let (ws, report) = fetch(ws, &mut mailbox);
    let problem = report.problem.unwrap();
    assert!(problem.text.starts_with("Die Anmeldung wurde abgelehnt."));
    let later = Utc::now() + TimeDelta::days(1);
    assert!(ws.due_fetches(later).is_empty());

    mailbox.error = Some("cannot connect to imap.example.org:993: refused");
    let (mut ws, report) = fetch(ws, &mut mailbox);
    assert!(!report.problem.unwrap().permanent);
    assert_eq!(ws.due_fetches(later), [IMAP]);

    ws.remove_extension(IMAP).unwrap();
    let e = imap(&ws);
    assert!(!e.added && e.account.is_none() && e.last.is_none());
    assert!(ws.fetch_job(IMAP).is_err());
    // Added again, it starts from nothing: the password is gone.
    ws.add_extension(IMAP).unwrap();
    let refused = ws.set_mail_account(IMAP, &account(), "").unwrap_err();
    assert_eq!(fields(refused), ["password"]);
}

#[test]
fn a_fetch_ends_when_the_extension_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = create(&dir);
    ws.add_extension(IMAP).unwrap();
    ws.set_mail_account(IMAP, &account(), "geheim").unwrap();
    let job = ws.fetch_job(IMAP).unwrap();
    ws.remove_extension(IMAP).unwrap();
    let ws = RefCell::new(ws);
    let mut mailbox = Mailbox::default();
    let report = job.run(&Runner::InProcess, &mut mailbox, &|f| {
        f(&mut ws.borrow_mut())
    });
    assert!(report.problem.is_some());
    assert!(mailbox.asked.is_empty());
    let mut ws = ws.into_inner();
    ws.fetched(&job, &report).unwrap();
    assert_eq!(imap(&ws).last, None);
}
