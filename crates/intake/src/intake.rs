//! The intake host: installed extensions, `put`, cursors, credentials.

use std::collections::BTreeMap;
use std::path::PathBuf;

use vault::{
    Added, BookingKind, Guid, LinkKind, LinkTarget, NewDocument, Sha256, SpaceId, SpaceKind, Vault,
};

use crate::cursor::{CursorStore, MemoryCursors};
use crate::error::{Error, Result};
use crate::manifest::{MailboxGrant, Manifest};
use crate::pipeline::{
    Handoff, NoPosting, Pipeline, PostingHandoff, PostingRequest, Put, Validation,
};

/// What happened to a put.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutOutcome {
    /// Stored and filed in its owner's space.
    Filed {
        /// The new document.
        guid: Guid,
        /// Whether a posting proposal was handed off.
        proposed: bool,
    },
    /// Stored in the owner's inbox: a person decides.
    Inbox {
        /// The new document.
        guid: Guid,
        /// Why.
        reason: String,
    },
    /// The extension already put this `source_ref`: nothing stored.
    Existing {
        /// The document of the first put.
        guid: Guid,
    },
    /// Not stored (validation refused it).
    Rejected {
        /// Why.
        reason: String,
    },
}

impl PutOutcome {
    /// The document, unless rejected.
    #[must_use]
    pub fn guid(&self) -> Option<Guid> {
        match self {
            PutOutcome::Filed { guid, .. }
            | PutOutcome::Inbox { guid, .. }
            | PutOutcome::Existing { guid } => Some(*guid),
            PutOutcome::Rejected { .. } => None,
        }
    }
}

/// The host API one extension sees: put, its cursor, its origins, its
/// credential slots. Nothing else of the vault. Script runtimes (Rhai,
/// QuickJS) bind to this trait.
pub trait IntakeHost {
    /// The extension's manifest.
    fn manifest(&self) -> &Manifest;
    /// `intake.put(original_bytes, type, fields, source_ref)`: stores the
    /// original unchanged and runs the pipeline. Idempotent on `source_ref`.
    fn put(&mut self, put: Put) -> Result<PutOutcome>;
    /// The cursor the last run stopped at.
    fn cursor(&self) -> Result<Option<String>>;
    /// Moves the cursor past the items put so far; stored at once, so a
    /// re-sync resumes after it.
    fn set_cursor(&mut self, cursor: &str) -> Result<()>;
    /// Whether the extension may fetch `url` (its origin is declared).
    fn may_fetch(&self, url: &str) -> bool {
        let origins = self
            .manifest()
            .network
            .as_ref()
            .map_or(&[][..], |n| n.origins.as_slice());
        origins.iter().any(|o| {
            url.strip_prefix(o.as_str()).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with('/') || rest.starts_with('?')
            })
        })
    }
    /// A credential of one of its declared slots.
    fn credential(&self, slot: &str) -> Result<Option<Vec<u8>>>;
    /// The directory a person bound to one of its declared folder slots;
    /// `None` while unbound. An undeclared slot is refused.
    fn folder(&self, slot: &str) -> Result<Option<PathBuf>> {
        let m = self.manifest();
        if m.folders.iter().any(|f| f.id == slot) {
            Ok(None)
        } else {
            Err(Error::NotAllowed {
                id: m.id.clone(),
                message: format!("folder {slot} is not declared"),
            })
        }
    }
    /// The server and folder a person granted for one of its declared
    /// mailbox slots; `None` while ungranted. An undeclared slot is refused.
    fn mailbox(&self, slot: &str) -> Result<Option<MailboxGrant>> {
        let m = self.manifest();
        if m.mailboxes.iter().any(|b| b.id == slot) {
            Ok(None)
        } else {
            Err(Error::NotAllowed {
                id: m.id.clone(),
                message: format!("mailbox {slot} is not declared"),
            })
        }
    }
}

/// A run's counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunReport {
    /// Filed documents.
    pub filed: usize,
    /// Documents in the inbox.
    pub inbox: usize,
    /// Already-known items (no-ops).
    pub existing: usize,
    /// Rejected items.
    pub rejected: usize,
    /// The cursor at the end.
    pub cursor: Option<String>,
}

struct Installed {
    manifest: Manifest,
    home: SpaceId,
}

