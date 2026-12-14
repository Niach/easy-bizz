//! `imap_fetch` against a local IMAP server over TLS: what is read, what is
//! refused, what a hostile mail or server can do. Never a real mailbox.

mod common;
#[path = "common/imap_server.rs"]
mod imap_server;

use std::path::PathBuf;
use std::time::Duration;

use common::{Bench, Postings};
use ext_runtime::host::{HostSide, Trace};
use ext_runtime::mail::{
    MailBatch, MailError, MailLimits, MailRequest, MailTransport, NetMail, Position, Skipped,
};
use ext_runtime::package::Package;
use ext_runtime::rpc::{Done, Job};
use ext_runtime::{Failure, Limits};
use imap_server::{Folder, Mail, PASSWORD, Part, Server, USER, base64_part, text_part};
use intake::{Intake, MailboxGrant, Manifest};
use serde_json::{Value, json};
use vault::{Ports, TypeRegistry, Vault};

const PDF: &[u8] = b"%PDF-1.4\nsynthetic\n%%EOF\n";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn invoice() -> Vec<u8> {
    std::fs::read(
        root().join("examples/extensions/imap-intake/fixtures/imap/rechnung-2026-101.xml"),
    )
    .unwrap()
}

fn mail(uid: u32, subject: &str, parts: Vec<Part>) -> Mail {
    Mail {
        uid,
        subject: subject.into(),
        parts,
        ..Mail::default()
    }
}

fn pdf(uid: u32) -> Mail {
    let name = format!("attachment; filename=\"r{uid}.pdf\"");
    mail(
        uid,
        "Rechnung",
        vec![text_part("hi"), base64_part("application/pdf", &name, PDF)],
    )
}

fn folder(mails: Vec<Mail>) -> Folder {
    Folder {
        mails,
        ..Folder::default()
    }
}

fn request(s: &Server) -> MailRequest {
    MailRequest {
        host: "localhost".into(),
        port: s.port,
        folder: "INBOX".into(),
        username: USER.into(),
        password: PASSWORD.into(),
        after: None,
        start_date: None,
        limits: MailLimits {
            messages: 50,
            message_bytes: 1 << 20,
            attachment_bytes: 64 << 10,
            batch_bytes: 1 << 20,
        },
        timeout: Duration::from_secs(10),
    }
}

fn fetch(s: &Server, req: &MailRequest) -> Result<MailBatch, MailError> {
    NetMail::with_roots(s.roots.clone()).fetch(req)
}

/// The only commands a reader may send.
fn assert_read_only(s: &Server) {
    let mut after_auth = false;
    for l in s.commands() {
        if std::mem::replace(&mut after_auth, l.ends_with("AUTHENTICATE PLAIN")) {
            continue;
        }
        let rest = l.split_once(' ').map_or("", |(_, r)| r);
        let ok = [
            "CAPABILITY",
            "AUTHENTICATE PLAIN",
            "EXAMINE ",
            "UID SEARCH ",
            "UID FETCH ",
            "LOGOUT",
        ]
        .iter()
        .any(|c| rest.starts_with(c));
        assert!(ok, "sent {l}");
        assert!(!rest.contains("BODY["), "would mark as read: {l}");
    }
}

