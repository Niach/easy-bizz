//! The real mail transport: a small read-only IMAP client (RFC 3501) over
//! implicit TLS.
//!
//! - The connection is TLS from the first byte (port 993); there is no
//!   `STARTTLS` and no plain-text mode to fall back to. Certificates are
//!   checked against the Mozilla root store, as for `http_fetch`.
//! - The only commands it can send are `CAPABILITY`, `AUTHENTICATE PLAIN` /
//!   `LOGIN`, `EXAMINE` (opens the folder read only), `UID SEARCH`,
//!   `UID FETCH` with `BODY.PEEK` (sets no `\Seen` flag) and `LOGOUT`.
//! - It downloads the MIME structure first, then only the parts that are
//!   XML or PDF; a mail's text never leaves the server.
//! - The server's answers are bounded: line and literal sizes, nesting, the
//!   time of the whole call.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use mail_parser::MessageParser;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use super::wire::{self, Leaf, Piece, Value};
use super::{
    Kind, MailBatch, MailError, MailMessage, MailRequest, MailTransport, Skipped, one_line,
};

/// A line of a fetch response (a structure, headers).
const MAX_LINE: usize = 1 << 20;
/// The line of a search response: every UID of the folder.
const MAX_SEARCH_LINE: usize = 8 << 20;
/// Headers of one part or message.
const MAX_HEADERS: usize = 256 << 10;
/// Attachments downloaded from one message.
const MAX_ATTACHMENTS: usize = 50;
/// Messages whose structure is asked for at once.
const CHUNK: usize = 50;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// IMAP over TLS.
pub struct NetMail {
    config: Arc<ClientConfig>,
}

impl Default for NetMail {
    fn default() -> Self {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Self::with_roots(roots)
    }
}

impl NetMail {
    /// Trusts these certificate authorities instead of the Mozilla ones
    /// (tests with a local server). The certificate is always checked.
    ///
    /// # Panics
    ///
    /// Never: the built-in crypto provider supports the default TLS versions.
    #[must_use]
    pub fn with_roots(roots: RootCertStore) -> Self {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("ring supports TLS 1.2 and 1.3")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Self {
            config: Arc::new(config),
        }
    }
}

impl MailTransport for NetMail {
    fn fetch(&mut self, req: &MailRequest) -> Result<MailBatch, MailError> {
        let start = Instant::now();
        let tcp = connect(req, start + req.timeout)?;
        let name = ServerName::try_from(req.host.clone())
            .map_err(|_| MailError(format!("{} is not a host name", req.host)))?;
        let tls = ClientConnection::new(self.config.clone(), name)
            .map_err(|e| MailError(format!("TLS: {e}")))?;
        let mut s = Session {
            io: BufReader::new(StreamOwned::new(tls, tcp)),
            tag: 0,
            host: req.host.clone(),
        };
        s.login(req)?;
        let batch = s.batch(req, start + req.timeout / 2);
        // Courtesy only; the server's goodbye does not matter.
        let _ = s.send(b"Z LOGOUT\r\n");
        batch
    }
}

/// A TCP stream whose every read and write ends at the deadline.
struct Timed {
    tcp: TcpStream,
    deadline: Instant,
}