/// The intake host over a vault.
pub struct Intake {
    vault: Vault,
    extensions: BTreeMap<String, Installed>,
    pipeline: Pipeline,
    cursors: Box<dyn CursorStore>,
    posting: Box<dyn PostingHandoff>,
    folders: BTreeMap<(String, String), PathBuf>,
    mailboxes: BTreeMap<(String, String), MailboxGrant>,
    /// Posting payloads of documents waiting in the inbox, handed off when a
    /// person files them (in memory: lost on restart).
    payloads: BTreeMap<Guid, serde_json::Value>,
}

impl Intake {
    /// Intake over a vault, with in-memory cursors and no posting hand-off.
    #[must_use]
    pub fn new(vault: Vault, pipeline: Pipeline) -> Self {
        Self {
            vault,
            extensions: BTreeMap::new(),
            pipeline,
            cursors: Box::new(MemoryCursors::default()),
            posting: Box::new(NoPosting),
            folders: BTreeMap::new(),
            mailboxes: BTreeMap::new(),
            payloads: BTreeMap::new(),
        }
    }

    /// Uses another cursor store.
    #[must_use]
    pub fn with_cursors(mut self, cursors: Box<dyn CursorStore>) -> Self {
        self.cursors = cursors;
        self
    }

    /// Hands filed documents with a booking kind to accounting.
    #[must_use]
    pub fn with_posting(mut self, posting: Box<dyn PostingHandoff>) -> Self {
        self.posting = posting;
        self
    }

    /// The vault.
    #[must_use]
    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    /// The vault, for a person's actions (filing from the inbox).
    pub fn vault_mut(&mut self) -> &mut Vault {
        &mut self.vault
    }

    /// Gives the vault back.
    #[must_use]
    pub fn into_vault(self) -> Vault {
        self.vault
    }

    /// Installs an extension. `home` is the business space its credentials
    /// live in and whose inbox receives what it cannot assign.
    pub fn install(&mut self, manifest: Manifest, home: SpaceId) -> Result<()> {
        manifest.check(self.vault.types())?;
        match self.vault.space(home) {
            Some(s) if s.kind == SpaceKind::Business => {}
            _ => return Err(Error::NoBusinessSpace),
        }
        if self.extensions.contains_key(&manifest.id) {
            return Err(Error::Manifest {
                id: manifest.id,
                message: "already installed".into(),
            });
        }
        self.extensions
            .insert(manifest.id.clone(), Installed { manifest, home });
        Ok(())
    }

    /// An installed extension's manifest.
    #[must_use]
    pub fn manifest(&self, id: &str) -> Option<&Manifest> {
        self.extensions.get(id).map(|i| &i.manifest)
    }

    fn installed(&self, id: &str) -> Result<&Installed> {
        self.extensions
            .get(id)
            .ok_or_else(|| Error::UnknownExtension(id.into()))
    }

    /// Stores a credential for a declared slot (a person enters it).
    pub fn set_credential(&mut self, extension: &str, slot: &str, secret: &[u8]) -> Result<()> {
        let i = self.installed(extension)?;
        let (name, home) = Self::slot_name(&i.manifest, slot, i.home)?;
        self.vault.set_secret(home, &name, secret)?;
        Ok(())
    }

    fn slot_name(m: &Manifest, slot: &str, home: SpaceId) -> Result<(String, SpaceId)> {
        if !m.credentials.iter().any(|c| c.id == slot) {
            return Err(Error::NotAllowed {
                id: m.id.clone(),
                message: format!("credential slot {slot} is not declared"),
            });
        }
        Ok((m.secret_slot(slot), home))
    }

    /// Binds a declared folder slot to a directory (a person picks it).
    pub fn set_folder(
        &mut self,
        extension: &str,
        slot: &str,
        dir: impl Into<PathBuf>,
    ) -> Result<()> {
        let m = &self.installed(extension)?.manifest;
        if !m.folders.iter().any(|f| f.id == slot) {
            return Err(Error::NotAllowed {
                id: m.id.clone(),
                message: format!("folder {slot} is not declared"),
            });
        }
        self.folders
            .insert((extension.into(), slot.into()), dir.into());
        Ok(())
    }

