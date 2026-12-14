//! The vault: spaces, persons, documents and links over the ports, with the
//! event log as the only source of truth.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use chrono::{DateTime, NaiveDate, Utc};

use crate::doctype::{DocType, HolderRole, OwnerKind, TypeRegistry};
use crate::error::{Error, Result};
use crate::events::{self, EventKind, EventLog, FsEventLog, LogRecord, MemoryEventLog, Payload};
use crate::keys::{ContentKey, Grant, HolderId, KeyHolder, KeyWrap, Keyring, Period, secret_aad};
use crate::model::{
    Document, FieldValue, Fields, Guid, Link, LinkTarget, Person, PersonId, PersonRole, Provenance,
    Sha256, Space, SpaceId, SpaceKind,
};
use crate::ocr::{OcrModel, StubOcr};
use crate::retention::{self, DeletionProposal};
use crate::search::{MemoryIndex, SearchIndex};
use crate::store::{BlobStore, FsBlobStore, MemoryBlobStore};

/// The ports a vault runs on.
pub struct Ports {
    /// `vault.store`.
    pub store: Box<dyn BlobStore>,
    /// The event log.
    pub log: Box<dyn EventLog>,
    /// `search.index`.
    pub index: Box<dyn SearchIndex>,
    /// `ocr/model`.
    pub ocr: Box<dyn OcrModel>,
}

impl Ports {
    /// Everything in memory.
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            store: Box::new(MemoryBlobStore::default()),
            log: Box::new(MemoryEventLog::default()),
            index: Box::new(MemoryIndex::default()),
            ocr: Box::new(StubOcr),
        }
    }

    /// Blobs under `<root>/blobs`, the log at `<root>/events.jsonl`; index
    /// and OCR in memory (the index is rebuilt on open).
    pub fn fs(root: &Path) -> Result<Self> {
        Ok(Self {
            store: Box::new(FsBlobStore::open(root.join("blobs"))?),
            log: Box::new(FsEventLog::open(root.join("events.jsonl"))?),
            index: Box::new(MemoryIndex::default()),
            ocr: Box::new(StubOcr),
        })
    }
}

/// A document to store.
#[derive(Debug, Clone)]
pub struct NewDocument {
    /// The space to store it in.
    pub space: SpaceId,
    /// Its type id.
    pub doc_type: String,
    /// The original bytes, stored unchanged.
    pub original: Vec<u8>,
    /// Their media type.
    pub media_type: String,
    /// Typed fields.
    pub fields: Fields,
    /// The intake extension (or `manual`).
    pub source: String,
    /// The source's reference; with `source` it makes the put idempotent.
    pub source_ref: Option<String>,
    /// The file name.
    pub original_name: Option<String>,
    /// Why it goes to the owner's inbox instead of being filed.
    pub inbox: Option<String>,
    /// When it was received (default: now).
    pub received_at: Option<DateTime<Utc>>,
}

/// The outcome of [`Vault::add_document`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    /// Stored as a new document.
    New(Guid),
    /// The source already put this item: nothing stored, its GUID.
    Existing(Guid),
}

impl Added {
    /// The GUID either way.
    #[must_use]
    pub fn guid(self) -> Guid {
        match self {
            Added::New(g) | Added::Existing(g) => g,
        }
    }
}

/// The vault, opened with one holder's ekey.
pub struct Vault {
    types: TypeRegistry,
    ports: Ports,
    ekey: Box<dyn KeyWrap>,
    keyring: Keyring,
    keys: BTreeMap<SpaceId, ContentKey>,
    holders: BTreeMap<HolderId, KeyHolder>,
    spaces: BTreeMap<SpaceId, Space>,
    persons: BTreeMap<PersonId, Person>,
    documents: BTreeMap<Guid, Document>,
    by_source: BTreeMap<(String, String), Guid>,
    links: Vec<Link>,
    seq: u64,
    head: Sha256,
    replaying: bool,
}

