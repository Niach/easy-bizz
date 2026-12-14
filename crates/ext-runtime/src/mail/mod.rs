//! The mail transport behind `imap_fetch`: the XML and PDF attachments of
//! the messages in one IMAP folder that are newer than a cursor. Injected
//! like the HTTP transport: tests and the conformance runner use recorded
//! messages, only a real run reaches a mail server ([`NetMail`]).
//!
//! Mail is untrusted: anybody can send it. What leaves this module is
//! bounded in number and size, its file names are plain names, and its
//! bytes look like what they claim to be.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

mod client;
mod wire;

pub use client::NetMail;

/// Where a run stopped in a mailbox: IMAP's `UIDVALIDITY` and the highest
/// UID looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The folder's `UIDVALIDITY`.
    pub uid_validity: u32,
    /// The highest UID done.
    pub uid: u32,
}

/// One call, after the host resolved the grant and the credential handles.
/// No `Debug`: it holds the password.
#[derive(Clone)]
pub struct MailRequest {
    /// The granted server.
    pub host: String,
    /// Its port.
    pub port: u16,
    /// The granted folder.
    pub folder: String,
    /// The user name.
    pub username: String,
    /// The password.
    pub password: String,
    /// Continue after this; `None` starts at the beginning.
    pub after: Option<Position>,
    /// At the beginning: only messages received on this day or later.
    pub start_date: Option<NaiveDate>,
    /// What one call may return.
    pub limits: MailLimits,
    /// The whole call must be over by then. Half of it is the time to start
    /// on another message.
    pub timeout: Duration,
}

/// Size and number limits of one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailLimits {
    /// Messages returned.
    pub messages: usize,
    /// Bytes of one message as the server stores it.
    pub message_bytes: usize,
    /// Decoded bytes of one attachment.
    pub attachment_bytes: usize,
    /// Decoded attachment bytes after which no further message is started.
    pub batch_bytes: usize,
}

/// What one call found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MailBatch {
    /// The folder's `UIDVALIDITY`.
    pub uid_validity: u32,
    /// The highest UID looked at: continue after it.
    pub last_uid: u32,
    /// Messages not looked at yet.
    pub pending: usize,
    /// The messages with XML or PDF attachments, oldest UID first.
    pub messages: Vec<MailMessage>,
}

/// A message with XML or PDF attachments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MailMessage {
    /// Its UID.
    pub uid: u32,
    /// The subject: one line, shortened.
    pub subject: String,
    /// The `Date` header, RFC 3339.
    pub date: Option<String>,
    /// Why the whole message was skipped.
    pub skipped: Option<Skipped>,
    /// Its XML and PDF attachments.
    pub attachments: Vec<MailAttachment>,
}

/// An XML or PDF attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailAttachment {
    /// A plain file name ending in `.xml` or `.pdf`.
    pub filename: String,
    /// `application/xml` or `application/pdf`.
    pub media_type: &'static str,
    /// The decoded bytes, or why they are not here.
    pub content: Result<Vec<u8>, Skipped>,
}

/// Why a message or an attachment is not delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Skipped {
    /// Over the size limit.
    TooLarge,
    /// The message has more attachments than one message may deliver.
    TooMany,
    /// The server or the decoder could not deliver it.
    Unreadable,
    /// The bytes are not the XML or PDF they claim to be.
    WrongContent,
}

impl Skipped {
    /// The name the script sees.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Skipped::TooLarge => "too_large",
            Skipped::TooMany => "too_many",
            Skipped::Unreadable => "unreadable",
            Skipped::WrongContent => "wrong_content",
        }
    }
}

/// Why a call failed: connection, TLS, login, folder, protocol. The message
/// is for the person and never holds the password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailError(pub String);

/// Reads mail. There is no method to change any: a transport only fetches.
pub trait MailTransport {
    /// Fetches one batch.
    ///
    /// # Errors
    ///
    /// If nothing could be fetched at all.
    fn fetch(&mut self, req: &MailRequest) -> Result<MailBatch, MailError>;
}

/// No mail server at all.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoMail;

impl MailTransport for NoMail {
    fn fetch(&mut self, req: &MailRequest) -> Result<MailBatch, MailError> {
        Err(MailError(format!("no mail in this run ({})", req.host)))
    }
}

/// What an attachment is taken for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Xml,
    Pdf,
}

impl Kind {
    /// By the file name, else by the declared type; `None` for everything
    /// that is neither XML nor PDF.
    fn of(filename: Option<&str>, media_type: &str) -> Option<Self> {
        let name = filename.unwrap_or_default().trim().to_ascii_lowercase();
        if name.ends_with(".xml") {
            return Some(Kind::Xml);
        }
        if name.ends_with(".pdf") {
            return Some(Kind::Pdf);
        }
        match media_type.to_ascii_lowercase().as_str() {
            "application/pdf" | "application/x-pdf" => Some(Kind::Pdf),
            "application/xml" | "text/xml" => Some(Kind::Xml),
            _ => None,
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Kind::Xml => ".xml",
            Kind::Pdf => ".pdf",
        }
    }

