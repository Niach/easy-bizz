//! The host side of the host functions: every call the worker makes is
//! checked against the manifest and served from an [`IntakeHost`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, Utc};
use intake::manifest::{CredentialKind, Manifest};
use intake::{IntakeHost, Put, PutOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vault::doctype::FieldType;
use vault::hotfolder::{FsHotfolder, Hotfolder};
use vault::{FieldValue, Fields, Money, TypeRegistry};

use crate::Limits;
use crate::convert::{bytes_to_json, json_to_bytes};
use crate::engine::LOG_LEVELS;
use crate::error::{ErrorKind, HostError};
use crate::helpers::parse_decimal;
use crate::http::{HttpRequest, HttpTransport, TransportError};
use crate::mail::{MailLimits, MailRequest, MailTransport, Position};

/// One log line of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    /// debug, info, warn, error.
    pub level: String,
    /// The message, secrets redacted.
    pub message: String,
}

/// One put of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutRecord {
    /// The document type.
    #[serde(rename = "type")]
    pub doc_type: String,
    /// The source ref.
    pub source_ref: String,
    /// filed, inbox, existing, rejected.
    pub outcome: String,
    /// Why (inbox, rejected).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether it carried a posting payload.
    pub posting: bool,
}

/// A call the host refused for lack of a permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Denial {
    /// The function.
    pub function: String,
    /// Why.
    pub message: String,
}

/// One HTTP call, as the script made it (handles, not secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpCall {
    /// The method.
    pub method: String,
    /// The URL.
    pub url: String,
    /// The status, if one arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

/// One `imap_fetch`: counts only, no subjects and no addresses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImapCall {
    /// The mailbox slot.
    pub mailbox: String,
    /// Messages returned.
    pub messages: usize,
    /// Messages not looked at yet; `None` if the call failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<usize>,
}

/// What a run did, call by call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trace {
    /// Log lines.
    pub logs: Vec<LogLine>,
    /// Puts.
    pub puts: Vec<PutRecord>,
    /// Refused calls.
    pub denials: Vec<Denial>,
    /// HTTP calls.
    pub http: Vec<HttpCall>,
    /// Mailbox calls.
    #[serde(default)]
    pub imap: Vec<ImapCall>,
    /// Cursors set, in order.
    pub cursors: Vec<String>,
    /// Host calls in total.
    pub calls: usize,
}

/// What the dispatcher tells the worker driver after a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Answer the worker.
    Value(Value),
    /// Throw into the script.
    Error(HostError),
    /// Do not answer: kill the worker (a simulated crash).
    Crash,
}

const MAX_LOG_LINES: usize = 10_000;
const MAX_LOG_CHARS: usize = 4096;
const MAX_SOURCE_REF: usize = 200;
const MAX_CURSOR: usize = 1024;
const IMAP_KEYS: &[&str] = &["mailbox", "username", "password", "after", "start_date"];
const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"];

/// The host side of one run.
pub struct HostSide<'a> {
    host: &'a mut dyn IntakeHost,
    types: &'a TypeRegistry,
    transport: &'a mut dyn HttpTransport,
    mail: Option<&'a mut dyn MailTransport>,
    started: Instant,
    limits: Limits,
    handles: BTreeMap<String, String>,
    secrets: Vec<String>,
    crash_after_puts: Option<usize>,
    /// What the run did.
    pub trace: Trace,
}

fn s<'v>(params: &'v Value, key: &str) -> Result<&'v str, HostError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| HostError::invalid(format!("{key} must be a string")))
}

fn bytes_or_text(v: &Value, what: &str) -> Result<Vec<u8>, HostError> {
    if let Some(s) = v.as_str() {
        return Ok(s.as_bytes().to_vec());
    }
    json_to_bytes(v).unwrap_or_else(|| {
        Err(HostError::invalid(format!(
            "{what} must be a blob or a string"
        )))
    })
}