fn blob_aad(guid: Guid) -> Vec<u8> {
    format!("vault.blob.v1:{guid}").into_bytes()
}

fn document_date(t: &DocType, fields: &Fields, received: NaiveDate) -> NaiveDate {
    match t.date_field.as_ref().and_then(|f| fields.get(f)) {
        Some(FieldValue::Date(d)) => *d,
        _ => received,
    }
}

impl Vault {
    fn empty(types: TypeRegistry, ports: Ports, ekey: Box<dyn KeyWrap>) -> Self {
        Self {
            types,
            ports,
            ekey,
            keyring: Keyring::default(),
            keys: BTreeMap::new(),
            holders: BTreeMap::new(),
            spaces: BTreeMap::new(),
            persons: BTreeMap::new(),
            documents: BTreeMap::new(),
            by_source: BTreeMap::new(),
            links: Vec::new(),
            seq: 0,
            head: Sha256([0; 32]),
            replaying: false,
        }
    }

    /// Creates a new vault on empty ports; the ekey's holder becomes its owner.
    pub fn create(
        types: TypeRegistry,
        ports: Ports,
        ekey: Box<dyn KeyWrap>,
        owner_name: &str,
    ) -> Result<Self> {
        if !ports.log.load()?.is_empty() {
            return Err(Error::Invalid("the event log is not empty".into()));
        }
        let mut v = Self::empty(types, ports, ekey);
        let holder = KeyHolder {
            id: v.ekey.holder().to_string(),
            role: HolderRole::Owner,
            name: owner_name.to_string(),
        };
        v.record(None, EventKind::HolderAdded { holder })?;
        Ok(v)
    }

    /// Opens a vault: verifies the log's hash chain and replays it, reading
    /// the spaces the ekey holds a key for.
    pub fn open(types: TypeRegistry, ports: Ports, ekey: Box<dyn KeyWrap>) -> Result<Self> {
        let records = ports.log.load()?;
        events::verify(&records)?;
        let mut v = Self::empty(types, ports, ekey);
        // A space's key never changes, so the holder's grants as they stand
        // at the end of the log open every sealed record of the space, also
        // those written before the space was shared.
        let me = v.ekey.holder().to_string();
        let mut mine: BTreeMap<SpaceId, Vec<u8>> = BTreeMap::new();
        for r in &records {
            match &r.payload {
                Payload::Plain {
                    event: EventKind::SpaceCreated { space, grants, .. },
                } => {
                    if let Some(g) = grants.iter().find(|g| g.holder == me) {
                        mine.insert(*space, g.wrapped.clone());
                    }
                }
                Payload::Plain {
                    event: EventKind::KeyGranted { space, grant },
                } if grant.holder == me => {
                    mine.insert(*space, grant.wrapped.clone());
                }
                Payload::Plain {
                    event: EventKind::KeyRevoked { space, holder },
                } if *holder == me => {
                    mine.remove(space);
                }
                _ => {}
            }
        }
        for (space, wrapped) in mine {
            let key = v.ekey.unwrap(&wrapped, space)?;
            v.keys.insert(space, key);
        }
        v.replaying = true;
        for r in &records {
            v.apply(r)?;
        }
        v.replaying = false;
        if !v.holders.contains_key(v.ekey.holder()) {
            return Err(Error::Invalid(format!(
                "{} is not a key holder of this vault",
                v.ekey.holder()
            )));
        }
        Ok(v)
    }

    // ---- the log -------------------------------------------------------