    fn media_type(self) -> &'static str {
        match self {
            Kind::Xml => "application/xml",
            Kind::Pdf => "application/pdf",
        }
    }

    /// Whether the bytes start like one.
    fn matches(self, bytes: &[u8]) -> bool {
        match self {
            Kind::Pdf => bytes
                .get(..bytes.len().min(1024))
                .is_some_and(|head| head.windows(5).any(|w| w == b"%PDF-")),
            Kind::Xml => {
                // UTF-16 with a byte order mark is XML too.
                if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
                    return true;
                }
                let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
                text.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<')
            }
        }
    }

    fn attachment(
        self,
        filename: Option<&str>,
        content: Result<Vec<u8>, Skipped>,
        max_bytes: usize,
    ) -> MailAttachment {
        MailAttachment {
            filename: plain_name(filename.unwrap_or_default(), self.ext()),
            media_type: self.media_type(),
            content: content.and_then(|b| {
                if b.len() > max_bytes {
                    Err(Skipped::TooLarge)
                } else if self.matches(&b) {
                    Ok(b)
                } else {
                    Err(Skipped::WrongContent)
                }
            }),
        }
    }
}

/// Characters that hide or reorder text (a name that reads `fdp.exe`).
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// A file name without a path, control or direction characters, at most 120
/// characters, always ending in `ext`.
fn plain_name(name: &str, ext: &str) -> String {
    const MAX: usize = 120;
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = base.chars().filter(|c| !is_invisible(*c)).collect();
    let clean = clean.trim().trim_start_matches('.').trim();
    let has_ext = clean.to_ascii_lowercase().ends_with(ext);
    let (stem, ext) = match clean.char_indices().rev().nth(ext.len() - 1) {
        Some((i, _)) if has_ext => clean.split_at(i),
        _ => (clean, ext),
    };
    let stem: String = stem.chars().take(MAX - ext.len()).collect();
    if stem.is_empty() {
        format!("attachment{ext}")
    } else {
        format!("{stem}{ext}")
    }
}

/// One line of text from a mail header or a server, at most `max`
/// characters.
fn one_line(text: &str, max: usize) -> String {
    let t: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !is_invisible(*c))
        .take(max + 1)
        .collect();
    if t.chars().count() > max {
        t.chars().take(max).collect::<String>() + "…"
    } else {
        t.trim().to_string()
    }
}

/// A recorded folder: `fixtures/imap/<slot>.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedFolder {
    /// The folder's `UIDVALIDITY` (default 1).
    #[serde(default = "one")]
    pub uid_validity: u32,
    /// Its messages.
    pub messages: Vec<RecordedMessage>,
}

fn one() -> u32 {
    1
}

/// A recorded message.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedMessage {
    /// Its UID.
    pub uid: u32,
    /// The subject.
    #[serde(default)]
    pub subject: String,
    /// The `Date` header, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// The day the server received it, if `start_date` should leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received: Option<NaiveDate>,
    /// Skipped as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Skipped>,
    /// All its attachments, also the ones that are neither XML nor PDF.
    #[serde(default)]
    pub attachments: Vec<RecordedAttachment>,
}

/// A recorded attachment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedAttachment {
    /// The file name as the sender wrote it.
    #[serde(default)]
    pub filename: String,
    /// The declared type (default application/octet-stream).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// The bytes: a file next to the recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Or text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Or skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Skipped>,
}

/// Recorded mailboxes: the transport of the conformance runner. The folder
/// name of a request is the slot. It returns two messages per call, so a
/// script must loop.
#[derive(Debug, Clone, Default)]
pub struct RecordedMail {
    folders: BTreeMap<String, (RecordedFolder, BTreeMap<String, Vec<u8>>)>,
    /// Requests for a slot without a recording.
    pub unmatched: Vec<String>,
}

