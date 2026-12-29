//! Sending an issued invoice: the real SMTP client against a small mail
//! server in this process.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::JoinHandle;

use base64::Engine as _;
use easy_bizz_app::{
    Customer, Draft, DraftLine, Error, FixedKeyStore, InvoiceId, Letter, NetOutbox, SmtpAccount,
    Workspace,
};
use mail_parser::MessageParser;
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};

const USER: &str = "laden@example.org";
const PASSWORD: &str = "app pässwort 1";

fn keys() -> FixedKeyStore {
    FixedKeyStore::new([7; 32])
}

/// What the server saw of one connection.
#[derive(Debug, Default)]
struct Seen {
    /// The commands before encryption.
    plain: Vec<String>,
    commands: Vec<String>,
    mail: Vec<u8>,
}

struct Server {
    account: SmtpAccount,
    outbox: NetOutbox,
    seen: JoinHandle<Seen>,
}

/// Serves one connection. On port 587 it starts unencrypted and offers
/// STARTTLS only if told to.
fn serve(port: u16, starttls: bool) -> Server {
    let made = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let key = PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    let address = if port == 0 { "127.0.0.1" } else { "0.0.0.0" };
    let listener = TcpListener::bind((address, port)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = std::thread::spawn(move || {
        let mut seen = Seen::default();
        let (mut tcp, _) = listener.accept().unwrap();
        if port == 587 && !greet_plain(&mut tcp, starttls, &mut seen) {
            return seen;
        }
        let tls = ServerConnection::new(Arc::new(config)).unwrap();
        talk(StreamOwned::new(tls, tcp), port != 587, &mut seen);
        seen
    });
    Server {
        account: SmtpAccount {
            server: format!("localhost:{port}"),
            username: USER.into(),
        },
        outbox: NetOutbox::with_root(made.cert.pem().as_bytes()).unwrap(),
        seen,
    }
}

/// Until STARTTLS; whether it came to that.
fn greet_plain(tcp: &mut TcpStream, starttls: bool, seen: &mut Seen) -> bool {
    tcp.write_all(b"220 test\r\n").unwrap();
    let mut lines = BufReader::new(tcp.try_clone().unwrap());
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line).unwrap_or(0) == 0 {
            return false;
        }
        seen.plain.push(line.trim().to_owned());
        let answer: &[u8] = match line.split_whitespace().next().unwrap() {
            "EHLO" if starttls => b"250-test\r\n250 STARTTLS\r\n",
            "STARTTLS" => b"220 go\r\n",
            _ => b"250 test\r\n",
        };
        tcp.write_all(answer).unwrap();
        if line.starts_with("STARTTLS") {
            return true;
        }
    }
}

fn talk(stream: impl Read + Write, greet: bool, seen: &mut Seen) {
    let mut stream = BufReader::new(stream);
    // A client that does not trust the certificate is gone by now.
    if greet && stream.get_mut().write_all(b"220 test\r\n").is_err() {
        return;
    }
    let login = format!("\0{USER}\0{PASSWORD}");
    let login = base64::engine::general_purpose::STANDARD.encode(login);
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let line = line.trim().to_owned();
        let answer = match line.split_whitespace().next().unwrap_or("") {
            "EHLO" => "250-test\r\n250 AUTH PLAIN",
            "AUTH" if line == format!("AUTH PLAIN {login}") => "235 ok",
            "AUTH" => "535 5.7.8 authentication failed",
            "RCPT" if line.contains("niemand@") => "550 5.1.1 no such user",
            "DATA" => {
                stream.get_mut().write_all(b"354 go\r\n").unwrap();
                while !seen.mail.ends_with(b"\r\n.\r\n") {
                    stream.read_until(b'\n', &mut seen.mail).unwrap();
                }
                "250 taken"
            }
            "QUIT" => "221 bye",
            _ => "250 ok",
        };
        let kept = if line.starts_with("AUTH") {
            "AUTH"
        } else {
            &line
        };
        seen.commands.push(kept.to_owned());
        if write!(stream.get_mut(), "{answer}\r\n").is_err() || line == "QUIT" {
            return;
        }
    }
}

fn shop(dir: &tempfile::TempDir) -> (Workspace, InvoiceId) {
    let mut ws = Workspace::create(dir.path(), &keys()).unwrap();
    let mut settings = ws.settings().clone();
    let c = &mut settings.company;
    c.name = "Blumen Müller".into();
    c.street = "Musterweg 1".into();
    c.post_code = "10115".into();
    c.city = "Berlin".into();
    c.vat_id = "DE123456789".into();
    c.iban = "DE02120300000000202051".into();
    c.email = "info@example.org".into();
    ws.set_settings(settings).unwrap();
    let draft = Draft {
        customer: Customer {
            name: "Café Muster".into(),
            street: "Beispielstraße 2".into(),
            post_code: "10117".into(),
            city: "Berlin".into(),
            ..Customer::default()
        },
        delivery_date: "2026-12-01".parse().ok(),
        lines: vec![DraftLine {
            name: "Tischgesteck".into(),
            price: 25.into(),
            ..DraftLine::default()
        }],
        ..Draft::default()
    };
    let draft = ws.save_draft(draft).unwrap();
    let id = ws.issue(draft).unwrap();
    (ws, id)
}

