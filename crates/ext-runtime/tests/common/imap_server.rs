//! A small IMAP server over TLS on localhost, for tests: one account, one
//! folder, messages built from parts. It knows only the commands a reader
//! needs, records every line it gets, and can misbehave.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{RootCertStore, ServerConfig, ServerConnection, StreamOwned};

pub const USER: &str = "rechnung@muster.example";
/// Needs quoting and is not ASCII.
pub const PASSWORD: &str = "app \"pässwort\\ 1";

#[derive(Clone, Default)]
pub struct Part {
    /// `type/subtype`.
    pub media_type: String,
    /// The raw `Content-Disposition` line, without its name.
    pub disposition: Option<String>,
    /// 7bit, base64 or quoted-printable.
    pub encoding: String,
    /// The encoded body.
    pub body: Vec<u8>,
    /// The size the structure claims, if it lies.
    pub claimed: Option<usize>,
}

pub fn base64_part(media_type: &str, disposition: &str, bytes: &[u8]) -> Part {
    let mut body = Vec::new();
    for line in B64.encode(bytes).as_bytes().chunks(76) {
        body.extend(line);
        body.extend(b"\r\n");
    }
    Part {
        media_type: media_type.into(),
        disposition: Some(disposition.into()),
        encoding: "base64".into(),
        body,
        claimed: None,
    }
}

pub fn text_part(text: &str) -> Part {
    Part {
        media_type: "text/plain".into(),
        encoding: "7bit".into(),
        body: text.as_bytes().to_vec(),
        ..Part::default()
    }
}

#[derive(Clone, Default)]
pub struct Mail {
    pub uid: u32,
    pub subject: String,
    pub parts: Vec<Part>,
    /// The size the server claims.
    pub size: Option<usize>,
    /// Sent instead of the structure.
    pub structure: Option<String>,
}

#[derive(Clone)]
pub struct Folder {
    /// The name as it goes over the wire.
    pub name: String,
    pub uid_validity: u32,
    pub mails: Vec<Mail>,
    pub capabilities: String,
    /// The UIDs `SEARCH SINCE` leaves out.
    pub old: Vec<u32>,
    /// Closes the connection when this UID's body is asked for.
    pub drop_at: Option<u32>,
}

impl Default for Folder {
    fn default() -> Self {
        Self {
            name: "INBOX".into(),
            uid_validity: 7,
            mails: Vec::new(),
            capabilities: "IMAP4rev1 AUTH=PLAIN".into(),
            old: Vec::new(),
            drop_at: None,
        }
    }
}

pub struct Server {
    pub port: u16,
    /// The authority that signed its certificate.
    pub roots: RootCertStore,
    pub folder: Arc<Mutex<Folder>>,
    /// Every line a client sent.
    pub lines: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Starts with a certificate for `name`.
    pub fn start(name: &str, folder: Folder) -> Self {
        let cert = rcgen::generate_simple_self_signed(vec![name.to_string()]).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
        let config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert.cert.der().clone()], key)
                .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let folder = Arc::new(Mutex::new(folder));
        let lines = Arc::new(Mutex::new(Vec::new()));
        let (f, l) = (folder.clone(), lines.clone());
        std::thread::spawn(move || {
            for tcp in listener.incoming().flatten() {
                let (config, f, l) = (config.clone(), f.clone(), l.clone());
                std::thread::spawn(move || {
                    let tls = ServerConnection::new(config).unwrap();
                    // A client that hangs up is fine.
                    let _ = serve(BufReader::new(StreamOwned::new(tls, tcp)), &f, &l);
                });
            }
        });
        Self {
            port,
            roots,
            folder,
            lines,
        }
    }

    pub fn commands(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }
}