#[test]
fn attachments_arrive_decoded_and_nothing_else_is_downloaded() {
    let latin1 = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\r\n<a>=E4</a>=\r\n".to_vec();
    let s = Server::start(
        "localhost",
        folder(vec![
            // A single part, its name in RFC 2231 pieces.
            mail(
                3,
                "=?UTF-8?Q?Rechnung_f=C3=BCr?= November",
                vec![base64_part(
                    "application/octet-stream",
                    "attachment; filename*0*=utf-8''R%C3%A4; filename*1*=der.pdf",
                    PDF,
                )],
            ),
            mail(4, "only text", vec![text_part("SECRET TEXT")]),
            mail(
                9,
                "three",
                vec![
                    text_part("SECRET TEXT"),
                    base64_part("image/png", "inline; filename=\"logo.png\"", b"PNG"),
                    base64_part(
                        "application/octet-stream",
                        "attachment; filename=\"a.docx\"",
                        b"PK",
                    ),
                    Part {
                        media_type: "text/xml; charset=iso-8859-1".into(),
                        disposition: Some("attachment; filename=\"../x/inv.xml\"".into()),
                        encoding: "quoted-printable".into(),
                        body: latin1,
                        claimed: None,
                    },
                ],
            ),
        ]),
    );
    let b = fetch(&s, &request(&s)).unwrap();
    assert_eq!((b.uid_validity, b.last_uid, b.pending), (7, 9, 0));
    assert_eq!(b.messages.len(), 2);
    let first = &b.messages[0];
    assert_eq!(first.uid, 3);
    assert_eq!(first.subject, "Rechnung für November");
    assert_eq!(first.date.as_deref(), Some("2026-11-05T10:30:00+01:00"));
    assert_eq!(first.attachments[0].filename, "Räder.pdf");
    assert_eq!(first.attachments[0].content, Ok(PDF.to_vec()));
    // Transfer-decoded, but the invoice's own encoding is left alone.
    let [xml] = b.messages[1].attachments.as_slice() else {
        panic!("{:?}", b.messages[1].attachments);
    };
    assert_eq!(xml.filename, "inv.xml");
    assert_eq!(xml.media_type, "application/xml");
    assert_eq!(
        xml.content,
        Ok(b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\r\n<a>\xE4</a>".to_vec())
    );
    assert_read_only(&s);
    // Only the two attachments' bodies were asked for.
    let bodies: Vec<_> = s
        .commands()
        .into_iter()
        .filter(|l| l.contains("(UID BODY.PEEK[") && !l.contains("MIME") && !l.contains("HEADER"))
        .collect();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
}

#[test]
fn the_cursor_continues_and_a_new_uidvalidity_starts_over() {
    let s = Server::start("localhost", folder(vec![pdf(1), pdf(2), pdf(5)]));
    let mut req = request(&s);
    req.limits.messages = 2;
    let b = fetch(&s, &req).unwrap();
    assert_eq!((b.messages.len(), b.last_uid, b.pending), (2, 2, 1));
    let at = |uid| {
        Some(Position {
            uid_validity: 7,
            uid,
        })
    };
    req.after = at(2);
    let b = fetch(&s, &req).unwrap();
    assert_eq!((b.messages.len(), b.last_uid, b.pending), (1, 5, 0));
    // `UID 6:*` names message 5 again; it is not new.
    req.after = at(5);
    let b = fetch(&s, &req).unwrap();
    assert_eq!((b.messages.len(), b.last_uid, b.pending), (0, 5, 0));

    s.folder.lock().unwrap().uid_validity = 8;
    let b = fetch(&s, &req).unwrap();
    assert_eq!((b.uid_validity, b.messages.len()), (8, 2));
}

#[test]
fn the_start_date_leaves_old_mail_out_for_good() {
    let mut f = folder(vec![pdf(1), pdf(2)]);
    f.old = vec![1, 2];
    let s = Server::start("localhost", f);
    let mut req = request(&s);
    req.start_date = Some("2026-08-01".parse().unwrap());
    let b = fetch(&s, &req).unwrap();
    assert!(s.commands().iter().any(|l| l.contains("SINCE 1-Aug-2026")));
    // The cursor is behind them, so the next run does not fetch them.
    assert_eq!((b.messages.len(), b.last_uid, b.pending), (0, 2, 0));
}

#[test]
fn limits_skip_one_mail_not_the_rest() {
    let big = base64_part(
        "application/pdf",
        "attachment; filename=\"big.pdf\"",
        &[PDF, &vec![b' '; 100 << 10]].concat(),
    );
    let mut huge = pdf(2);
    huge.size = Some(2 << 20);
    let mut liar = pdf(4);
    liar.parts[1] = Part {
        claimed: Some(10),
        ..base64_part(
            "application/pdf",
            "attachment; filename=\"liar.pdf\"",
            &vec![b'x'; 2 << 20],
        )
    };
    liar.size = Some(500);
    let mut many = pdf(5);
    for _ in 0..60 {
        many.parts.push(many.parts[1].clone());
    }
    let mut subject = pdf(6);
    subject.subject = "x".repeat(600 << 10);
    let mut nested = pdf(7);
    nested.structure = Some("(".repeat(50_000) + &*")".repeat(50_000));
    let mut long = pdf(8);
    long.structure = Some(format!("(\"TEXT\" \"{}\")", "x".repeat(2 << 20)));
    let exe = mail(
        9,
        "exe",
        vec![base64_part(
            "application/pdf",
            "attachment; filename=\"r.pdf\"",
            b"MZ",
        )],
    );
    let s = Server::start(
        "localhost",
        folder(vec![
            mail(1, "big", vec![big]),
            huge,
            liar,
            many,
            subject,
            nested,
            long,
            exe,
            pdf(10),
        ]),
    );
    let b = fetch(&s, &request(&s)).unwrap();
    assert_eq!((b.last_uid, b.pending), (10, 0));
    let m = |uid| b.messages.iter().find(|m| m.uid == uid).unwrap();
    assert_eq!(m(1).attachments[0].content, Err(Skipped::TooLarge));
    assert_eq!(m(2).skipped, Some(Skipped::TooLarge));
    assert!(m(2).attachments.is_empty());
    // More than any message may hold: read past, never kept.
    assert_eq!(m(4).attachments[0].content, Err(Skipped::Unreadable));
    let got: Vec<_> = m(5).attachments.iter().map(|a| a.content.is_ok()).collect();
    assert_eq!(got.iter().filter(|ok| **ok).count(), 50);
    assert_eq!(m(5).attachments[60].content, Err(Skipped::TooMany));
    for uid in [6, 7, 8] {
        assert_eq!(m(uid).skipped, Some(Skipped::Unreadable), "{uid}");
    }
    assert_eq!(m(9).attachments[0].content, Err(Skipped::WrongContent));
    assert_eq!(m(10).attachments[0].content, Ok(PDF.to_vec()));
}

#[test]
fn a_lost_connection_keeps_what_was_done() {
    let mut f = folder(vec![pdf(1), pdf(2)]);
    f.drop_at = Some(2);
    let s = Server::start("localhost", f);
    let mut req = request(&s);
    let b = fetch(&s, &req).unwrap();
    assert_eq!((b.messages.len(), b.last_uid, b.pending), (1, 1, 1));
    req.after = Some(Position {
        uid_validity: 7,
        uid: 1,
    });
    let e = fetch(&s, &req).unwrap_err();
    assert!(e.0.contains("closed the connection"), "{}", e.0);
}

#[test]
fn the_certificate_is_checked() {
    // Not signed by anybody we trust.
    let s = Server::start("localhost", folder(vec![pdf(1)]));
    let e = NetMail::default().fetch(&request(&s)).unwrap_err();
    assert!(e.0.contains("certificate"), "{}", e.0);
    // For another host.
    let other = Server::start("imap.other.example", folder(vec![pdf(1)]));
    let e = fetch(&other, &request(&other)).unwrap_err();
    assert!(e.0.contains("certificate"), "{}", e.0);
    for s in [s, other] {
        assert!(s.commands().is_empty(), "nothing was sent");
    }
}

#[test]
fn a_server_without_tls_never_sees_the_login() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = std::thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        tcp.write_all(b"* OK IMAP4rev1 plain text welcome\r\n")
            .unwrap();
        tcp.set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut got = Vec::new();
        let _ = tcp.read_to_end(&mut got);
        got
    });
    let s = Server::start("localhost", Folder::default());
    let mut req = request(&s);
    req.port = port;
    assert!(fetch(&s, &req).is_err());
    let got = seen.join().unwrap();
    assert_eq!(got.first(), Some(&0x16), "only a TLS handshake");
    let text = String::from_utf8_lossy(&got);
    assert!(!text.contains(USER) && !text.contains("LOGIN"));
}