    fn record(&mut self, space: Option<SpaceId>, event: EventKind) -> Result<()> {
        let seq = self.seq + 1;
        let payload = if event.is_sealed() {
            let space = space.ok_or_else(|| Error::Invalid("sealed event needs a space".into()))?;
            let key = self.keys.get(&space).ok_or(Error::NoAccess(space))?;
            Payload::Sealed {
                data: key.seal(&serde_json::to_vec(&event)?, &events::event_aad(space, seq)),
            }
        } else {
            Payload::Plain { event }
        };
        let mut r = LogRecord {
            seq,
            at: Utc::now(),
            actor: self.ekey.holder().to_string(),
            space,
            payload,
            prev: self.head,
            hash: Sha256([0; 32]),
        };
        r.hash = r.compute_hash();
        self.ports.log.append(&r)?;
        self.apply(&r)
    }

    fn apply(&mut self, r: &LogRecord) -> Result<()> {
        self.seq = r.seq;
        self.head = r.hash;
        match &r.payload {
            Payload::Plain { event } => self.apply_plain(event.clone()),
            Payload::Sealed { data } => {
                let Some(space) = r.space else {
                    return Ok(());
                };
                let Some(key) = self.keys.get(&space) else {
                    // Not our space: skip.
                    return Ok(());
                };
                let event: EventKind =
                    serde_json::from_slice(&key.open(data, &events::event_aad(space, r.seq))?)?;
                self.apply_sealed(space, event);
                Ok(())
            }
        }
    }

    fn take_grant(&mut self, space: SpaceId, grant: Grant) -> Result<()> {
        if grant.holder == self.ekey.holder() && !self.replaying {
            let key = self.ekey.unwrap(&grant.wrapped, space)?;
            self.keys.insert(space, key);
        }
        self.keyring.grant(space, grant);
        Ok(())
    }

    fn apply_plain(&mut self, event: EventKind) -> Result<()> {
        match event {
            EventKind::HolderAdded { holder } => {
                self.holders.insert(holder.id.clone(), holder);
            }
            EventKind::SpaceCreated {
                space,
                kind,
                grants,
            } => {
                self.spaces.insert(
                    space,
                    Space {
                        id: space,
                        kind,
                        name: String::new(),
                        vat_ids: Vec::new(),
                    },
                );
                for g in grants {
                    self.take_grant(space, g)?;
                }
            }
            EventKind::KeyGranted { space, grant } => self.take_grant(space, grant)?,
            EventKind::KeyRevoked { space, holder } => {
                // On replay the pre-pass already decided which keys we hold.
                if holder == self.ekey.holder() && !self.replaying {
                    self.keys.remove(&space);
                    let gone: Vec<Guid> = self
                        .documents
                        .values()
                        .filter(|d| d.space == space)
                        .map(|d| d.guid)
                        .collect();
                    for g in gone {
                        self.documents.remove(&g);
                        self.ports.index.remove(g);
                    }
                }
                self.keyring.revoke(space, &holder);
            }
            EventKind::SecretSet {
                space,
                slot,
                sealed,
            } => self.keyring.put_secret(space, &slot, sealed),
            _ => return Err(Error::Invalid("a content event was stored plain".into())),
        }
        Ok(())
    }

    fn apply_sealed(&mut self, space: SpaceId, event: EventKind) {
        match event {
            EventKind::SpaceProfile { name, vat_ids } => {
                if let Some(s) = self.spaces.get_mut(&space) {
                    s.name = name;
                    s.vat_ids = vat_ids;
                }
            }
            EventKind::PersonAdded { person } => {
                self.persons.insert(person.id, person);
            }
            EventKind::DocumentAdded { document } => {
                let d = *document;
                if let Some(r) = &d.provenance.source_ref {
                    self.by_source
                        .insert((d.provenance.source.clone(), r.clone()), d.guid);
                }
                if self.visible(&d) {
                    let text = self.index_text(&d, None);
                    self.ports.index.index(d.guid, d.space, &text);
                }
                self.documents.insert(d.guid, d);
            }
            EventKind::FieldsSet { guid, fields } => {
                if let Some(d) = self.documents.get_mut(&guid) {
                    d.fields.extend(fields);
                    if let Some(t) = self.types.get(&d.doc_type) {
                        d.date = document_date(t, &d.fields, d.provenance.received_at.date_naive());
                    }
                }
                if let Some(d) = self.documents.get(&guid).cloned()
                    && self.visible(&d)
                {
                    let text = self.index_text(&d, None);
                    self.ports.index.index(guid, d.space, &text);
                }
            }
            EventKind::DocumentFiled { guid } => {
                if let Some(d) = self.documents.get_mut(&guid) {
                    d.inbox = None;
                }
            }
            EventKind::DocumentReturnedToInbox { guid, reason } => {
                if let Some(d) = self.documents.get_mut(&guid) {
                    d.inbox = Some(reason);
                }
            }
            EventKind::DocumentMovedOut { guid, .. } | EventKind::DocumentDeleted { guid, .. } => {
                self.documents.remove(&guid);
                self.ports.index.remove(guid);
            }
            EventKind::Linked { link } => self.links.push(link),
            // Plain events are never sealed.
            _ => {}
        }
    }