    /// Grants a declared mailbox slot one server and one folder (a person's
    /// decision; nothing an extension can call leads here). A new grant
    /// replaces the old one. If the manifest names the slot's server, only
    /// that server can be granted.
    pub fn set_mailbox(&mut self, extension: &str, slot: &str, grant: MailboxGrant) -> Result<()> {
        let m = &self.installed(extension)?.manifest;
        let refuse = |message: String| Error::NotAllowed {
            id: m.id.clone(),
            message,
        };
        let Some(declared) = m.mailboxes.iter().find(|b| b.id == slot) else {
            return Err(refuse(format!("mailbox {slot} is not declared")));
        };
        grant.check().map_err(refuse)?;
        if let Some(o) = &declared.origin
            && *o != grant.origin
        {
            return Err(refuse(format!("mailbox {slot} is only for {o}")));
        }
        self.mailboxes
            .insert((extension.into(), slot.into()), grant);
        Ok(())
    }

    /// Takes a mailbox grant back: the extension reads no mail any more.
    pub fn clear_mailbox(&mut self, extension: &str, slot: &str) {
        self.mailboxes.remove(&(extension.into(), slot.into()));
    }

    /// Starts a run of an extension: the host API bound to it.
    pub fn run(&mut self, extension: &str) -> Result<Run<'_>> {
        self.installed(extension)?;
        Ok(Run {
            intake: self,
            extension: extension.to_string(),
            report: RunReport::default(),
        })
    }

    /// A single put outside a run (a manual trigger).
    pub fn put(&mut self, extension: &str, put: Put) -> Result<PutOutcome> {
        self.run(extension)?.put(put)
    }

    fn do_put(&mut self, extension: &str, put: Put) -> Result<PutOutcome> {
        let i = self.installed(extension)?;
        let (manifest, home) = (i.manifest.clone(), i.home);
        if let Some(t) = &put.doc_type
            && !manifest.produces(t)
        {
            return Err(Error::NotAllowed {
                id: manifest.id,
                message: format!("does not produce {t}"),
            });
        }
        if let Some(guid) = self.vault.find_by_source(&manifest.id, &put.source_ref) {
            return Ok(PutOutcome::Existing { guid });
        }

        // 1. Validate.
        let mut unsure = match self.pipeline.validate(&put) {
            Validation::Reject(reason) => return Ok(PutOutcome::Rejected { reason }),
            Validation::Warn(reason) => Some(reason),
            Validation::Ok => None,
        };

        // 2. Recognise the type and assign the owner.
        let Some(rec) = self.pipeline.recognise(&put, &self.vault) else {
            return Ok(PutOutcome::Rejected {
                reason: "no document type".into(),
            });
        };
        if !manifest.produces(&rec.doc_type) {
            return Err(Error::NotAllowed {
                id: manifest.id,
                message: format!("does not produce {}", rec.doc_type),
            });
        }
        if !rec.sure || rec.space.is_none() {
            unsure.get_or_insert(rec.reason.clone().unwrap_or_else(|| "owner unsure".into()));
        }
        // The same invoice file from another source (upload and mail, a mail
        // sent twice): keep it, but never book it a second time unasked.
        let incoming = Sha256::of(&put.original);
        if matches!(
            rec.doc_type.as_str(),
            "eingangsrechnung" | "ausgangsrechnung"
        ) && self.vault.documents().any(|d| d.sha256 == incoming)
        {
            unsure.get_or_insert("the same file is already in the vault".into());
        }
        let space = rec.space.unwrap_or(home);
        let mut fields = rec.fields;
        fields.extend(put.fields);
        let payload = put.posting;

        // 3. Store: filed, or in the owner's inbox if unsure.
        let added = self.vault.add_document(NewDocument {
            space,
            doc_type: rec.doc_type.clone(),
            original: put.original,
            media_type: put.media_type,
            fields,
            source: manifest.id.clone(),
            source_ref: Some(put.source_ref),
            original_name: put.filename,
            inbox: unsure.clone(),
            received_at: None,
        })?;
        let guid = match added {
            Added::Existing(guid) => return Ok(PutOutcome::Existing { guid }),
            Added::New(guid) => guid,
        };
        if let Some(reason) = unsure {
            if let Some(p) = payload {
                self.payloads.insert(guid, p);
            }
            return Ok(PutOutcome::Inbox { guid, reason });
        }

        // 4. Hand off for a posting proposal.
        let booking = self.vault.types().require(&rec.doc_type)?.booking;
        let proposed = booking != BookingKind::None;
        if proposed {
            if let Some(p) = payload {
                self.payloads.insert(guid, p);
            }
            if let Some(reason) = self.propose(guid)?.review {
                return Ok(PutOutcome::Inbox { guid, reason });
            }
        }
        Ok(PutOutcome::Filed { guid, proposed })
    }

    /// What accounting gets to know about a document the next time it is
    /// handed over, besides the original.
    pub fn set_payload(&mut self, guid: Guid, payload: serde_json::Value) {
        self.payloads.insert(guid, payload);
    }

    /// Hands a filed document to accounting (also after a person filed it
    /// from the inbox) and records what accounting did: `booked_as` links
    /// to its bookings, further links, and back to the inbox if accounting
    /// could not book it.
    pub fn propose(&mut self, guid: Guid) -> Result<Handoff> {
        let d = self
            .vault
            .document(guid)
            .ok_or(vault::Error::NotFound(guid))?;
        let booking = self.vault.types().require(&d.doc_type)?.booking;
        let request = PostingRequest {
            guid,
            space: d.space,
            doc_type: d.doc_type.clone(),
            booking,
            fields: d.fields.clone(),
            beleglink: guid.beleglink(),
            payload: self.payloads.remove(&guid),
            original: self.vault.original(guid)?,
        };
        let handoff = self.posting.propose(&request)?;
        for b in &handoff.bookings {
            self.vault
                .link(guid, LinkTarget::Booking(b.clone()), LinkKind::BookedAs)?;
        }
        for l in &handoff.links {
            self.vault.link(l.from, l.to.clone(), l.kind)?;
        }
        if let Some(reason) = &handoff.review {
            self.vault.to_inbox(guid, reason)?;
            // Handed off again when a person files it.
            if let Some(p) = request.payload {
                self.payloads.insert(guid, p);
            }
        }
        Ok(handoff)
    }
}