#[test]
fn a_refused_login_does_not_repeat_the_password() {
    let s = Server::start("localhost", folder(vec![pdf(1)]));
    let mut req = request(&s);
    req.password = "wrong-secret".into();
    let e = fetch(&s, &req).unwrap_err().0;
    assert!(e.contains("refused the login"), "{e}");
    assert!(
        e.contains("app password") && e.contains("[redacted]"),
        "{e}"
    );
    use base64::Engine as _;
    let token = base64::engine::general_purpose::STANDARD.encode(format!("\0{USER}\0wrong-secret"));
    assert!(!e.contains("wrong-secret") && !e.contains(&token), "{e}");
    // A line break cannot smuggle a command.
    req.password = "x\r\nA9 DELETE INBOX".into();
    let before = s.commands().len();
    assert!(fetch(&s, &req).is_err());
    assert_eq!(s.commands().len(), before);
}

#[test]
fn login_works_without_auth_plain_and_folders_are_encoded() {
    let mut f = folder(vec![pdf(1)]);
    f.capabilities = "IMAP4rev1".into();
    f.name = "B&APw-ro/Rechnungen".into();
    let s = Server::start("localhost", f);
    let mut req = request(&s);
    req.folder = "Büro/Rechnungen".into();
    assert_eq!(fetch(&s, &req).unwrap().messages.len(), 1);
    req.folder = "Nirgends".into();
    let e = fetch(&s, &req).unwrap_err().0;
    assert!(e.contains("Nirgends"), "{e}");

    s.folder.lock().unwrap().capabilities = "IMAP4rev1 LOGINDISABLED AUTH=XOAUTH2".into();
    let e = fetch(&s, &req).unwrap_err().0;
    assert!(e.contains("OAuth"), "{e}");
}