    fn index_text(&self, d: &Document, extra: Option<&str>) -> String {
        let mut text = String::new();
        if let Some(t) = self.types.get(&d.doc_type) {
            text.push_str(&format!("{} {} ", t.label.de, t.label.en));
        }
        if let Some(n) = &d.provenance.original_name {
            text.push_str(n);
            text.push(' ');
        }
        for v in d.fields.values() {
            text.push_str(&v.display());
            text.push(' ');
        }
        if let Some(e) = extra {
            text.push_str(e);
        }
        text
    }

    // ---- access --------------------------------------------------------

    /// The holder this vault is opened as.
    #[must_use]
    pub fn me(&self) -> &KeyHolder {
        &self.holders[self.ekey.holder()]
    }

    fn require_owner(&self) -> Result<()> {
        if self.me().role == HolderRole::Owner {
            Ok(())
        } else {
            Err(Error::Invalid("only the owner may do this".into()))
        }
    }

    /// Whether this holder may see the document: its type is visible to
    /// their role, and the date lies in their grant's period.
    fn visible(&self, d: &Document) -> bool {
        let Some(me) = self.holders.get(self.ekey.holder()) else {
            return false;
        };
        if me.role == HolderRole::Owner {
            return true;
        }
        let type_ok = self
            .types
            .get(&d.doc_type)
            .is_some_and(|t| t.visible_to.contains(&me.role));
        let period_ok = self
            .keyring
            .grant_of(d.space, &me.id)
            .is_some_and(|g| g.period.is_none_or(|p| p.contains(d.date)));
        type_ok && period_ok
    }

    /// The document types.
    #[must_use]
    pub fn types(&self) -> &TypeRegistry {
        &self.types
    }

    /// The keyring (wrapped keys and sealed secrets only).
    #[must_use]
    pub fn keyring(&self) -> &Keyring {
        &self.keyring
    }

    /// Every key holder.
    pub fn holders(&self) -> impl Iterator<Item = &KeyHolder> {
        self.holders.values()
    }

    /// The spaces this holder can open.
    pub fn spaces(&self) -> impl Iterator<Item = &Space> {
        self.spaces
            .values()
            .filter(|s| self.keys.contains_key(&s.id))
    }

    /// A space this holder can open.
    #[must_use]
    pub fn space(&self, id: SpaceId) -> Option<&Space> {
        self.spaces
            .get(&id)
            .filter(|s| self.keys.contains_key(&s.id))
    }

    /// The persons of the readable business spaces.
    pub fn persons(&self) -> impl Iterator<Item = &Person> {
        self.persons.values()
    }

    /// A person.
    #[must_use]
    pub fn person(&self, id: PersonId) -> Option<&Person> {
        self.persons.get(&id)
    }

    /// The space of a person, if one was created.
    #[must_use]
    pub fn person_space(&self, person: PersonId) -> Option<SpaceId> {
        self.spaces
            .values()
            .find(|s| s.kind == SpaceKind::Person { person })
            .map(|s| s.id)
    }