impl<'a> HostSide<'a> {
    /// The host side over an intake run.
    pub fn new(
        host: &'a mut dyn IntakeHost,
        types: &'a TypeRegistry,
        transport: &'a mut dyn HttpTransport,
        limits: Limits,
    ) -> Self {
        Self {
            host,
            types,
            transport,
            mail: None,
            started: Instant::now(),
            limits,
            handles: BTreeMap::new(),
            secrets: Vec::new(),
            crash_after_puts: None,
            trace: Trace::default(),
        }
    }

    /// Lets `imap_fetch` reach mail servers through `mail`. Without it every
    /// call fails with `imap`.
    #[must_use]
    pub fn with_mail(mut self, mail: &'a mut dyn MailTransport) -> Self {
        self.mail = Some(mail);
        self
    }

    /// Simulates a crash: after the `n`th put is stored, the worker is
    /// killed before it learns the outcome.
    #[must_use]
    pub fn crash_after_puts(mut self, n: usize) -> Self {
        self.crash_after_puts = Some(n);
        self
    }

    /// The limits of the run.
    #[must_use]
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    fn manifest(&self) -> &Manifest {
        self.host.manifest()
    }

    fn deny(&mut self, function: &str, message: String) -> HostError {
        self.trace.denials.push(Denial {
            function: function.into(),
            message: message.clone(),
        });
        HostError::denied(message)
    }

    /// Replaces every secret the host handed out in `text`.
    #[must_use]
    pub fn redact(&self, text: &str) -> String {
        let mut t = text.to_string();
        for s in &self.secrets {
            if !s.is_empty() {
                t = t.replace(s.as_str(), "[redacted]");
            }
        }
        t
    }

    /// Records a log line (the `log` notification).
    pub fn log(&mut self, params: &Value) {
        let level = params
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("info");
        let level = if LOG_LEVELS.contains(&level) {
            level
        } else {
            "info"
        };
        let message = params.get("message").and_then(Value::as_str).unwrap_or("");
        let mut message = self.redact(message);
        if message.chars().count() > MAX_LOG_CHARS {
            message = message.chars().take(MAX_LOG_CHARS).collect::<String>() + "…";
        }
        if self.trace.logs.len() < MAX_LOG_LINES {
            self.trace.logs.push(LogLine {
                level: level.into(),
                message,
            });
        }
    }

    /// Serves one host call.
    pub fn dispatch(&mut self, method: &str, params: &Value) -> Reply {
        self.trace.calls += 1;
        let r = match method {
            "intake_put" => return self.put(params),
            "cursor_get" => self.cursor_get(),
            "cursor_set" => self.cursor_set(params),
            "http_fetch" => self.http_fetch(params),
            "credential" => self.credential(params),
            "hotfolder_list" => self.hotfolder_list(params),
            "hotfolder_read" => self.hotfolder_read(params),
            "imap_fetch" => self.imap_fetch(params),
            "log" => {
                self.log(params);
                Ok(Value::Null)
            }
            m => Err(HostError::invalid(format!("no host function {m}"))),
        };
        match r {
            Ok(v) => Reply::Value(v),
            Err(e) => Reply::Error(HostError {
                kind: e.kind,
                message: self.redact(&e.message),
            }),
        }
    }

    fn cursor_get(&mut self) -> Result<Value, HostError> {
        let c = self
            .host
            .cursor()
            .map_err(|e| HostError::new(ErrorKind::Host, e.to_string()))?;
        Ok(c.map_or(Value::Null, Value::String))
    }

    fn cursor_set(&mut self, params: &Value) -> Result<Value, HostError> {
        let c = s(params, "cursor")?;
        if c.chars().count() > MAX_CURSOR {
            return Err(HostError::invalid(format!(
                "a cursor is at most {MAX_CURSOR} characters"
            )));
        }
        self.host
            .set_cursor(c)
            .map_err(|e| HostError::new(ErrorKind::Host, e.to_string()))?;
        self.trace.cursors.push(c.to_string());
        Ok(Value::Null)
    }