#[test]
fn a_silent_server_ends_in_time() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let s = Server::start("localhost", Folder::default());
    let mut req = request(&s);
    req.port = listener.local_addr().unwrap().port();
    req.timeout = Duration::from_millis(300);
    let start = std::time::Instant::now();
    let e = fetch(&s, &req).unwrap_err().0;
    assert!(e.contains("in time"), "{e}");
    assert!(start.elapsed() < Duration::from_secs(5));
}

/// The shipped extension in a vault, its mailbox granted on `s`.
fn extension(s: &Server) -> (Bench, Package) {
    let types = TypeRegistry::builtin();
    let pkg = Package::load(&root().join("examples/extensions/imap-intake"), &types).unwrap();
    let mut v = Vault::create(
        types,
        Ports::in_memory(),
        Box::new(vault::keys::AeadKeyWrap::generate("o")),
        "O",
    )
    .unwrap();
    let shop = v.create_business_space("Muster GmbH", &[]).unwrap();
    let postings = Postings::default();
    let mut intake =
        Intake::new(v, intake::bundled::pipeline()).with_posting(Box::new(postings.clone()));
    let id = pkg.manifest.id.clone();
    intake.install(pkg.manifest.clone(), shop).unwrap();
    intake
        .set_credential(&id, "username", USER.as_bytes())
        .unwrap();
    intake
        .set_credential(&id, "password", PASSWORD.as_bytes())
        .unwrap();
    let grant = MailboxGrant::new(&format!("localhost:{}", s.port), "INBOX").unwrap();
    intake.set_mailbox(&id, "invoices", grant).unwrap();
    let b = Bench {
        intake,
        postings,
        id,
        folder: tempfile::tempdir().unwrap(),
    };
    (b, pkg)
}

