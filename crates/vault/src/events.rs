//! The append-only event log. The vault's state is a projection of it.
//!
//! Every record carries the SHA-256 of the previous one (a hash chain), so a
//! changed, removed or reordered record breaks [`verify`] (GoBD: changes must
//! stay traceable). Events about a space's content (persons, documents,
//! fields, links) are sealed with the space's content key; key management
//! events are plain, so the chain verifies without any key.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::keys::{Grant, HolderId, KeyHolder, hexbytes};
use crate::model::{Document, Fields, Guid, Link, Person, Sha256, SpaceId, SpaceKind};

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EventKind {
    /// A key holder was registered.
    HolderAdded {
        /// The holder.
        holder: KeyHolder,
    },
    /// A space was created, its key wrapped for the owners.
    SpaceCreated {
        /// The space.
        space: SpaceId,
        /// Business or person.
        kind: SpaceKind,
        /// The content key, wrapped per owner.
        grants: Vec<Grant>,
    },
    /// A holder got a space's key.
    KeyGranted {
        /// The space.
        space: SpaceId,
        /// The grant.
        grant: Grant,
    },
    /// A holder lost a space's key.
    KeyRevoked {
        /// The space.
        space: SpaceId,
        /// The holder.
        holder: HolderId,
    },
    /// A credential secret was stored (sealed with the space's key).
    SecretSet {
        /// The space.
        space: SpaceId,
        /// The slot, `<extension>/<slot>`.
        slot: String,
        /// The sealed secret.
        #[serde(with = "hexbytes")]
        sealed: Vec<u8>,
    },
    /// Sealed: a space's name and VAT ids.
    SpaceProfile {
        /// Name.
        name: String,
        /// VAT ids.
        vat_ids: Vec<String>,
    },
    /// Sealed: a person was added.
    PersonAdded {
        /// The person.
        person: Person,
    },
    /// Sealed: a document was stored.
    DocumentAdded {
        /// The document.
        document: Box<Document>,
    },
    /// Sealed: fields were set (merged into the existing ones).
    FieldsSet {
        /// The document.
        guid: Guid,
        /// The new values.
        fields: Fields,
    },
    /// Sealed: a document left the inbox.
    DocumentFiled {
        /// The document.
        guid: Guid,
    },
    /// Sealed: a filed document went back to the owner's inbox (accounting
    /// could not book it).
    DocumentReturnedToInbox {
        /// The document.
        guid: Guid,
        /// Why.
        reason: String,
    },
    /// Sealed (in the old space): a document moved to another space, where a
    /// `DocumentAdded` with the same GUID follows.
    DocumentMovedOut {
        /// The document.
        guid: Guid,
        /// The new space.
        to: SpaceId,
    },
    /// Sealed: a link was added.
    Linked {
        /// The link.
        link: Link,
    },
    /// Sealed: a document was deleted after its retention period.
    DocumentDeleted {
        /// The document.
        guid: Guid,
        /// Why (`expired`, `gdpr_erasure`).
        reason: String,
    },
}

impl EventKind {
    /// Whether the event is about a space's content and must be sealed.
    #[must_use]
    pub fn is_sealed(&self) -> bool {
        !matches!(
            self,
            EventKind::HolderAdded { .. }
                | EventKind::SpaceCreated { .. }
                | EventKind::KeyGranted { .. }
                | EventKind::KeyRevoked { .. }
                | EventKind::SecretSet { .. }
        )
    }
}

/// An event as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Payload {
    /// Readable by anyone with the log.
    Plain {
        /// The event.
        event: EventKind,
    },
    /// Sealed with the record's space's content key.
    Sealed {
        /// The sealed JSON of the event.
        #[serde(with = "hexbytes")]
        data: Vec<u8>,
    },
}

/// One record of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogRecord {
    /// 1, 2, 3, …
    pub seq: u64,
    /// When.
    pub at: DateTime<Utc>,
    /// Who (the holder whose session wrote it).
    pub actor: HolderId,
    /// The space a sealed payload belongs to.
    pub space: Option<SpaceId>,
    /// The event.
    pub payload: Payload,
    /// The previous record's hash (zeros for the first).
    pub prev: Sha256,
    /// SHA-256 over `prev` and the record's other fields.
    pub hash: Sha256,
}

impl LogRecord {
    /// Computes the hash of a record from its fields.
    #[must_use]
    pub fn compute_hash(&self) -> Sha256 {
        let body =
            serde_json::to_vec(&(self.seq, &self.at, &self.actor, &self.space, &self.payload))
                .expect("log records serialise");
        Sha256::of(&[self.prev.0.as_slice(), &body].concat())
    }
}

/// The associated data of a sealed event.
#[must_use]
pub fn event_aad(space: SpaceId, seq: u64) -> Vec<u8> {
    format!("vault.event.v1:{space}:{seq}").into_bytes()
}

/// Checks the hash chain.
pub fn verify(records: &[LogRecord]) -> Result<()> {
    let mut prev = Sha256([0; 32]);
    for (i, r) in records.iter().enumerate() {
        let fail = |message: &str| Error::Log {
            seq: r.seq,
            message: message.into(),
        };
        if r.seq != i as u64 + 1 {
            return Err(fail("sequence gap"));
        }
        if r.prev != prev {
            return Err(fail("previous hash does not match"));
        }
        if r.compute_hash() != r.hash {
            return Err(fail("hash does not match the record"));
        }
        if matches!(r.payload, Payload::Sealed { .. }) && r.space.is_none() {
            return Err(fail("sealed record without a space"));
        }
        prev = r.hash;
    }
    Ok(())
}

/// Append-only storage of log records.
pub trait EventLog: Send {
    /// Appends a record.
    fn append(&mut self, record: &LogRecord) -> Result<()>;
    /// Every record, in order.
    fn load(&self) -> Result<Vec<LogRecord>>;
}

/// A log in memory.
#[derive(Debug, Default, Clone)]
pub struct MemoryEventLog {
    records: Vec<LogRecord>,
}

impl MemoryEventLog {
    /// The records, for tests that tamper with them.
    pub fn records_mut(&mut self) -> &mut Vec<LogRecord> {
        &mut self.records
    }
}

impl EventLog for MemoryEventLog {
    fn append(&mut self, record: &LogRecord) -> Result<()> {
        self.records.push(record.clone());
        Ok(())
    }

    fn load(&self) -> Result<Vec<LogRecord>> {
        Ok(self.records.clone())
    }
}

/// A log as a JSON-lines file, opened for appending only and synced after
/// every record.
#[derive(Debug)]
pub struct FsEventLog {
    path: PathBuf,
}

impl FsEventLog {
    /// A log at `path` (created on the first append).
    ///
    /// A last line without its line end is cut off: an append that a crash
    /// or power loss interrupted, never acknowledged to the caller.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        match fs::read(&path) {
            Ok(bytes) if bytes.last().is_some_and(|b| *b != b'\n') => {
                let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
                let f = fs::OpenOptions::new().write(true).open(&path)?;
                f.set_len(whole as u64)?;
                f.sync_all()?;
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        Ok(Self { path })
    }
}

impl EventLog for FsEventLog {
    fn append(&mut self, record: &LogRecord) -> Result<()> {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let mut line = serde_json::to_vec(record)?;
        line.push(b'\n');
        f.write_all(&line)?;
        f.sync_all()?;
        Ok(())
    }

    fn load(&self) -> Result<Vec<LogRecord>> {
        let f = match fs::File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for line in BufReader::new(f).lines() {
            let line = line?;
            if !line.trim().is_empty() {
                out.push(serde_json::from_str(&line)?);
            }
        }
        Ok(out)
    }
}