    fn field(&self, doc_type: &str, name: &str, v: &Value) -> Result<FieldValue, HostError> {
        let t = self
            .types
            .get(doc_type)
            .ok_or_else(|| HostError::invalid(format!("unknown document type {doc_type}")))?;
        let def = t.field(name).ok_or_else(|| {
            let known: Vec<&str> = t.fields.iter().map(|f| f.name.as_str()).collect();
            HostError::invalid(format!(
                "{doc_type} has no field {name} (fields: {known:?})"
            ))
        })?;
        let bad =
            |want: &str| HostError::invalid(format!("{doc_type}.{name} must be {want}, got {v}"));
        let text = || match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        Ok(match def.ty {
            FieldType::String => FieldValue::String(text().ok_or_else(|| bad("a string"))?),
            FieldType::Text => FieldValue::Text(text().ok_or_else(|| bad("a string"))?),
            FieldType::Iban => FieldValue::Iban(text().ok_or_else(|| bad("a string"))?),
            FieldType::Enum => FieldValue::Enum(v.as_str().ok_or_else(|| bad("a string"))?.into()),
            FieldType::Date => FieldValue::Date(
                v.as_str()
                    .and_then(|d| d.parse().ok())
                    .ok_or_else(|| bad("a date YYYY-MM-DD"))?,
            ),
            FieldType::Boolean => {
                FieldValue::Boolean(v.as_bool().ok_or_else(|| bad("true or false"))?)
            }
            FieldType::Integer => FieldValue::Integer(
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                    .ok_or_else(|| bad("an integer"))?,
            ),
            FieldType::Decimal => FieldValue::Decimal(
                text()
                    .and_then(|s| parse_decimal(&s).ok())
                    .ok_or_else(|| bad("a decimal"))?,
            ),
            FieldType::Money => {
                let (amount, currency) = match v {
                    Value::Object(o) => (
                        o.get("amount").cloned().unwrap_or(Value::Null),
                        o.get("currency")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    ),
                    other => (other.clone(), "EUR".to_string()),
                };
                let amount = match &amount {
                    Value::String(s) => parse_decimal(s).ok(),
                    Value::Number(n) => parse_decimal(&n.to_string()).ok(),
                    _ => None,
                }
                .ok_or_else(|| bad("a decimal or #{amount, currency}"))?;
                FieldValue::Money(Money { amount, currency })
            }
        })
    }

    fn put(&mut self, p: &Value) -> Reply {
        match self.put_inner(p) {
            Ok(Some(v)) => Reply::Value(v),
            Ok(None) => Reply::Crash,
            Err(e) => Reply::Error(HostError {
                kind: e.kind,
                message: self.redact(&e.message),
            }),
        }
    }