fn run(b: &mut Bench, s: &Server, script: &str) -> (Result<Done, Failure>, Trace) {
    let types = TypeRegistry::builtin();
    let mut http = ext_runtime::http::NoNetwork;
    let mut net = NetMail::with_roots(s.roots.clone());
    let mut run = b.intake.run(&b.id).unwrap();
    let limits = Limits::default();
    let mut host = HostSide::new(&mut run, &types, &mut http, limits).with_mail(&mut net);
    let job = Job {
        script: script.into(),
        entry: "main.rhai".into(),
        context: json!({ "extension": b.id, "trigger": "schedule", "now": "2026-11-08T06:00:00Z" }),
        limits,
    };
    let out = common::worker().run(&job, &mut host);
    (out, host.trace)
}

#[test]
fn the_extension_imports_a_mailbox_once() {
    let xml = base64_part(
        "application/xml",
        "attachment; filename=\"rechnung.xml\"",
        &invoice(),
    );
    let s = Server::start(
        "localhost",
        folder(vec![
            mail(1, "Rechnung", vec![text_part("hi"), xml]),
            pdf(2),
        ]),
    );
    let (mut b, pkg) = extension(&s);
    let r = run(&mut b, &s, &pkg.script);
    let v = common::value(&r);
    assert_eq!((&v["filed"], &v["inbox"]), (&json!(1), &json!(1)), "{v}");
    let originals: Vec<_> = b
        .intake
        .vault()
        .documents()
        .map(|d| b.intake.vault().original(d.guid).unwrap())
        .collect();
    assert!(originals.contains(&invoice()) && originals.contains(&PDF.to_vec()));

    // Nothing new; then a new mail; then everything again from the start.
    assert_eq!(
        common::value(&run(&mut b, &s, &pkg.script)),
        json!({ "skipped": 0 })
    );
    s.folder.lock().unwrap().mails.push(mail(
        3,
        "Rechnung",
        vec![base64_part(
            "application/pdf",
            "attachment; filename=\"neu.pdf\"",
            b"%PDF-1.4 new",
        )],
    ));
    assert_eq!(common::value(&run(&mut b, &s, &pkg.script))["inbox"], 1);
    b.intake = b
        .intake
        .with_cursors(Box::new(intake::cursor::MemoryCursors::default()));
    assert_eq!(common::value(&run(&mut b, &s, &pkg.script))["existing"], 3);
    assert_eq!(b.intake.vault().documents().count(), 3);
    assert_read_only(&s);
}