    /// The visible documents.
    pub fn documents(&self) -> impl Iterator<Item = &Document> {
        self.documents.values().filter(|d| self.visible(d))
    }

    /// A visible document.
    #[must_use]
    pub fn document(&self, guid: Guid) -> Option<&Document> {
        self.documents.get(&guid).filter(|d| self.visible(d))
    }

    /// The visible documents waiting in the inbox.
    pub fn inbox(&self) -> impl Iterator<Item = &Document> {
        self.documents().filter(|d| d.inbox.is_some())
    }

    /// The document a source already put under `source_ref`. A deleted
    /// document keeps its entry, so a re-import does not bring it back.
    #[must_use]
    pub fn find_by_source(&self, source: &str, source_ref: &str) -> Option<Guid> {
        self.by_source
            .get(&(source.to_string(), source_ref.to_string()))
            .copied()
    }

    /// The links starting at a document.
    pub fn links_from(&self, guid: Guid) -> impl Iterator<Item = &Link> {
        self.links.iter().filter(move |l| l.from == guid)
    }

    /// Every link between visible documents.
    pub fn links(&self) -> impl Iterator<Item = &Link> {
        self.links
            .iter()
            .filter(|l| self.document(l.from).is_some())
    }

    /// Verifies the hash chain of the stored log.
    pub fn verify_log(&self) -> Result<()> {
        events::verify(&self.ports.log.load()?)
    }

    /// The stored log (for export and audit).
    pub fn log(&self) -> Result<Vec<LogRecord>> {
        self.ports.log.load()
    }

    // ---- spaces, persons, holders ---------------------------------------

    /// Registers a key holder (a Steuerberater's ekey id).
    pub fn add_holder(&mut self, holder: KeyHolder) -> Result<()> {
        self.require_owner()?;
        if self.holders.contains_key(&holder.id) {
            return Err(Error::Invalid(format!("holder {} exists", holder.id)));
        }
        self.record(None, EventKind::HolderAdded { holder })
    }

    fn create_space(
        &mut self,
        kind: SpaceKind,
        name: String,
        vat_ids: Vec<String>,
    ) -> Result<SpaceId> {
        self.require_owner()?;
        let id = SpaceId::new();
        let key = ContentKey::generate();
        let grant = Grant {
            holder: self.ekey.holder().to_string(),
            role: HolderRole::Owner,
            period: None,
            wrapped: self.ekey.wrap(&key, id)?,
        };
        self.record(
            None,
            EventKind::SpaceCreated {
                space: id,
                kind,
                grants: vec![grant],
            },
        )?;
        self.record(Some(id), EventKind::SpaceProfile { name, vat_ids })?;
        Ok(id)
    }

    /// Creates a business space with its VAT ids.
    pub fn create_business_space(&mut self, name: &str, vat_ids: &[&str]) -> Result<SpaceId> {
        self.create_space(
            SpaceKind::Business,
            name.into(),
            vat_ids.iter().map(|v| (*v).to_string()).collect(),
        )
    }

    /// Renames a space and replaces its VAT ids (the owner moved, changed
    /// the company name or got a VAT id).
    pub fn set_space_profile(
        &mut self,
        space: SpaceId,
        name: &str,
        vat_ids: &[&str],
    ) -> Result<()> {
        self.require_owner()?;
        if self.space(space).is_none() {
            return Err(Error::NoAccess(space));
        }
        self.record(
            Some(space),
            EventKind::SpaceProfile {
                name: name.into(),
                vat_ids: vat_ids.iter().map(|v| (*v).to_string()).collect(),
            },
        )
    }