    fn put_inner(&mut self, p: &Value) -> Result<Option<Value>, HostError> {
        let doc_type = s(p, "type")?.to_string();
        if !self.manifest().produces(&doc_type) {
            let m = format!("the manifest does not produce {doc_type}");
            return Err(self.deny("intake_put", m));
        }
        let source_ref = s(p, "source_ref")?.to_string();
        if source_ref.is_empty() || source_ref.chars().count() > MAX_SOURCE_REF {
            return Err(HostError::invalid(format!(
                "source_ref must be 1 to {MAX_SOURCE_REF} characters"
            )));
        }
        let original = bytes_or_text(
            p.get("original")
                .ok_or_else(|| HostError::invalid("original is required"))?,
            "original",
        )?;
        let media_type = match p.get("media_type") {
            None | Some(Value::Null) => "application/octet-stream".to_string(),
            Some(_) => s(p, "media_type")?.to_string(),
        };
        let filename = match p.get("filename") {
            None | Some(Value::Null) => None,
            Some(_) => Some(s(p, "filename")?.to_string()),
        };
        let mut fields = Fields::new();
        match p.get("fields") {
            None | Some(Value::Null) => {}
            Some(Value::Object(o)) => {
                for (k, v) in o {
                    if !v.is_null() {
                        fields.insert(k.clone(), self.field(&doc_type, k, v)?);
                    }
                }
            }
            Some(_) => return Err(HostError::invalid("fields must be a map")),
        }
        let posting = match p.get("posting") {
            None | Some(Value::Null) => None,
            Some(v @ Value::Object(_)) => Some(v.clone()),
            Some(_) => return Err(HostError::invalid("posting must be a map")),
        };
        let has_posting = posting.is_some();
        let out = self
            .host
            .put(Put {
                original,
                doc_type: Some(doc_type.clone()),
                fields,
                source_ref: source_ref.clone(),
                media_type,
                filename,
                posting,
            })
            .map_err(|e| match e {
                intake::Error::NotAllowed { message, .. } => HostError::denied(message),
                intake::Error::Vault(vault::Error::Field { .. }) => {
                    HostError::invalid(e.to_string())
                }
                e => HostError::new(ErrorKind::Host, e.to_string()),
            })?;
        let (outcome, reason, proposed) = match &out {
            PutOutcome::Filed { proposed, .. } => ("filed", None, *proposed),
            PutOutcome::Inbox { reason, .. } => ("inbox", Some(reason.clone()), false),
            PutOutcome::Existing { .. } => ("existing", None, false),
            PutOutcome::Rejected { reason } => ("rejected", Some(reason.clone()), false),
        };
        self.trace.puts.push(PutRecord {
            doc_type,
            source_ref,
            outcome: outcome.into(),
            reason: reason.clone(),
            posting: has_posting,
        });
        if self
            .crash_after_puts
            .is_some_and(|n| self.trace.puts.len() >= n)
        {
            return Ok(None);
        }
        Ok(Some(json!({
            "outcome": outcome,
            "guid": out.guid().map(|g| g.to_string()),
            "reason": reason,
            "proposed": proposed,
        })))
    }

    fn credential(&mut self, params: &Value) -> Result<Value, HostError> {
        let slot = s(params, "slot")?.to_string();
        if !self.manifest().credentials.iter().any(|c| c.id == slot) {
            let m = format!("credential slot {slot} is not declared");
            return Err(self.deny("credential", m));
        }
        let secret = self.secret(&slot)?;
        if !self.secrets.contains(&secret) {
            self.secrets.push(secret);
        }
        let handle = format!("{{{{credential:{slot}#{}}}}}", self.handles.len() + 1);
        self.handles.insert(handle.clone(), slot);
        Ok(Value::String(handle))
    }

    fn secret(&mut self, slot: &str) -> Result<String, HostError> {
        let bytes = self
            .host
            .credential(slot)
            .map_err(|e| HostError::new(ErrorKind::Host, e.to_string()))?
            .ok_or_else(|| {
                HostError::new(
                    ErrorKind::MissingCredential,
                    format!(
                        "no secret in slot {slot} yet: the person enters it in easy-bizz (Settings → Extensions → {})",
                        self.host.manifest().name
                    ),
                )
            })?;
        String::from_utf8(bytes)
            .map_err(|_| HostError::invalid(format!("the secret of {slot} is not text")))
    }