impl RecordedMail {
    /// Loads `dir/<slot>.json` for each slot; a `file` is relative to `dir`.
    ///
    /// # Errors
    ///
    /// Names the recording that does not load.
    pub fn load<'s>(dir: &Path, slots: impl Iterator<Item = &'s str>) -> Result<Self, String> {
        let mut out = Self::default();
        for slot in slots {
            let p = dir.join(format!("{slot}.json"));
            let at = |e: &dyn std::fmt::Display| format!("{}: {e}", p.display());
            let json = match std::fs::read_to_string(&p) {
                Ok(j) => j,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(at(&e)),
            };
            let folder: RecordedFolder = serde_json::from_str(&json).map_err(|e| at(&e))?;
            let mut files = BTreeMap::new();
            for f in folder
                .messages
                .iter()
                .flat_map(|m| &m.attachments)
                .filter_map(|a| a.file.as_ref())
            {
                if f.contains("..") || Path::new(f).is_absolute() {
                    return Err(at(&"file must stay in imap/"));
                }
                let bytes = std::fs::read(dir.join(f)).map_err(|e| at(&format!("{f}: {e}")))?;
                files.insert(f.clone(), bytes);
            }
            out.folders.insert(slot.into(), (folder, files));
        }
        Ok(out)
    }

    /// Whether a slot has a recording.
    #[must_use]
    pub fn has(&self, slot: &str) -> bool {
        self.folders.contains_key(slot)
    }

    /// How many messages are recorded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.folders.values().map(|(f, _)| f.messages.len()).sum()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl MailTransport for RecordedMail {
    fn fetch(&mut self, req: &MailRequest) -> Result<MailBatch, MailError> {
        let Some((folder, files)) = self.folders.get(&req.folder) else {
            self.unmatched.push(req.folder.clone());
            return Err(MailError(format!("no recorded mailbox {}", req.folder)));
        };
        let after = req
            .after
            .filter(|p| p.uid_validity == folder.uid_validity)
            .map(|p| p.uid);
        let mut waiting: Vec<&RecordedMessage> = folder
            .messages
            .iter()
            .filter(|m| match after {
                Some(uid) => m.uid > uid,
                None => !matches!((m.received, req.start_date), (Some(r), Some(s)) if r < s),
            })
            .collect();
        waiting.sort_by_key(|m| m.uid);
        let mut batch = MailBatch {
            uid_validity: folder.uid_validity,
            last_uid: folder.messages.iter().map(|m| m.uid).max().unwrap_or(0),
            ..MailBatch::default()
        };
        for (i, m) in waiting.iter().enumerate() {
            if i == req.limits.messages.min(2) {
                batch.pending = waiting.len() - i;
                batch.last_uid = waiting[i - 1].uid;
                break;
            }
            let attachments: Vec<MailAttachment> = m
                .attachments
                .iter()
                .filter_map(|a| {
                    let declared = a.media_type.as_deref().unwrap_or_default();
                    let kind = Kind::of(Some(&a.filename), declared)?;
                    let content = match (a.skipped, &a.file, &a.text) {
                        (Some(s), _, _) => Err(s),
                        (None, Some(f), _) => Ok(files[f].clone()),
                        (None, None, t) => Ok(t.clone().unwrap_or_default().into_bytes()),
                    };
                    Some(kind.attachment(Some(&a.filename), content, req.limits.attachment_bytes))
                })
                .collect();
            if attachments.is_empty() && m.skipped.is_none() {
                continue;
            }
            batch.messages.push(MailMessage {
                uid: m.uid,
                subject: one_line(&m.subject, 200),
                date: m.date.clone(),
                skipped: m.skipped,
                attachments: if m.skipped.is_some() {
                    Vec::new()
                } else {
                    attachments
                },
            });
        }
        Ok(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_and_keep_their_extension() {
        for (from, to) in [
            ("Rechnung 12.PDF", "Rechnung 12.PDF"),
            ("../../etc/passwd", "passwd.pdf"),
            ("C:\\Temp\\r.pdf", "r.pdf"),
            (".pdf", "pdf.pdf"),
            ("", "attachment.pdf"),
            ("rechnung\u{202E}fdp.exe", "rechnungfdp.exe.pdf"),
            ("a\r\nb\0.pdf", "ab.pdf"),
            ("übersicht-äöü", "übersicht-äöü.pdf"),
        ] {
            assert_eq!(plain_name(from, ".pdf"), to);
        }
        let long = plain_name(&("ä".repeat(500) + ".pdf"), ".pdf");
        assert_eq!(long.chars().count(), 120);
        assert!(long.ends_with(".pdf"));
    }

    #[test]
    fn only_xml_and_pdf_count_and_the_bytes_must_fit() {
        assert_eq!(Kind::of(Some("a.XML"), "text/plain"), Some(Kind::Xml));
        assert_eq!(Kind::of(None, "Application/PDF"), Some(Kind::Pdf));
        assert_eq!(Kind::of(Some("logo.svg"), "image/svg+xml"), None);
        assert_eq!(Kind::of(Some("a.docx"), "application/octet-stream"), None);
        assert!(Kind::Xml.matches(b"\xEF\xBB\xBF <?xml"));
        assert!(Kind::Xml.matches(b"\xFF\xFE<\0"));
        assert!(!Kind::Xml.matches(b"MZ\x90"));
        assert!(Kind::Pdf.matches(b"junk\n%PDF-1.7"));
        assert!(!Kind::Pdf.matches(b"MZ\x90"));
        assert!(!Kind::Pdf.matches(b""));
    }

    #[test]
    fn header_text_is_one_short_line() {
        assert_eq!(one_line("a\r\nb\tc", 10), "a  b c");
        assert_eq!(one_line("abcdef", 3), "abc…");
    }
}