    /// Adds a person to a business space.
    pub fn add_person(
        &mut self,
        business: SpaceId,
        name: &str,
        roles: &[PersonRole],
    ) -> Result<PersonId> {
        match self.space(business) {
            Some(s) if s.kind == SpaceKind::Business => {}
            _ => return Err(Error::NoAccess(business)),
        }
        if roles.is_empty() {
            return Err(Error::Invalid("a person needs a role".into()));
        }
        let person = Person {
            id: PersonId::new(),
            business,
            name: name.into(),
            roles: roles.to_vec(),
        };
        let id = person.id;
        self.record(Some(business), EventKind::PersonAdded { person })?;
        Ok(id)
    }

    /// Creates the space of a person (their HR documents).
    pub fn create_person_space(&mut self, person: PersonId) -> Result<SpaceId> {
        let p = self
            .persons
            .get(&person)
            .ok_or_else(|| Error::Invalid(format!("no person {person}")))?;
        if self.person_space(person).is_some() {
            return Err(Error::Invalid(format!("{} has a space", p.name)));
        }
        let name = p.name.clone();
        self.create_space(SpaceKind::Person { person }, name, Vec::new())
    }

    /// Shares a space with a registered holder, optionally for one period
    /// only. `recipient` only needs to wrap (a public ekey is enough).
    pub fn share(
        &mut self,
        space: SpaceId,
        recipient: &dyn KeyWrap,
        period: Option<Period>,
    ) -> Result<()> {
        self.require_owner()?;
        let holder = self
            .holders
            .get(recipient.holder())
            .cloned()
            .ok_or_else(|| Error::Invalid(format!("{} is not registered", recipient.holder())))?;
        let key = self.keys.get(&space).ok_or(Error::NoAccess(space))?;
        let grant = Grant {
            holder: holder.id,
            role: holder.role,
            period,
            wrapped: recipient.wrap(key, space)?,
        };
        self.record(None, EventKind::KeyGranted { space, grant })
    }

    /// Takes a holder's grant on a space away.
    pub fn revoke(&mut self, space: SpaceId, holder: &str) -> Result<()> {
        self.require_owner()?;
        if holder == self.ekey.holder() {
            return Err(Error::Invalid("the owner keeps every space".into()));
        }
        self.record(
            None,
            EventKind::KeyRevoked {
                space,
                holder: holder.into(),
            },
        )
    }

    // ---- secrets (credential slots) ------------------------------------

    /// Stores a credential secret of a space, sealed with its content key.
    pub fn set_secret(&mut self, space: SpaceId, slot: &str, secret: &[u8]) -> Result<()> {
        self.require_owner()?;
        let key = self.keys.get(&space).ok_or(Error::NoAccess(space))?;
        let sealed = key.seal(secret, &secret_aad(space, slot));
        self.record(
            None,
            EventKind::SecretSet {
                space,
                slot: slot.into(),
                sealed,
            },
        )
    }

    /// A credential secret, unsealed.
    pub fn secret(&self, space: SpaceId, slot: &str) -> Result<Option<Vec<u8>>> {
        let key = self.keys.get(&space).ok_or(Error::NoAccess(space))?;
        self.keyring
            .sealed_secret(space, slot)
            .map(|s| key.open(s, &secret_aad(space, slot)))
            .transpose()
    }

    // ---- documents -----------------------------------------------------

    fn check_owner_kind(&self, t: &DocType, space: SpaceId) -> Result<()> {
        let s = self.space(space).ok_or(Error::NoAccess(space))?;
        let ok = match (t.owner, &s.kind) {
            (OwnerKind::Business, SpaceKind::Business) => true,
            (OwnerKind::Person { role }, SpaceKind::Person { person }) => self
                .persons
                .get(person)
                .is_some_and(|p| p.roles.contains(&role)),
            _ => false,
        };
        if ok {
            Ok(())
        } else {
            Err(Error::Invalid(format!(
                "a {} does not belong in space {}",
                t.id, s.name
            )))
        }
    }

