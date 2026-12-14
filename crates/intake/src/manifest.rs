//! The extension manifest: `schema/extension.schema.json`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use vault::TypeRegistry;

use crate::error::{Error, Result};

/// The JSON Schema of a manifest.
pub const SCHEMA: &str = include_str!("../schema/extension.schema.json");

/// The bundled extensions' manifests.
pub const BUNDLED: &[(&str, &str)] = &[
    (
        "easybizz.intake.upload",
        include_str!("../extensions/upload.json"),
    ),
    (
        "easybizz.intake.hotfolder",
        include_str!("../extensions/hotfolder.json"),
    ),
];

/// When an extension runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    /// A person starts it.
    Manual,
    /// Polled on an interval.
    Schedule {
        /// Minutes between runs.
        every_minutes: u32,
    },
    /// A webhook through the local bridge.
    Push {
        /// The bridge path below `/intake/<id>/`.
        path: String,
    },
}

/// Network access.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    /// Exact `https://host[:port]` origins.
    pub origins: Vec<String>,
}

/// What a credential slot holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    /// An API key or token.
    ApiKey,
    /// A user name or client id.
    Username,
    /// A password.
    Password,
    /// An OAuth token.
    OauthToken,
    /// A client certificate.
    Certificate,
}

/// A credential slot. The secret is never here: it lives in the vault's
/// keys port under `<extension id>/<slot id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialSlot {
    /// Slot id.
    pub id: String,
    /// Label for the settings screen.
    pub label: String,
    /// What it holds.
    pub kind: CredentialKind,
}

/// A folder slot: a directory the extension may list and read (a hot
/// folder). The manifest only names it; a person binds it to a path on
/// install, and the host reads nothing outside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderSlot {
    /// Slot id.
    pub id: String,
    /// Label for the settings screen.
    pub label: String,
}

/// A mailbox slot: one IMAP folder the extension may read over TLS, and
/// nothing else of the mail server. The manifest only names it; a person
/// grants the server and the folder ([`MailboxGrant`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailboxSlot {
    /// Slot id.
    pub id: String,
    /// Label for the settings screen.
    pub label: String,
    /// The only server a person may grant, `imaps://host[:port]`, when the
    /// extension is for one provider. It narrows the grant, it never
    /// replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// What a person granted for a mailbox slot: exactly one server and one
/// folder. It lives on the host's side ([`crate::Intake::set_mailbox`]); an
/// extension names its slot and has no way to name or change a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailboxGrant {
    /// `imaps://host[:port]`; the default port is 993.
    pub origin: String,
    /// The folder, e.g. `INBOX` or `INBOX/Rechnungen`.
    pub folder: String,
}

impl MailboxGrant {
    /// A grant from what a person typed: `imap.example.org`,
    /// `imap.example.org:993` or `imaps://imap.example.org`. Refuses
    /// anything but IMAP over TLS.
    ///
    /// # Errors
    ///
    /// Says what is wrong with the server or the folder.
    pub fn new(server: &str, folder: &str) -> std::result::Result<Self, String> {
        let server = server.trim().to_ascii_lowercase();
        let origin = if server.contains("://") {
            server
        } else {
            format!("imaps://{server}")
        };
        let g = Self {
            origin,
            folder: folder.trim().to_string(),
        };
        g.check()?;
        Ok(g)
    }

    /// The rules of a grant (also for one read back from a settings file).
    ///
    /// # Errors
    ///
    /// Says what is wrong with the server or the folder.
    pub fn check(&self) -> std::result::Result<(), String> {
        if self.origin.starts_with("imap://") {
            return Err("IMAP without TLS is refused".into());
        }
        if !is_mail_origin(&self.origin) {
            return Err(format!("{} is not an imaps://host[:port]", self.origin));
        }
        if self.host_port().1 == 143 {
            return Err("port 143 is IMAP without TLS; the TLS port is usually 993".into());
        }
        if self.folder.is_empty()
            || self.folder.chars().count() > 255
            || self.folder.chars().any(char::is_control)
        {
            return Err("the folder must be 1 to 255 characters".into());
        }
        Ok(())
    }

    /// The host and the port.
    #[must_use]
    pub fn host_port(&self) -> (&str, u16) {
        let rest = self.origin.strip_prefix("imaps://").unwrap_or_default();
        match rest.split_once(':') {
            Some((h, p)) => (h, p.parse().unwrap_or(993)),
            None => (rest, 993),
        }
    }
}

/// The script runtime.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    /// Rhai, the default.
    #[default]
    Rhai,
    /// QuickJS, the fallback.
    Quickjs,
    /// Rust, bundled extensions only.
    Native,
}

/// Where the extension's code runs (one worker per extension).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sandbox {
    /// The runtime.
    #[serde(default)]
    pub runtime: Runtime,
    /// The script of a rhai/quickjs extension.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
}