impl Timed {
    fn left(&self) -> std::io::Result<Option<Duration>> {
        match self.deadline.checked_duration_since(Instant::now()) {
            Some(d) if !d.is_zero() => Ok(Some(d)),
            _ => Err(ErrorKind::TimedOut.into()),
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.tcp.set_read_timeout(self.left()?)?;
        self.tcp.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tcp.set_write_timeout(self.left()?)?;
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

fn connect(req: &MailRequest, deadline: Instant) -> Result<Timed, MailError> {
    let addrs = (req.host.as_str(), req.port)
        .to_socket_addrs()
        .map_err(|e| MailError(format!("{} not found: {e}", req.host)))?;
    let mut why = "no address".to_string();
    for a in addrs {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&a, left.min(CONNECT_TIMEOUT)) {
            Ok(tcp) => return Ok(Timed { tcp, deadline }),
            Err(e) => why = e.to_string(),
        }
    }
    Err(MailError(format!(
        "cannot connect to {}:{}: {why}",
        req.host, req.port
    )))
}

/// Where `UID FETCH` values of one message are collected.
type Items = BTreeMap<String, Value>;

/// An untagged response.
enum Untagged {
    /// `OK`, `NO`, `BAD`, `BYE`: free text.
    Status(String),
    /// Data that parsed.
    Data(Vec<Value>),
    /// Data over the size limit.
    Dropped,
}

/// Why a command did not succeed.
enum Refused {
    /// The server said `NO` or `BAD`; the connection goes on.
    No(String),
    /// The connection is over.
    Broken(MailError),
}

struct Session<S: Read + Write> {
    io: BufReader<S>,
    tag: u32,
    host: String,
}

impl<S: Read + Write> Session<S> {
    fn broken(&self, e: &std::io::Error) -> MailError {
        MailError(match e.kind() {
            ErrorKind::TimedOut | ErrorKind::WouldBlock => {
                format!("{} did not answer in time", self.host)
            }
            ErrorKind::UnexpectedEof => format!("{} closed the connection", self.host),
            _ => format!("{}: {e}", self.host),
        })
    }

    fn send(&mut self, bytes: &[u8]) -> Result<(), MailError> {
        let io = self.io.get_mut();
        io.write_all(bytes)
            .and_then(|()| io.flush())
            .map_err(|e| self.broken(&e))
    }

    /// One line without its end. A line over `max` bytes is read to its end
    /// and dropped, all but its last bytes (they may announce a literal):
    /// then the flag is true.
    fn line_or_tail(&mut self, max: usize) -> Result<(Vec<u8>, bool), MailError> {
        let mut line = Vec::new();
        let mut dropped = false;
        loop {
            let before = line.len();
            (&mut self.io)
                .take((max + 1 - before) as u64)
                .read_until(b'\n', &mut line)
                .map_err(|e| self.broken(&e))?;
            if line.last() == Some(&b'\n') {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok((line, dropped));
            }
            if line.len() <= max {
                return Err(MailError(format!("{} closed the connection", self.host)));
            }
            line.drain(..line.len() - 64);
            dropped = true;
        }
    }

    fn line(&mut self) -> Result<Vec<u8>, MailError> {
        match self.line_or_tail(MAX_LINE)? {
            (line, false) => Ok(line),
            (_, true) => Err(MailError(format!(
                "{} sent a longer answer than allowed",
                self.host
            ))),
        }
    }

    /// One response: lines of up to `max_line` bytes and literals of up to
    /// `max_literals` bytes together. A larger one is read to its end and
    /// dropped (`None`): one oversized mail must not end the connection, or
    /// it would stop the intake for good.
    fn response(
        &mut self,
        max_line: usize,
        max_literals: usize,
    ) -> Result<Option<Vec<Piece>>, MailError> {
        let mut pieces = Vec::new();
        let (mut lines, mut literals) = (0, 0);
        let mut dropped = false;
        loop {
            let (mut line, cut) = self.line_or_tail(max_line)?;
            lines += line.len();
            dropped |= cut || lines > max_line;
            let size = literal_size(&line);
            if size.is_some() {
                line.truncate(line.iter().rposition(|b| *b == b'{').unwrap_or(0));
            }
            if dropped {
                pieces.clear();
            } else {
                pieces.push(Piece::Text(line));
            }
            let Some(n) = size else {
                return Ok((!dropped).then_some(pieces));
            };
            if n > u64::from(u32::MAX) {
                return Err(MailError(format!("{} does not speak IMAP", self.host)));
            }
            literals += n;
            dropped |= literals > max_literals as u64;
            let mut body = Vec::new();
            let mut source = (&mut self.io).take(n);
            let got = if dropped {
                std::io::copy(&mut source, &mut std::io::sink())
            } else {
                source.read_to_end(&mut body).map(|n| n as u64)
            }
            .map_err(|e| self.broken(&e))?;
            if got < n {
                return Err(MailError(format!("{} closed the connection", self.host)));
            }
            if !dropped {
                pieces.push(Piece::Literal(body));
            }
        }
    }

    fn next_tag(&mut self) -> String {
        self.tag += 1;
        format!("A{}", self.tag)
    }

    /// Sends a command and reads up to its tagged answer.
    fn command(
        &mut self,
        command: &str,
        max_line: usize,
        max_literals: usize,
        on: &mut dyn FnMut(Untagged),
    ) -> Result<(), Refused> {
        let tag = self.next_tag();
        self.send(format!("{tag} {command}\r\n").as_bytes())
            .map_err(Refused::Broken)?;
        self.finish(&tag, max_line, max_literals, on)
    }

    fn finish(
        &mut self,
        tag: &str,
        max_line: usize,
        max_literals: usize,
        on: &mut dyn FnMut(Untagged),
    ) -> Result<(), Refused> {
        loop {
            let mut pieces = self
                .response(max_line, max_literals)
                .map_err(Refused::Broken)?;
            let Some(Piece::Text(first)) = pieces.as_mut().and_then(|p| p.first_mut()) else {
                on(Untagged::Dropped);
                continue;
            };
            if let Some(rest) = first.strip_prefix(b"* ") {
                let word = rest.split(|b| *b == b' ').next().unwrap_or_default();
                if [&b"OK"[..], b"NO", b"BAD", b"BYE", b"PREAUTH"]
                    .iter()
                    .any(|w| word.eq_ignore_ascii_case(w))
                {
                    on(Untagged::Status(String::from_utf8_lossy(rest).into_owned()));
                } else {
                    *first = rest.to_vec();
                    if let Some(v) = pieces.and_then(wire::parse) {
                        on(Untagged::Data(v));
                    }
                }
                continue;
            }
            let text = String::from_utf8_lossy(first).into_owned();
            let Some(rest) = text.strip_prefix(tag).and_then(|r| r.strip_prefix(' ')) else {
                return Err(Refused::Broken(MailError(format!(
                    "{} does not speak IMAP",
                    self.host
                ))));
            };
            return match rest.split_once(' ').unwrap_or((rest, "")) {
                (w, _) if w.eq_ignore_ascii_case("OK") => Ok(()),
                (_, why) => Err(Refused::No(one_line(why, 200))),
            };
        }
    }

    /// The server's greeting and the login. A refusal never repeats what was
    /// sent.
    fn login(&mut self, req: &MailRequest) -> Result<(), MailError> {
        for (what, v) in [("user name", &req.username), ("password", &req.password)] {
            if v.is_empty() || v.contains(['\0', '\r', '\n']) {
                return Err(MailError(format!(
                    "the {what} is empty or has a line break"
                )));
            }
        }
        // The TLS handshake happens on this first read.
        let greeting = self.line()?;
        if !greeting
            .get(..4)
            .is_some_and(|g| g.eq_ignore_ascii_case(b"* OK"))
        {
            return Err(MailError(format!(
                "{} refused the connection: {}",
                self.host,
                one_line(&String::from_utf8_lossy(&greeting), 200)
            )));
        }
        let mut caps = Vec::new();
        self.command("CAPABILITY", MAX_LINE, 0, &mut |u| {
            if let Untagged::Data(v) = u
                && v.first().and_then(Value::text).as_deref() == Some("CAPABILITY")
            {
                caps.extend(v.iter().filter_map(Value::text).map(|c| c.to_uppercase()));
            }
        })
        .map_err(|e| self.refused(e, "CAPABILITY"))?;
        let has = |c: &str| caps.iter().any(|x| x == c);
        let token = B64.encode(format!("\0{}\0{}", req.username, req.password));
        let result = if has("AUTH=PLAIN") {
            let tag = self.next_tag();
            self.send(format!("{tag} AUTHENTICATE PLAIN\r\n").as_bytes())?;
            let go = self.line()?;
            if go.first() == Some(&b'+') {
                self.send(format!("{token}\r\n").as_bytes())?;
                self.finish(&tag, MAX_LINE, MAX_HEADERS, &mut |_| {})
            } else {
                Err(Refused::No(String::from_utf8_lossy(&go).into_owned()))
            }
        } else if has("LOGINDISABLED") {
            return Err(MailError(format!(
                "{} does not take a user name and password (OAuth only?); this is not supported",
                self.host
            )));
        } else {
            self.plain_login(req)
        };
        result.map_err(|e| match e {
            Refused::No(why) => {
                let why = why
                    .replace(&token, "[redacted]")
                    .replace(&req.password, "[redacted]");
                MailError(format!(
                    "{} refused the login: {} (many providers need an app password; OAuth sign-in is not supported)",
                    self.host,
                    one_line(&why, 200)
                ))
            }
            Refused::Broken(e) => e,
        })
    }

    fn plain_login(&mut self, req: &MailRequest) -> Result<(), Refused> {
        let tag = self.next_tag();
        let mut out = format!("{tag} LOGIN").into_bytes();
        for s in [&req.username, &req.password] {
            out.push(b' ');
            if s.bytes().all(|b| (0x20..0x7F).contains(&b)) {
                out.extend(quoted(s).into_bytes());
            } else {
                out.extend(format!("{{{}}}\r\n", s.len()).into_bytes());
                self.send(&out).map_err(Refused::Broken)?;
                let go = self.line().map_err(Refused::Broken)?;
                if go.first() != Some(&b'+') {
                    return Err(Refused::No(String::from_utf8_lossy(&go).into_owned()));
                }
                out = s.clone().into_bytes();
            }
        }
        out.extend(b"\r\n");
        self.send(&out).map_err(Refused::Broken)?;
        self.finish(&tag, MAX_LINE, MAX_HEADERS, &mut |_| {})
    }

    fn refused(&self, e: Refused, what: &str) -> MailError {
        match e {
            Refused::No(why) => MailError(format!("{} refused {what}: {why}", self.host)),
            Refused::Broken(e) => e,
        }
    }

    fn batch(&mut self, req: &MailRequest, soft: Instant) -> Result<MailBatch, MailError> {
        let (mut validity, mut next) = (None, None);
        self.command(
            &format!("EXAMINE {}", quoted(&utf7(&req.folder))),
            MAX_LINE,
            0,
            &mut |u| {
                if let Untagged::Status(s) = u {
                    validity = code(&s, "UIDVALIDITY").or(validity);
                    next = code(&s, "UIDNEXT").or(next);
                }
            },
        )
        .map_err(|e| self.refused(e, &format!("to open the folder {}", req.folder)))?;
        let uid_validity = validity.ok_or_else(|| {
            MailError(format!(
                "{} gives no UIDVALIDITY for {}",
                self.host, req.folder
            ))
        })?;
        let after = req
            .after
            .filter(|p| p.uid_validity == uid_validity)
            .map(|p| p.uid);
        let criteria = match (after, req.start_date) {
            (Some(u32::MAX), _) => None,
            (Some(u), _) => Some(format!("UID {}:*", u + 1)),
            (None, Some(d)) => Some(format!("SINCE {}", d.format("%-d-%b-%Y"))),
            (None, None) => Some("ALL".into()),
        };
        let mut uids = Vec::new();
        let mut too_many = false;
        if let Some(c) = criteria {
            self.command(
                &format!("UID SEARCH {c}"),
                MAX_SEARCH_LINE,
                0,
                &mut |u| match u {
                    Untagged::Data(v)
                        if v.first().and_then(Value::text).as_deref() == Some("SEARCH") =>
                    {
                        uids.extend(v[1..].iter().filter_map(Value::number));
                    }
                    Untagged::Dropped => too_many = true,
                    _ => {}
                },
            )
            .map_err(|e| self.refused(e, "the search"))?;
        }
        if too_many {
            return Err(MailError(format!(
                "{} holds too many messages: use a folder of its own for invoices",
                req.folder
            )));
        }
        // `n:*` always names the last message, even an old one.
        uids.retain(|u| *u > after.unwrap_or(0));
        uids.sort_unstable();
        uids.dedup();

        let mut b = MailBatch {
            uid_validity,
            last_uid: after.unwrap_or(0),
            pending: uids.len(),
            messages: Vec::new(),
        };
        if let Err(e) = self.messages(req, soft, &uids, &mut b) {
            // What is done is done: the next call continues after it and
            // meets the error first.
            if b.pending == uids.len() {
                return Err(e);
            }
        }
        if b.pending == 0 {
            // Everything up to here is done, also what the search left out.
            b.last_uid = b.last_uid.max(next.unwrap_or(1).saturating_sub(1));
        }
        Ok(b)
    }

    fn messages(
        &mut self,
        req: &MailRequest,
        soft: Instant,
        uids: &[u32],
        b: &mut MailBatch,
    ) -> Result<(), MailError> {
        let mut bytes = 0;
        for chunk in uids.chunks(CHUNK) {
            let mut found = self.describe(chunk)?;
            for uid in chunk {
                // At least one message per call, so every call gets further.
                let full = b.messages.len() >= req.limits.messages
                    || bytes >= req.limits.batch_bytes
                    || Instant::now() >= soft;
                if full && b.pending < uids.len() {
                    return Ok(());
                }
                let items = match found.remove(uid) {
                    Some(items) => Some(items),
                    None => self.describe(&[*uid])?.remove(uid),
                };
                let message = match items {
                    Some(items) => self.message(*uid, items, req)?,
                    None => self.undescribed(*uid)?,
                };
                if let Some(m) = message {
                    bytes += m
                        .attachments
                        .iter()
                        .filter_map(|a| a.content.as_ref().ok())
                        .map(Vec::len)
                        .sum::<usize>();
                    b.messages.push(m);
                }
                b.last_uid = *uid;
                b.pending -= 1;
            }
        }
        Ok(())
    }

    /// `UID FETCH`: the items by name (upper case), per message.
    fn fetch(
        &mut self,
        uids: &str,
        items: &str,
        max_literals: usize,
    ) -> Result<BTreeMap<u32, Items>, Refused> {
        let mut out: BTreeMap<u32, Items> = BTreeMap::new();
        self.command(
            &format!("UID FETCH {uids} ({items})"),
            MAX_LINE,
            max_literals,
            &mut |u| {
                let Untagged::Data(v) = u else { return };
                let mut v = v.into_iter().skip(1);
                if v.next().and_then(|w| w.text()).as_deref() != Some("FETCH") {
                    return;
                }
                let Some(Value::List(l)) = v.next() else {
                    return;
                };
                let mut got = Items::new();
                let mut l = l.into_iter();
                while let (Some(k), Some(v)) = (l.next(), l.next()) {
                    if let Some(k) = k.text() {
                        // Some servers quote the header names in a section.
                        got.insert(k.to_ascii_uppercase().replace('"', ""), v);
                    }
                }
                if let Some(uid) = got.get("UID").and_then(Value::number) {
                    out.entry(uid).or_default().extend(got);
                }
            },
        )?;
        Ok(out)
    }

    /// Size, structure and the two headers of some messages.
    fn describe(&mut self, uids: &[u32]) -> Result<BTreeMap<u32, Items>, MailError> {
        let set: Vec<String> = uids.iter().map(u32::to_string).collect();
        self.fetch(
            &set.join(","),
            &format!("UID RFC822.SIZE BODYSTRUCTURE BODY.PEEK[{ABOUT}]"),
            MAX_HEADERS,
        )
        .or_else(|e| match e {
            // One message the server cannot describe must not hide the rest.
            Refused::No(_) => Ok(BTreeMap::new()),
            Refused::Broken(e) => Err(e),
        })
    }

    /// A message missing from the description: gone, or one the server
    /// cannot describe, which a person should know about.
    fn undescribed(&mut self, uid: u32) -> Result<Option<MailMessage>, MailError> {
        let items = match self.fetch(&uid.to_string(), "UID", 0) {
            Ok(mut f) => f.remove(&uid),
            Err(Refused::No(_)) => None,
            Err(Refused::Broken(e)) => return Err(e),
        };
        Ok(items.map(|_| MailMessage {
            uid,
            skipped: Some(Skipped::Unreadable),
            ..MailMessage::default()
        }))
    }

    /// The XML and PDF attachments of a message; `None` if it has none.
    fn message(
        &mut self,
        uid: u32,
        mut items: Items,
        req: &MailRequest,
    ) -> Result<Option<MailMessage>, MailError> {
        let about = items
            .remove(&section(ABOUT))
            .and_then(Value::into_bytes)
            .unwrap_or_default();
        let about = header_block(about);
        let parsed = MessageParser::new().parse_headers(&about);
        let headers = parsed.as_ref().map(mail_parser::Message::headers);
        let mut m = MailMessage {
            uid,
            subject: one_line(
                headers
                    .as_ref()
                    .and_then(mail_parser::Headers::subject)
                    .unwrap_or_default(),
                200,
            ),
            date: headers
                .as_ref()
                .and_then(mail_parser::Headers::date)
                .map(|d| d.to_rfc3339()),
            ..MailMessage::default()
        };
        let Some(leaves) = items.get("BODYSTRUCTURE").and_then(wire::leaves) else {
            m.skipped = Some(Skipped::Unreadable);
            return Ok(Some(m));
        };
        let leaves: Vec<Leaf> = leaves.into_iter().filter(worth_a_look).collect();
        let Some(wanted) = self.wanted(uid, &leaves)? else {
            m.skipped = Some(Skipped::Unreadable);
            return Ok(Some(m));
        };
        if wanted.is_empty() {
            return Ok(None);
        }
        let size = items.get("RFC822.SIZE").and_then(Value::number);
        if size.unwrap_or(0) as usize > req.limits.message_bytes {
            m.skipped = Some(Skipped::TooLarge);
            return Ok(Some(m));
        }
        let mut encoded = 0;
        for (i, w) in wanted.into_iter().enumerate() {
            // The parts together are never more than the message.
            encoded = w.leaf.size.saturating_add(encoded);
            let content = if i >= MAX_ATTACHMENTS {
                Err(Skipped::TooMany)
            } else if encoded > req.limits.message_bytes {
                Err(Skipped::TooLarge)
            } else {
                self.download(uid, &w, req)?
            };
            m.attachments.push(w.kind.attachment(
                w.filename.as_deref(),
                content,
                req.limits.attachment_bytes,
            ));
        }
        Ok(Some(m))
    }

    /// The parts that are XML or PDF, by their own MIME headers; `None` if
    /// the server does not deliver those.
    fn wanted(&mut self, uid: u32, leaves: &[Leaf]) -> Result<Option<Vec<Wanted>>, MailError> {
        let mut out = Vec::new();
        for some in leaves.chunks(CHUNK) {
            let ask: Vec<String> = some
                .iter()
                .map(|l| format!("BODY.PEEK[{}]", l.headers))
                .collect();
            let mut got = match self.fetch(
                &uid.to_string(),
                &format!("UID {}", ask.join(" ")),
                MAX_HEADERS * 4,
            ) {
                Ok(mut f) => f.remove(&uid).unwrap_or_default(),
                Err(Refused::No(_)) => Items::new(),
                Err(Refused::Broken(e)) => return Err(e),
            };
            for l in some {
                let Some(headers) = got
                    .remove(&section(&l.headers))
                    .and_then(Value::into_bytes)
                    .map(header_block)
                else {
                    return Ok(None);
                };
                let parsed = MessageParser::new().parse_headers(&headers);
                let filename = parsed
                    .as_ref()
                    .and_then(|p| p.root_part().attachment_name())
                    .map(str::to_string);
                if let Some(kind) = Kind::of(filename.as_deref(), &l.media_type) {
                    out.push(Wanted {
                        leaf: l.clone(),
                        kind,
                        filename,
                        headers,
                    });
                }
            }
        }
        Ok(Some(out))
    }

    /// One part, transfer-decoded, its character set untouched.
    fn download(
        &mut self,
        uid: u32,
        w: &Wanted,
        req: &MailRequest,
    ) -> Result<Result<Vec<u8>, Skipped>, MailError> {
        // Quoted-printable, the longest encoding, needs up to 3 bytes for 1.
        if w.leaf.size > req.limits.attachment_bytes.saturating_mul(3) {
            return Ok(Err(Skipped::TooLarge));
        }
        let mut items = match self.fetch(
            &uid.to_string(),
            &format!("UID BODY.PEEK[{}]", w.leaf.body),
            req.limits.message_bytes,
        ) {
            Ok(mut f) => f.remove(&uid).unwrap_or_default(),
            Err(Refused::No(_)) => Items::new(),
            Err(Refused::Broken(e)) => return Err(e),
        };
        let Some(body) = items
            .remove(&section(&w.leaf.body))
            .and_then(Value::into_bytes)
        else {
            return Ok(Err(Skipped::Unreadable));
        };
        let mut entity = w.headers.clone();
        entity.extend(body);
        Ok(MessageParser::new()
            .parse_headers(&entity)
            .map(|p| p.root_part().decoded().into_owned())
            .ok_or(Skipped::Unreadable))
    }
}

/// A part to download.
struct Wanted {
    leaf: Leaf,
    kind: Kind,
    filename: Option<String>,
    headers: Vec<u8>,
}

const ABOUT: &str = "HEADER.FIELDS (SUBJECT DATE)";

/// The name a fetched section comes back under.
fn section(s: &str) -> String {
    format!("BODY[{}]", s.to_ascii_uppercase())
}

/// A header block that ends with its empty line.
fn header_block(mut h: Vec<u8>) -> Vec<u8> {
    while h.last().is_some_and(|b| matches!(b, b'\r' | b'\n')) {
        h.pop();
    }
    h.extend(b"\r\n\r\n");
    h
}

/// Whether a part's own headers may make it XML or PDF. Leaves out pictures,
/// sound, film and the text of the mail.
fn worth_a_look(l: &Leaf) -> bool {
    let main = l.media_type.split('/').next().unwrap_or_default();
    match main {
        "image" | "audio" | "video" => false,
        "text" => l.named || l.media_type == "text/xml",
        _ => true,
    }
}

/// `n` of a line that ends in `{n}`.
fn literal_size(line: &[u8]) -> Option<u64> {
    let inner = line.strip_suffix(b"}")?;
    let open = inner.iter().rposition(|b| *b == b'{')?;
    let digits = &inner[open + 1..];
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // A number beyond u64 is as good as too large.
    Some(
        std::str::from_utf8(digits)
            .ok()?
            .parse()
            .unwrap_or(u64::MAX),
    )
}

/// The number of a response code such as `[UIDVALIDITY 3]`.
fn code(status: &str, name: &str) -> Option<u32> {
    let (_, rest) = status.split_once('[')?;
    let (inner, _) = rest.split_once(']')?;
    let (key, value) = inner.split_once(' ')?;
    key.eq_ignore_ascii_case(name)
        .then(|| value.trim().parse().ok())
        .flatten()
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A folder name in IMAP's modified UTF-7 (RFC 3501, section 5.1.3).
fn utf7(name: &str) -> String {
    let mut out = String::new();
    let mut wide: Vec<u8> = Vec::new();
    let flush = |wide: &mut Vec<u8>, out: &mut String| {
        if !wide.is_empty() {
            let b = B64.encode(&*wide);
            out.push('&');
            out.push_str(&b.trim_end_matches('=').replace('/', ","));
            out.push('-');
            wide.clear();
        }
    };
    for c in name.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut wide, &mut out);
            out.push(c);
            if c == '&' {
                out.push('-');
            }
        } else {
            let mut units = [0; 2];
            for u in c.encode_utf16(&mut units) {
                wide.extend(u.to_be_bytes());
            }
        }
    }
    flush(&mut wide, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_encoded() {
        assert_eq!(utf7("INBOX/Rechnungen"), "INBOX/Rechnungen");
        assert_eq!(utf7("Entwürfe"), "Entw&APw-rfe");
        assert_eq!(utf7("A & B"), "A &- B");
        // RFC 3501, section 5.1.3.
        assert_eq!(
            utf7("~peter/mail/台北/日本語"),
            "~peter/mail/&U,BTFw-/&ZeVnLIqe-"
        );
        assert_eq!(quoted(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn literals_and_codes() {
        assert_eq!(literal_size(b"* 1 FETCH (BODY[1] {12}"), Some(12));
        assert_eq!(literal_size(b"x {99999999999999999999999}"), Some(u64::MAX));
        assert_eq!(literal_size(b"x {}"), None);
        assert_eq!(literal_size(b"x {1a}"), None);
        assert_eq!(code("OK [UIDVALIDITY 42] ok", "UIDVALIDITY"), Some(42));
        assert_eq!(code("OK no code", "UIDVALIDITY"), None);
    }
}