#[test]
fn the_script_never_holds_the_password_and_cannot_choose_a_server() {
    let s = Server::start("localhost", folder(vec![]));
    let other = Server::start("localhost", folder(vec![pdf(1)]));
    let (mut b, _) = extension(&s);
    let script = r#"
fn kind(f) { let r = "allowed"; try { f.call(); } catch (e) { r = e.kind; } r }
fn run(ctx) {
    let u = credential("username");
    let p = credential("password");
    log("info", `login ${u} ${p}`);
    let r = #{
        server: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: p, server: "imaps://localhost:PORT" })),
        origin: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: p, origin: "imaps://localhost:PORT" })),
        folder: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: p, folder: "Private" })),
        slot: kind(|| imap_fetch(#{ mailbox: "imaps://localhost:PORT", username: u, password: p })),
        literal: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: "guess" })),
        other_slot: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: u })),
        wrapped: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: "x" + p })),
        forged: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: "{{credential:password#9}}" })),
        cursor: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: p, after: "1 LOGOUT" })),
        date: kind(|| imap_fetch(#{ mailbox: "invoices", username: u, password: p, start_date: "1-Jan-2026 DELETED" })),
        http: kind(|| http_fetch(#{ url: "https://localhost:PORT/", body: p })),
        handle: p,
        granted: imap_fetch(#{ mailbox: "invoices", username: u, password: p }).messages.len()
    };
    r
}"#
    .replace("PORT", &other.port.to_string());
    let r = run(&mut b, &s, &script);
    let v = common::value(&r);
    for k in [
        "server",
        "origin",
        "folder",
        "literal",
        "other_slot",
        "wrapped",
        "cursor",
        "date",
    ] {
        assert_eq!(v[k], "invalid_argument", "{k}");
    }
    for k in ["slot", "forged", "http"] {
        assert_eq!(v[k], "permission_denied", "{k}");
    }
    assert_eq!(v["granted"], 0);
    assert!(other.commands().is_empty(), "only the granted server");
    let all = format!("{v} {:?}", r.1);
    assert!(
        !all.contains(PASSWORD) && !all.contains("pässwort"),
        "{all}"
    );
}

#[test]
fn without_a_grant_or_with_another_declared_server_there_is_no_mail() {
    let s = Server::start("localhost", folder(vec![pdf(1)]));
    let (mut b, pkg) = extension(&s);
    b.intake.clear_mailbox(&b.id.clone(), "invoices");
    let (out, _) = run(&mut b, &s, &pkg.script);
    let f = out.unwrap_err();
    assert_eq!(f.error.map(|k| k.name()), Some("missing_mailbox"));
    assert!(f.message.contains("Settings"), "{}", f.message);
    assert!(s.commands().is_empty());

    // A manifest cannot grant itself a server.
    let mut m: Value = serde_json::to_value(&pkg.manifest).unwrap();
    m["id"] = json!("example.intake.mail");
    m["mailboxes"][0]["origin"] = json!(format!("imaps://localhost:{}", s.port));
    let types = TypeRegistry::builtin();
    let m = Manifest::parse(&m.to_string(), &types).unwrap();
    let shop = b.intake.vault().spaces().next().unwrap().id;
    b.id = m.id.clone();
    b.intake.install(m, shop).unwrap();
    for slot in ["username", "password"] {
        b.intake.set_credential(&b.id, slot, b"x").unwrap();
    }
    let (out, _) = run(&mut b, &s, &pkg.script);
    let f = out.unwrap_err();
    assert_eq!(f.error.map(|k| k.name()), Some("missing_mailbox"));
    assert!(s.commands().is_empty());
}

/// Against a real server, started by `tests/dovecot.sh` with a generated
/// certificate and synthetic mails. Run by hand: it needs a container.
#[test]
#[ignore = "needs tests/dovecot.sh"]
fn a_real_server_speaks_the_same() {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let port = std::env::var("IMAP_TEST_PORT").expect("set by dovecot.sh");
    let ca = std::env::var("IMAP_TEST_CA").expect("set by dovecot.sh");
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_file(ca).unwrap())
        .unwrap();
    let mut req = request(&Server::start("localhost", Folder::default()));
    req.port = port.parse().unwrap();
    req.folder = "Büro".into();
    req.limits.messages = 2;
    let mut net = NetMail::with_roots(roots);
    let mut names = Vec::new();
    loop {
        let b = net.fetch(&req).unwrap();
        for m in &b.messages {
            assert_eq!(m.skipped, None);
            for a in &m.attachments {
                let bytes = a.content.as_ref().unwrap();
                names.push(format!("{} {} {}", m.subject, a.filename, bytes.len()));
            }
        }
        req.after = Some(Position {
            uid_validity: b.uid_validity,
            uid: b.last_uid,
        });
        if b.pending == 0 {
            break;
        }
    }
    let xml = invoice().len();
    assert_eq!(
        names,
        [
            format!("Einzeln für uns rechnung.xml {xml}"),
            format!("Gemischt Räder.pdf {}", PDF.len()),
            format!("Weitergeleitet innen.pdf {}", PDF.len()),
            format!("Weitergeleitet einzeln.xml {xml}"),
        ]
    );
    req.password = "wrong".into();
    let e = net.fetch(&req).unwrap_err().0;
    assert!(e.contains("refused the login"), "{e}");
}