/// An intake extension manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The schema reference.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Reverse-domain id.
    pub id: String,
    /// Name.
    pub name: String,
    /// SemVer.
    pub version: String,
    /// One line about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Ships with easy-bizz.
    #[serde(default)]
    pub bundled: bool,
    /// The document types it may put.
    pub produces: Vec<String>,
    /// When it runs.
    pub trigger: Trigger,
    /// Origins it may reach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    /// Reads files.
    #[serde(default)]
    pub files: bool,
    /// Credential slots.
    #[serde(default)]
    pub credentials: Vec<CredentialSlot>,
    /// Folder slots (needs `files`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<FolderSlot>,
    /// Mailbox slots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mailboxes: Vec<MailboxSlot>,
    /// Its sandbox.
    pub sandbox: Sandbox,
}

fn is_ident(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Whether `s` is an exact `https://host[:port]` origin.
#[must_use]
pub fn is_origin(s: &str) -> bool {
    has_exact_origin(s, "https://")
}

/// Whether `s` is an exact `imaps://host[:port]` origin.
#[must_use]
pub fn is_mail_origin(s: &str) -> bool {
    has_exact_origin(s, "imaps://")
}

fn has_exact_origin(s: &str, scheme: &str) -> bool {
    let Some(rest) = s.strip_prefix(scheme) else {
        return false;
    };
    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let host_ok = !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n > 0));
    host_ok && port_ok
}

impl Manifest {
    /// Reads a manifest and checks it against the known document types.
    pub fn parse(json: &str, types: &TypeRegistry) -> Result<Self> {
        let m: Manifest = serde_json::from_str(json).map_err(|e| Error::Manifest {
            id: "?".into(),
            message: e.to_string(),
        })?;
        m.check(types)?;
        Ok(m)
    }

    fn err(&self, message: impl Into<String>) -> Error {
        Error::Manifest {
            id: self.id.clone(),
            message: message.into(),
        }
    }

    /// The rules the schema cannot say (or that need the type registry).
    pub fn check(&self, types: &TypeRegistry) -> Result<()> {
        let parts: Vec<&str> = self.id.split('.').collect();
        if parts.len() < 2
            || !parts.iter().all(|p| {
                p.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                    && p.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'
                    })
            })
        {
            return Err(self.err("id must be reverse-domain, lower case"));
        }
        if self.version.split('.').count() != 3
            || !self.version.split('.').all(|n| n.parse::<u64>().is_ok())
        {
            return Err(self.err("version must be MAJOR.MINOR.PATCH"));
        }
        if self.produces.is_empty() {
            return Err(self.err("produces at least one document type"));
        }
        for t in &self.produces {
            types
                .require(t)
                .map_err(|_| self.err(format!("unknown document type {t}")))?;
        }
        if let Trigger::Schedule { every_minutes } = self.trigger
            && !(1..=10_080).contains(&every_minutes)
        {
            return Err(self.err("every_minutes must be 1 to 10080"));
        }
        if let Trigger::Push { path } = &self.trigger
            && (path.is_empty() || path.starts_with('/') || path.contains(".."))
        {
            return Err(self.err("push path must be relative"));
        }
        if let Some(n) = &self.network {
            for o in &n.origins {
                if !is_origin(o) {
                    return Err(self.err(format!("{o} is not an exact https origin")));
                }
            }
        }
        let mut slots = BTreeSet::new();
        for c in &self.credentials {
            if !is_ident(&c.id) || !slots.insert(c.id.as_str()) {
                return Err(self.err(format!("credential slot {} is invalid or twice", c.id)));
            }
        }
        let mut folders = BTreeSet::new();
        for f in &self.folders {
            if !is_ident(&f.id) || !folders.insert(f.id.as_str()) {
                return Err(self.err(format!("folder slot {} is invalid or twice", f.id)));
            }
        }
        if !self.folders.is_empty() && !self.files {
            return Err(self.err("folder slots need files: true"));
        }
        let mut mailboxes = BTreeSet::new();
        for b in &self.mailboxes {
            if !is_ident(&b.id) || !mailboxes.insert(b.id.as_str()) {
                return Err(self.err(format!("mailbox slot {} is invalid or twice", b.id)));
            }
            if let Some(o) = &b.origin
                && !is_mail_origin(o)
            {
                return Err(self.err(format!("{o} is not an exact imaps origin")));
            }
        }
        match (self.sandbox.runtime, self.bundled, &self.sandbox.entry) {
            (Runtime::Native, false, _) => {
                return Err(self.err("only bundled extensions run native"));
            }
            (Runtime::Rhai | Runtime::Quickjs, _, None) => {
                return Err(self.err("a script extension needs an entry"));
            }
            _ => {}
        }
        Ok(())
    }

    /// The keys-port slot name of a credential: `<extension id>/<slot id>`.
    #[must_use]
    pub fn secret_slot(&self, slot: &str) -> String {
        format!("{}/{slot}", self.id)
    }

    /// Whether the extension may put a type.
    #[must_use]
    pub fn produces(&self, doc_type: &str) -> bool {
        self.produces.iter().any(|t| t == doc_type)
    }
}