/// One run of one extension: the [`IntakeHost`] it sees.
pub struct Run<'a> {
    intake: &'a mut Intake,
    extension: String,
    report: RunReport,
}

impl Run<'_> {
    /// Ends the run.
    #[must_use]
    pub fn finish(self) -> RunReport {
        self.report
    }
}

impl IntakeHost for Run<'_> {
    fn manifest(&self) -> &Manifest {
        &self.intake.extensions[&self.extension].manifest
    }

    fn put(&mut self, put: Put) -> Result<PutOutcome> {
        let outcome = self.intake.do_put(&self.extension, put)?;
        match &outcome {
            PutOutcome::Filed { .. } => self.report.filed += 1,
            PutOutcome::Inbox { .. } => self.report.inbox += 1,
            PutOutcome::Existing { .. } => self.report.existing += 1,
            PutOutcome::Rejected { .. } => self.report.rejected += 1,
        }
        Ok(outcome)
    }

    fn cursor(&self) -> Result<Option<String>> {
        self.intake.cursors.get(&self.extension)
    }

    fn set_cursor(&mut self, cursor: &str) -> Result<()> {
        self.intake.cursors.set(&self.extension, cursor)?;
        self.report.cursor = Some(cursor.to_string());
        Ok(())
    }

    fn credential(&self, slot: &str) -> Result<Option<Vec<u8>>> {
        let i = self.intake.installed(&self.extension)?;
        let (name, home) = Intake::slot_name(&i.manifest, slot, i.home)?;
        Ok(self.intake.vault.secret(home, &name)?)
    }

    fn folder(&self, slot: &str) -> Result<Option<PathBuf>> {
        let m = self.manifest();
        if !m.folders.iter().any(|f| f.id == slot) {
            return Err(Error::NotAllowed {
                id: m.id.clone(),
                message: format!("folder {slot} is not declared"),
            });
        }
        Ok(self
            .intake
            .folders
            .get(&(self.extension.clone(), slot.to_string()))
            .cloned())
    }

    fn mailbox(&self, slot: &str) -> Result<Option<MailboxGrant>> {
        let m = self.manifest();
        let Some(declared) = m.mailboxes.iter().find(|b| b.id == slot) else {
            return Err(Error::NotAllowed {
                id: m.id.clone(),
                message: format!("mailbox {slot} is not declared"),
            });
        };
        Ok(self
            .intake
            .mailboxes
            .get(&(self.extension.clone(), slot.to_string()))
            .filter(|g| declared.origin.as_ref().is_none_or(|o| *o == g.origin))
            .cloned())
    }
}