    /// Stores a document: the original unchanged (sealed with the space's
    /// key), its SHA-256, a new GUID, typed fields and provenance.
    ///
    /// Idempotent on `(source, source_ref)`: a second put of the same item
    /// stores nothing and returns [`Added::Existing`] with the first GUID.
    /// A document in the inbox may sit in a space its type does not belong
    /// to until it is moved and filed.
    pub fn add_document(&mut self, new: NewDocument) -> Result<Added> {
        self.require_owner()?;
        if let Some(r) = &new.source_ref
            && let Some(g) = self.find_by_source(&new.source, r)
        {
            return Ok(Added::Existing(g));
        }
        let t = self.types.require(&new.doc_type)?.clone();
        if new.inbox.is_none() {
            self.check_owner_kind(&t, new.space)?;
        }
        let mut fields = new.fields;
        // An inbox document may be incomplete; filing checks it whole.
        if new.inbox.is_some() {
            t.check_field_values(&mut fields)?;
        } else {
            t.check_fields(&mut fields)?;
        }
        let key = self
            .keys
            .get(&new.space)
            .ok_or(Error::NoAccess(new.space))?;
        let guid = Guid::new();
        let blob = self
            .ports
            .store
            .put(&key.seal(&new.original, &blob_aad(guid)))?;
        let received_at = new.received_at.unwrap_or_else(Utc::now);
        let document = Document {
            guid,
            space: new.space,
            doc_type: t.id.clone(),
            sha256: Sha256::of(&new.original),
            size: new.original.len() as u64,
            media_type: new.media_type,
            blob,
            date: document_date(&t, &fields, received_at.date_naive()),
            fields,
            provenance: Provenance {
                source: new.source,
                source_ref: new.source_ref,
                received_at,
                original_name: new.original_name,
            },
            inbox: new.inbox,
        };
        let ocr = self
            .ports
            .ocr
            .recognise(&new.original, &document.media_type);
        self.record(
            Some(new.space),
            EventKind::DocumentAdded {
                document: Box::new(document.clone()),
            },
        )?;
        if let Some(o) = ocr {
            let text = self.index_text(&document, Some(&o.text));
            self.ports.index.index(guid, document.space, &text);
        }
        Ok(Added::New(guid))
    }

    fn visible_doc(&self, guid: Guid) -> Result<&Document> {
        self.document(guid).ok_or(Error::NotFound(guid))
    }

    /// The original bytes, checked against the SHA-256.
    pub fn original(&self, guid: Guid) -> Result<Vec<u8>> {
        let d = self.visible_doc(guid)?;
        let key = self.keys.get(&d.space).ok_or(Error::NoAccess(d.space))?;
        let bytes = key.open(&self.ports.store.get(&d.blob)?, &blob_aad(guid))?;
        if Sha256::of(&bytes) != d.sha256 {
            return Err(Error::Corrupt(guid));
        }
        Ok(bytes)
    }

    /// Sets fields (merged with the existing ones, then checked as a whole).
    pub fn set_fields(&mut self, guid: Guid, fields: Fields) -> Result<()> {
        self.require_owner()?;
        let d = self.visible_doc(guid)?;
        let t = self.types.require(&d.doc_type)?;
        let mut merged = d.fields.clone();
        merged.extend(fields.clone());
        if d.inbox.is_some() {
            t.check_field_values(&mut merged)?;
        } else {
            t.check_fields(&mut merged)?;
        }
        let fields = fields
            .into_keys()
            .filter_map(|k| merged.remove_entry(&k))
            .collect();
        let space = d.space;
        self.record(Some(space), EventKind::FieldsSet { guid, fields })
    }

    /// Takes a document out of the inbox; its type must belong in its space
    /// and its required fields must be set.
    pub fn file(&mut self, guid: Guid) -> Result<()> {
        self.require_owner()?;
        let d = self.visible_doc(guid)?;
        let t = self.types.require(&d.doc_type)?;
        self.check_owner_kind(t, d.space)?;
        t.check_required(&d.fields)?;
        let space = d.space;
        self.record(Some(space), EventKind::DocumentFiled { guid })
    }