    /// Puts the secrets in for the handles in `text`.
    fn fill(&mut self, function: &str, text: &str) -> Result<String, HostError> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(i) = rest.find("{{credential:") {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            let end = tail
                .find("}}")
                .ok_or_else(|| HostError::invalid("an unterminated credential handle"))?;
            let handle = &tail[..end + 2];
            let Some(slot) = self.handles.get(handle).cloned() else {
                let m = format!("{handle} is not a credential handle of this run");
                return Err(self.deny(function, m));
            };
            out.push_str(&self.secret(&slot)?);
            rest = &tail[end + 2..];
        }
        out.push_str(rest);
        Ok(out)
    }

    fn http_fetch(&mut self, p: &Value) -> Result<Value, HostError> {
        let url = s(p, "url")?.to_string();
        if !url.starts_with("https://") || !self.host.may_fetch(&url) {
            let m = format!("{url} is not under an origin in network.origins");
            return Err(self.deny("http_fetch", m));
        }
        let method = match p.get("method") {
            None | Some(Value::Null) => "GET".to_string(),
            Some(_) => s(p, "method")?.to_ascii_uppercase(),
        };
        if !METHODS.contains(&method.as_str()) {
            return Err(HostError::invalid(format!(
                "method {method} is not one of {METHODS:?}"
            )));
        }
        let mut headers = Vec::new();
        match p.get("headers") {
            None | Some(Value::Null) => {}
            Some(Value::Object(o)) => {
                for (k, v) in o {
                    let v = v.as_str().ok_or_else(|| {
                        HostError::invalid(format!("header {k} must be a string"))
                    })?;
                    headers.push((k.to_ascii_lowercase(), self.fill("http_fetch", v)?));
                }
            }
            Some(_) => return Err(HostError::invalid("headers must be a map")),
        }
        if let Some(Value::Object(a)) = p.get("basic_auth") {
            use base64::Engine as _;
            let user = self.fill(
                "http_fetch",
                a.get("user").and_then(Value::as_str).unwrap_or(""),
            )?;
            let password = self.fill(
                "http_fetch",
                a.get("password").and_then(Value::as_str).unwrap_or(""),
            )?;
            let token =
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
            headers.push(("authorization".into(), format!("Basic {token}")));
        }
        let body = match p.get("body") {
            None | Some(Value::Null) => None,
            Some(Value::String(b)) => Some(self.fill("http_fetch", b)?.into_bytes()),
            Some(b) => Some(bytes_or_text(b, "body")?),
        };
        let timeout = p
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(30_000)
            .min(self.limits.timeout_ms);
        let req = HttpRequest {
            method: method.clone(),
            url: url.clone(),
            headers,
            body,
            timeout: Duration::from_millis(timeout),
        };
        let result = self.transport.fetch(&req, self.limits.max_http_body_bytes);
        self.trace.http.push(HttpCall {
            method,
            url,
            status: result.as_ref().ok().map(|r| r.status),
        });
        let resp = result.map_err(|e| match e {
            TransportError::TooLarge => HostError::new(
                ErrorKind::TooLarge,
                format!(
                    "the response is larger than {} bytes",
                    self.limits.max_http_body_bytes
                ),
            ),
            TransportError::Failed(m) => HostError::new(ErrorKind::Http, m),
        })?;
        let headers: serde_json::Map<String, Value> = resp
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        let text = std::str::from_utf8(&resp.body)
            .ok()
            .map_or(Value::Null, |t| Value::String(t.to_string()));
        Ok(json!({
            "status": resp.status,
            "headers": headers,
            "body": bytes_to_json(&resp.body),
            "text": text,
        }))
    }

    fn imap_fetch(&mut self, p: &Value) -> Result<Value, HostError> {
        // Strict keys: a script that names a server or a folder must learn
        // that it cannot, not that it was ignored.
        if let Some(k) = p
            .as_object()
            .and_then(|o| o.keys().find(|k| !IMAP_KEYS.contains(&k.as_str())))
        {
            return Err(HostError::invalid(format!(
                "imap_fetch takes {IMAP_KEYS:?}, not {k}: the server and the folder are the person's choice"
            )));
        }
        let slot = s(p, "mailbox")?.to_string();
        let grant = match self.host.mailbox(&slot) {
            Err(intake::Error::NotAllowed { message, .. }) => {
                return Err(self.deny("imap_fetch", message));
            }
            Err(e) => return Err(HostError::new(ErrorKind::Host, e.to_string())),
            Ok(None) => {
                return Err(HostError::new(
                    ErrorKind::MissingMailbox,
                    format!(
                        "mailbox {slot} is not set up yet: the person enters the mail server in easy-bizz (Settings → Extensions → {})",
                        self.host.manifest().name
                    ),
                ));
            }
            Ok(Some(g)) => g,
        };
        let username = self.fill("imap_fetch", s(p, "username")?)?;
        let password = self.password(s(p, "password")?)?;
        let start_date = match p.get("start_date") {
            None | Some(Value::Null) => None,
            Some(_) => Some(
                s(p, "start_date")?
                    .parse::<NaiveDate>()
                    .map_err(|_| HostError::invalid("start_date must be YYYY-MM-DD"))?,
            ),
        };
        // UIDs mean something only in this folder of this account: the id
        // keeps refs and cursors of another one apart.
        let account =
            vault::Sha256::of(format!("{}\0{}\0{username}", grant.origin, grant.folder).as_bytes())
                .hex()[..16]
                .to_string();
        let after = match p.get("after") {
            None | Some(Value::Null) => None,
            Some(_) => Some(mail_cursor(s(p, "after")?).ok_or_else(|| {
                HostError::invalid("after must be a cursor from imap_fetch or ()")
            })?),
        };
        let position = after
            .as_ref()
            .filter(|(a, _)| *a == account)
            .map(|(_, p)| *p);

        let total = Duration::from_millis(self.limits.timeout_ms);
        let left = total.saturating_sub(self.started.elapsed());
        let (host, port) = grant.host_port();
        let req = MailRequest {
            host: host.to_string(),
            port,
            folder: grant.folder.clone(),
            username,
            password,
            after: position,
            start_date,
            limits: MailLimits {
                messages: self.limits.max_mail_messages,
                message_bytes: self.limits.max_mail_message_bytes,
                attachment_bytes: self.limits.max_mail_attachment_bytes,
                batch_bytes: self.limits.max_mail_batch_bytes,
            },
            // Leaves the script a moment to store what arrived.
            timeout: left.mul_f64(0.9),
        };
        let result = match &mut self.mail {
            Some(m) => m.fetch(&req),
            None => crate::mail::NoMail.fetch(&req),
        };
        self.trace.imap.push(ImapCall {
            mailbox: slot.clone(),
            messages: result.as_ref().map_or(0, |b| b.messages.len()),
            pending: result.as_ref().ok().map(|b| b.pending),
        });
        let batch = result.map_err(|e| HostError::new(ErrorKind::Imap, e.0))?;
        let same = position.is_some_and(|p| p.uid_validity == batch.uid_validity);
        if after.is_some() && !same {
            self.log(&json!({
                "level": "warn",
                "message": format!("mailbox {slot}: another account or folder, or the server renumbered it; starting from the beginning"),
            }));
        }
        let messages: Vec<Value> = batch
            .messages
            .iter()
            .map(|m| {
                let attachments: Vec<Value> = m
                    .attachments
                    .iter()
                    .map(|a| {
                        json!({
                            "filename": a.filename,
                            "media_type": a.media_type,
                            "bytes": a.content.as_ref().ok().map(|b| bytes_to_json(b)),
                            "skipped": a.content.as_ref().err().map(|s| s.name()),
                        })
                    })
                    .collect();
                json!({
                    "id": format!("{account}/{}/{}", batch.uid_validity, m.uid),
                    "subject": self.redact(&m.subject),
                    "date": m.date,
                    "skipped": m.skipped.map(|s| s.name()),
                    "attachments": attachments,
                })
            })
            .collect();
        Ok(json!({
            "messages": messages,
            "cursor": format!("{account}:{}:{}", batch.uid_validity, batch.last_uid),
            "pending": batch.pending,
            "more": batch.pending > 0 && self.started.elapsed() < total / 2,
        }))
    }

    /// The secret behind a handle of a `password` slot. A password written
    /// in the script is refused.
    fn password(&mut self, handle: &str) -> Result<String, HostError> {
        let Some(slot) = self.handles.get(handle).cloned() else {
            if handle.starts_with("{{credential:") {
                let m = "password is not a credential handle of this run".to_string();
                return Err(self.deny("imap_fetch", m));
            }
            return Err(HostError::invalid(
                "password must be the handle credential() returned, never the password itself",
            ));
        };
        let is_password = self
            .manifest()
            .credentials
            .iter()
            .any(|c| c.id == slot && c.kind == CredentialKind::Password);
        if !is_password {
            return Err(HostError::invalid(format!(
                "credential slot {slot} is not of kind password"
            )));
        }
        self.secret(&slot)
    }

    fn folder(&mut self, function: &str, params: &Value) -> Result<PathBuf, HostError> {
        let slot = s(params, "folder")?.to_string();
        match self.host.folder(&slot) {
            Err(intake::Error::NotAllowed { message, .. }) => Err(self.deny(function, message)),
            Err(e) => Err(HostError::new(ErrorKind::Host, e.to_string())),
            Ok(None) => Err(HostError::new(
                ErrorKind::MissingFolder,
                format!(
                    "folder {slot} is not picked yet: the person picks it in easy-bizz (Settings → Extensions → {})",
                    self.host.manifest().name
                ),
            )),
            Ok(Some(dir)) => Ok(dir),
        }
    }

    fn hotfolder_list(&mut self, params: &Value) -> Result<Value, HostError> {
        let dir = self.folder("hotfolder_list", params)?;
        let items = FsHotfolder::new(&dir)
            .scan()
            .map_err(|e| HostError::new(ErrorKind::Host, e.to_string()))?;
        Ok(Value::Array(
            items
                .into_iter()
                .filter(|i| !is_link(&i.path))
                .map(|i| {
                    let modified: DateTime<Utc> = i.modified.into();
                    json!({
                        "name": i.name,
                        "size": i.size,
                        "modified": modified.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    })
                })
                .collect(),
        ))
    }

    fn hotfolder_read(&mut self, params: &Value) -> Result<Value, HostError> {
        let dir = self.folder("hotfolder_read", params)?;
        let name = s(params, "name")?.to_string();
        let plain = !name.is_empty()
            && !name.starts_with('.')
            && !name.contains(['/', '\\', '\0'])
            && name != "..";
        if !plain {
            let m = format!("{name:?} is not a plain file name in the folder");
            return Err(self.deny("hotfolder_read", m));
        }
        let path = dir.join(&name);
        let inside = path
            .canonicalize()
            .ok()
            .zip(dir.canonicalize().ok())
            .is_some_and(|(p, d)| p.parent() == Some(d.as_path()));
        if !path.is_file() {
            return Err(HostError::new(
                ErrorKind::NotFound,
                format!("no file {name}"),
            ));
        }
        if !inside || is_link(&path) {
            let m = format!("{name} points outside the folder");
            return Err(self.deny("hotfolder_read", m));
        }
        let size = path.metadata().map(|m| m.len()).unwrap_or(0);
        if size > self.limits.max_file_bytes as u64 {
            return Err(HostError::new(
                ErrorKind::TooLarge,
                format!("{name} is larger than {} bytes", self.limits.max_file_bytes),
            ));
        }
        let bytes =
            std::fs::read(&path).map_err(|e| HostError::new(ErrorKind::Host, e.to_string()))?;
        Ok(bytes_to_json(&bytes))
    }
}

/// `<account>:<UIDVALIDITY>:<UID>`.
fn mail_cursor(c: &str) -> Option<(String, Position)> {
    let mut parts = c.split(':');
    let account = parts.next().filter(|a| a.len() == 16)?;
    let uid_validity = parts.next()?.parse().ok()?;
    let uid = parts.next()?.parse().ok()?;
    parts
        .next()
        .is_none()
        .then(|| (account.to_string(), Position { uid_validity, uid }))
}

fn is_link(p: &Path) -> bool {
    p.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}