fn serve<S: Read + Write>(
    mut io: BufReader<S>,
    folder: &Mutex<Folder>,
    lines: &Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let say = |io: &mut BufReader<S>, b: &[u8]| {
        io.get_mut().write_all(b)?;
        io.get_mut().flush()
    };
    let read = |io: &mut BufReader<S>| -> std::io::Result<String> {
        let mut l = String::new();
        if io.read_line(&mut l)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let l = l.trim_end_matches(['\r', '\n']).to_string();
        lines.lock().unwrap().push(l.clone());
        Ok(l)
    };
    say(
        &mut io,
        b"* OK [CAPABILITY IMAP4rev1] ready (unbalanced\r\n",
    )?;
    let mut logged_in = false;
    let mut open = false;
    loop {
        let line = read(&mut io)?;
        let f = folder.lock().unwrap().clone();
        let (tag, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let (verb, args) = rest.split_once(' ').unwrap_or((rest, ""));
        match verb {
            "CAPABILITY" => {
                let c = format!("* CAPABILITY {}\r\n{tag} OK done\r\n", f.capabilities);
                say(&mut io, c.as_bytes())?;
            }
            "AUTHENTICATE" => {
                say(&mut io, b"+ \r\n")?;
                let token = read(&mut io)?;
                logged_in = token == B64.encode(format!("\0{USER}\0{PASSWORD}"));
                let answer = if logged_in {
                    format!("{tag} OK in\r\n")
                } else {
                    // Rude: repeats what it got.
                    format!("{tag} NO [AUTHENTICATIONFAILED] wrong: {token}\r\n")
                };
                say(&mut io, answer.as_bytes())?;
            }
            "LOGIN" => {
                // user quoted, password as a literal.
                let n: usize = args
                    .rsplit_once('{')
                    .unwrap()
                    .1
                    .trim_end_matches('}')
                    .parse()
                    .unwrap();
                say(&mut io, b"+ go on\r\n")?;
                let mut pw = vec![0; n];
                io.read_exact(&mut pw)?;
                read(&mut io)?;
                logged_in = args.starts_with(&format!("\"{USER}\" ")) && pw == PASSWORD.as_bytes();
                let a = if logged_in { "OK in" } else { "NO wrong" };
                say(&mut io, format!("{tag} {a}\r\n").as_bytes())?;
            }
            "LOGOUT" => {
                say(&mut io, format!("* BYE\r\n{tag} OK\r\n").as_bytes())?;
                return Ok(());
            }
            "EXAMINE" if logged_in && args == format!("\"{}\"", f.name) => {
                open = true;
                let next = f.mails.iter().map(|m| m.uid).max().unwrap_or(0) + 1;
                let a = format!(
                    "* {} EXISTS\r\n* OK [UIDVALIDITY {}] ok\r\n* OK [UIDNEXT {next}] ok\r\n{tag} OK [READ-ONLY] ok\r\n",
                    f.mails.len(),
                    f.uid_validity
                );
                say(&mut io, a.as_bytes())?;
            }
            "EXAMINE" => say(&mut io, format!("{tag} NO no such folder\r\n").as_bytes())?,
            "UID" if open => {
                let (what, args) = args.split_once(' ').unwrap();
                if what == "SEARCH" {
                    let hit = |m: &&Mail| match args.strip_prefix("UID ") {
                        Some(r) => {
                            let from: u32 = r.trim_end_matches(":*").parse().unwrap();
                            // `n:*` includes the last message, always.
                            m.uid >= from || Some(m.uid) == f.mails.iter().map(|m| m.uid).max()
                        }
                        None => args == "ALL" || !f.old.contains(&m.uid),
                    };
                    let uids: Vec<String> = f
                        .mails
                        .iter()
                        .filter(hit)
                        .map(|m| m.uid.to_string())
                        .collect();
                    let a = format!("* SEARCH {}\r\n{tag} OK\r\n", uids.join(" "));
                    say(&mut io, a.as_bytes())?;
                    continue;
                }
                assert_eq!(what, "FETCH");
                let (set, items) = args.split_once(' ').unwrap();
                for uid in set.split(',').map(|u| u.parse::<u32>().unwrap()) {
                    let Some(m) = f.mails.iter().find(|m| m.uid == uid) else {
                        continue;
                    };
                    if items.starts_with("(UID BODY.PEEK[")
                        && !items.contains("MIME")
                        && !items.contains("HEADER")
                        && f.drop_at == Some(uid)
                    {
                        return Ok(());
                    }
                    say(&mut io, &fetch(m, items))?;
                    // Unrelated news in between.
                    say(&mut io, b"* 1 FETCH (FLAGS (\\Seen))\r\n")?;
                }
                say(&mut io, format!("{tag} OK\r\n").as_bytes())?;
            }
            _ => say(&mut io, format!("{tag} BAD {verb}\r\n").as_bytes())?,
        }
    }
}

fn mime(p: &Part) -> String {
    let mut h = format!(
        "Content-Type: {}\r\nContent-Transfer-Encoding: {}\r\n",
        p.media_type, p.encoding
    );
    if let Some(d) = &p.disposition {
        h.push_str(&format!("Content-Disposition: {d}\r\n"));
    }
    h + "\r\n"
}

fn structure(m: &Mail) -> String {
    if let Some(s) = &m.structure {
        return s.clone();
    }
    let leaf = |p: &Part| {
        let (t, s) = p.media_type.split_once('/').unwrap();
        let s = s.split(';').next().unwrap();
        let lines = if t == "text" { " 1" } else { "" };
        let disposition = match &p.disposition {
            Some(_) => r#" NIL ("ATTACHMENT" ("FILENAME" "see the header"))"#,
            None => "",
        };
        format!(
            "(\"{t}\" \"{s}\" NIL NIL NIL \"{}\" {}{lines}{disposition})",
            p.encoding,
            p.claimed.unwrap_or(p.body.len())
        )
    };
    match m.parts.as_slice() {
        [one] => leaf(one),
        many => format!("({} \"MIXED\")", many.iter().map(leaf).collect::<String>()),
    }
}

fn fetch(m: &Mail, items: &str) -> Vec<u8> {
    let mut out = format!("* 9 FETCH (UID {}", m.uid).into_bytes();
    let size = m
        .size
        .unwrap_or_else(|| m.parts.iter().map(|p| p.body.len() + 200).sum());
    let items = &items[1..items.len() - 1];
    if items.contains("RFC822.SIZE") {
        out.extend(format!(" RFC822.SIZE {size}").bytes());
    }
    if items.contains("BODYSTRUCTURE") {
        out.extend(format!(" BODYSTRUCTURE {}", structure(m)).bytes());
    }
    for section in items.split("BODY.PEEK[").skip(1) {
        let section = section.split(']').next().unwrap();
        let single = m.parts.len() == 1;
        let body = if section.starts_with("HEADER.FIELDS (SUBJECT") {
            format!(
                "Subject: {}\r\nDate: Thu, 5 Nov 2026 10:30:00 +0100\r\n\r\n",
                m.subject
            )
            .into_bytes()
        } else if section.starts_with("HEADER.FIELDS (CONTENT-TYPE") {
            assert!(single, "{section}");
            mime(&m.parts[0]).into_bytes()
        } else if let Some(n) = section.strip_suffix(".MIME") {
            assert!(!single, "{section}");
            mime(&m.parts[n.parse::<usize>().unwrap() - 1]).into_bytes()
        } else {
            m.parts[section.parse::<usize>().unwrap() - 1].body.clone()
        };
        out.extend(format!(" BODY[{section}] {{{}}}\r\n", body.len()).bytes());
        out.extend(body);
    }
    out.extend(b")\r\n");
    out
}