    /// Puts a filed document back into its owner's inbox, e.g. when
    /// accounting cannot book it (its period is locked). A person decides,
    /// then [`Vault::file`]s it again.
    pub fn to_inbox(&mut self, guid: Guid, reason: &str) -> Result<()> {
        self.require_owner()?;
        let space = self.visible_doc(guid)?.space;
        self.record(
            Some(space),
            EventKind::DocumentReturnedToInbox {
                guid,
                reason: reason.to_owned(),
            },
        )
    }

    /// Moves a document to another space: re-sealed with that space's key,
    /// same GUID, same SHA-256.
    pub fn move_to(&mut self, guid: Guid, to: SpaceId) -> Result<()> {
        self.require_owner()?;
        let original = self.original(guid)?;
        let mut d = self.visible_doc(guid)?.clone();
        if d.space == to {
            return Ok(());
        }
        let key = self.keys.get(&to).ok_or(Error::NoAccess(to))?;
        let old = (d.space, d.blob);
        d.blob = self
            .ports
            .store
            .put(&key.seal(&original, &blob_aad(guid)))?;
        d.space = to;
        self.record(Some(old.0), EventKind::DocumentMovedOut { guid, to })?;
        self.record(
            Some(to),
            EventKind::DocumentAdded {
                document: Box::new(d.clone()),
            },
        )?;
        if let Some(o) = self.ports.ocr.recognise(&original, &d.media_type) {
            let text = self.index_text(&d, Some(&o.text));
            self.ports.index.index(guid, to, &text);
        }
        self.ports.store.remove(&old.1)
    }

    /// Links a document to another document or to a booking.
    pub fn link(&mut self, from: Guid, to: LinkTarget, kind: crate::model::LinkKind) -> Result<()> {
        self.require_owner()?;
        let space = self.visible_doc(from)?.space;
        if let LinkTarget::Document(g) = &to {
            self.visible_doc(*g)?;
        }
        self.record(
            Some(space),
            EventKind::Linked {
                link: Link { from, to, kind },
            },
        )
    }

    /// Full-text search over the visible documents.
    #[must_use]
    pub fn search(&self, query: &str) -> Vec<Guid> {
        let spaces: BTreeSet<SpaceId> = self.keys.keys().copied().collect();
        self.ports
            .index
            .search(query, &spaces)
            .into_iter()
            .filter(|g| self.document(*g).is_some())
            .collect()
    }

    // ---- retention -----------------------------------------------------

    /// The last day a document must be kept (Germany).
    pub fn keep_until(&self, guid: Guid) -> Result<NaiveDate> {
        let d = self.visible_doc(guid)?;
        Ok(retention::keep_until_de(
            d,
            self.types.require(&d.doc_type)?,
        ))
    }

    /// Documents whose retention ended by `today`. Nothing is deleted.
    #[must_use]
    pub fn deletion_proposals(&self, today: NaiveDate) -> Vec<DeletionProposal> {
        self.documents()
            .filter_map(|d| retention::proposal(d, self.types.get(&d.doc_type)?, today))
            .collect()
    }

    /// Deletes a document whose retention ended (a person confirmed the
    /// proposal). Refused before the end of the period.
    pub fn delete(&mut self, guid: Guid, today: NaiveDate) -> Result<()> {
        self.require_owner()?;
        let d = self.visible_doc(guid)?;
        let t = self.types.require(&d.doc_type)?;
        let p = retention::proposal(d, t, today).ok_or(Error::RetentionNotExpired {
            guid,
            until: retention::keep_until_de(d, t),
        })?;
        let (space, blob) = (d.space, d.blob);
        let reason = serde_json::to_value(p.reason)?
            .as_str()
            .unwrap_or("expired")
            .to_string();
        self.record(Some(space), EventKind::DocumentDeleted { guid, reason })?;
        self.ports.store.remove(&blob)
    }
}