fn letter(to: &str) -> Letter {
    Letter {
        to: to.into(),
        subject: "Rechnung für Dezember".into(),
        text: "Schöne Grüße".into(),
    }
}

#[test]
fn an_invoice_goes_out_unchanged_and_is_noted() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ws, id) = shop(&dir);
    assert!(matches!(
        ws.send_job(id, &letter("kunde@example.org")),
        Err(Error::Refused(_))
    ));
    let server = serve(0, false);
    ws.set_smtp_account(&server.account, PASSWORD).unwrap();
    let job = ws.send_job(id, &letter("kunde@example.org")).unwrap();
    assert!(!format!("{job:?}").contains(PASSWORD));
    let sent = job.run(&server.outbox).unwrap();
    ws.sent(&job, sent).unwrap();

    let seen = server.seen.join().unwrap();
    let mail = seen.mail.strip_suffix(b".\r\n").unwrap();
    let mail = MessageParser::default().parse(mail).unwrap();
    assert_eq!(mail.subject(), Some("Rechnung für Dezember"));
    let from = mail.from().unwrap().first().unwrap();
    assert_eq!(from.address(), Some(USER));
    assert_eq!(from.name(), Some("Blumen Müller"));
    let reply = mail.reply_to().unwrap().first().unwrap();
    assert_eq!(reply.address(), Some("info@example.org"));
    assert_eq!(mail.body_text(0).unwrap().trim(), "Schöne Grüße");
    let file = mail.attachments().next().unwrap();
    let detail = ws.invoice(id).unwrap();
    assert_eq!(file.attachment_name(), Some(detail.file.name.as_str()));
    assert_eq!(file.decoded().into_owned(), ws.original(id).unwrap());

    // Kept over a restart, and the customer's address is known now.
    drop(ws);
    let ws = Workspace::open(dir.path(), &keys()).unwrap();
    assert_eq!(ws.last_sent(id).unwrap().to, "kunde@example.org");
    assert_eq!(ws.customers()[0].email, "kunde@example.org");
    assert_eq!(ws.smtp_account(), Some(&server.account));
}

#[test]
fn what_the_server_refuses_is_said_and_not_noted() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ws, id) = shop(&dir);
    let says = |r: Result<_, Error>, words: &str| match r {
        Err(Error::Mail { text, .. }) => assert!(text.contains(words), "{text}"),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("it worked"),
    };
    for (password, to, words) in [
        ("falsch", "kunde@example.org", "Anmeldung"),
        (PASSWORD, "niemand@example.org", "Adresse"),
        (
            PASSWORD,
            "kunde@example.org, niemand@example.org",
            "Adresse",
        ),
    ] {
        let server = serve(0, false);
        ws.set_smtp_account(&server.account, password).unwrap();
        let job = ws.send_job(id, &letter(to)).unwrap();
        says(job.run(&server.outbox), words);
        assert!(server.seen.join().unwrap().mail.is_empty());
    }
    // A certificate nobody vouches for: not even the login goes out.
    let server = serve(0, false);
    ws.set_smtp_account(&server.account, PASSWORD).unwrap();
    let job = ws.send_job(id, &letter("kunde@example.org")).unwrap();
    assert!(job.run(&NetOutbox::default()).is_err());
    assert!(server.seen.join().unwrap().commands.is_empty());
    assert!(ws.last_sent(id).is_none());
}

#[test]
fn the_password_stays_with_its_server() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ws, _) = shop(&dir);
    let account = |server: &str| SmtpAccount {
        server: server.into(),
        username: USER.into(),
    };
    let typed = account(" SMTP.example.org ");
    let (stored, password) = ws.complete_smtp_account(&typed, PASSWORD).unwrap();
    assert_eq!(stored, account("smtp.example.org"));
    ws.set_smtp_account(&stored, &password).unwrap();
    let (_, again) = ws.complete_smtp_account(&typed, "").unwrap();
    assert_eq!(again, PASSWORD);
    let other = ws.complete_smtp_account(&account("smtp.example.net"), "");
    assert!(matches!(other, Err(Error::Invalid(p)) if p[0].field == "password"));
    ws.remove_smtp_account().unwrap();
    assert!(ws.smtp_account().is_none());
    assert!(ws.complete_smtp_account(&typed, "").is_err());
}

#[test]
#[ignore = "listens on port 587, which Linux keeps for root"]
fn port_587_is_encrypted_or_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ws, id) = shop(&dir);
    for offered in [true, false] {
        let server = serve(587, offered);
        ws.set_smtp_account(&server.account, PASSWORD).unwrap();
        let job = ws.send_job(id, &letter("kunde@example.org")).unwrap();
        assert_eq!(job.run(&server.outbox).is_ok(), offered);
        let seen = server.seen.join().unwrap();
        assert!(seen.plain.iter().all(|l| !l.starts_with("AUTH")));
        assert_eq!(!seen.mail.is_empty(), offered);
    }
}

#[test]
fn a_cancelled_invoice_does_not_go_out_but_its_cancellation_does() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ws, id) = shop(&dir);
    let server = serve(0, false);
    ws.set_smtp_account(&server.account, PASSWORD).unwrap();
    let storno = ws.cancel(id).unwrap();
    let letter = letter("kunde@example.org");
    assert!(matches!(ws.send_job(id, &letter), Err(Error::Refused(_))));
    assert!(ws.send_job(storno, &letter).is_ok());
}
