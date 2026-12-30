//! The workspace's own state next to the vault: settings and books, in one
//! file sealed with the state key, replaced atomically on every save.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use accounting::handoff::BooksSnapshot;
use chrono::{DateTime, NaiveDate, Utc};
use docread::Rate;
use serde::{Deserialize, Serialize};
use vault::keys::ContentKey;

use crate::drafts::{Counters, Customer, Draft};
use crate::error::{Error, Result};
use crate::export::ExportRecord;
use crate::extensions::Added;
use crate::payments::Bank;
use crate::readings::Readings;
use crate::sending::{Sent, SmtpAccount};
use crate::settings::Settings;
use crate::view::InvoiceId;

/// What a workspace remembers besides its documents.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct State {
    /// The version of easy-bizz that wrote this; `None` before 0.1.5. An
    /// older version drops it, so the next update makes a copy again.
    #[serde(default)]
    pub app: Option<String>,
    pub settings: Settings,
    pub books: BooksSnapshot,
    #[serde(default)]
    pub desk: Desk,
}

/// What lies on the desk: work in progress and records of the workspace.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Desk {
    pub drafts: Vec<Draft>,
    pub counters: Counters,
    /// The customers of issued invoices, by name.
    pub customers: Vec<Customer>,
    /// Documents the owner set aside: kept, but not invoices to handle.
    pub set_aside: BTreeSet<InvoiceId>,
    pub exports: Vec<ExportRecord>,
    /// The optional extensions the owner added.
    pub extensions: Vec<Added>,
    /// The account invoices are sent from, once the owner added it.
    pub smtp: Option<SmtpAccount>,
    /// When and to whom an invoice was sent, the last time.
    pub sent: BTreeMap<InvoiceId, Sent>,
    /// When an invoice was paid. A note of the owner: it books nothing.
    pub paid: BTreeMap<InvoiceId, NaiveDate>,
    /// The amounts by VAT rate of invoices without readable data, as the
    /// owner confirmed them.
    pub rates: BTreeMap<InvoiceId, Vec<Rate>>,
    /// When the last backup was made.
    pub backed_up: Option<DateTime<Utc>>,
}

/// Writes a file so that a crash leaves the old or the new one, never half.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    // The rename itself must reach the disk. Windows cannot open a folder.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// The sealed state file.
pub(crate) struct StateFile {
    path: PathBuf,
    key: ContentKey,
    aad: Vec<u8>,
    logo: PathBuf,
    logo_aad: Vec<u8>,
    readings: PathBuf,
    readings_aad: Vec<u8>,
    bank: PathBuf,
    bank_aad: Vec<u8>,
}

impl StateFile {
    pub fn new(dir: &Path, workspace: &str, key: ContentKey) -> Self {
        Self {
            path: dir.join("state.bin"),
            key,
            aad: format!("easybizz.state.v1:{workspace}").into_bytes(),
            logo: dir.join("logo.bin"),
            logo_aad: format!("easybizz.logo.v1:{workspace}").into_bytes(),
            readings: dir.join("readings.bin"),
            readings_aad: format!("easybizz.readings.v1:{workspace}").into_bytes(),
            bank: dir.join("bank.bin"),
            bank_aad: format!("easybizz.bank.v1:{workspace}").into_bytes(),
        }
    }

    pub fn load(&self) -> Result<State> {
        let sealed = fs::read(&self.path)?;
        let json = self
            .key
            .open(&sealed, &self.aad)
            .map_err(|e| Error::Damaged(e.to_string()))?;
        serde_json::from_slice(&json).map_err(|e| Error::Damaged(e.to_string()))
    }

    pub fn save(&self, state: &State) -> Result<()> {
        let json = serde_json::to_vec(state).map_err(|e| Error::Damaged(e.to_string()))?;
        Ok(write_atomic(&self.path, &self.key.seal(&json, &self.aad))?)
    }

    /// What the reader found. Lost or from another version, the documents are
    /// read again.
    pub fn readings(&self) -> Readings {
        let sealed = fs::read(&self.readings).ok();
        let json = sealed.and_then(|s| self.key.open(&s, &self.readings_aad).ok());
        json.and_then(|j| serde_json::from_slice(&j).ok())
            .unwrap_or_default()
    }

    pub fn save_readings(&self, readings: &Readings) -> Result<()> {
        let json = serde_json::to_vec(readings).map_err(|e| Error::Damaged(e.to_string()))?;
        let sealed = self.key.seal(&json, &self.readings_aad);
        Ok(write_atomic(&self.readings, &sealed)?)
    }

    /// Accounts and transactions. Unlike what the reader found they cannot be
    /// made again: a damaged file is an error.
    pub fn bank(&self) -> Result<Bank> {
        let sealed = match fs::read(&self.bank) {
            Ok(sealed) => sealed,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Bank::default()),
            Err(e) => return Err(e.into()),
        };
        let json = self.key.open(&sealed, &self.bank_aad);
        let json = json.map_err(|e| Error::Damaged(format!("bank: {e}")))?;
        serde_json::from_slice(&json).map_err(|e| Error::Damaged(format!("bank: {e}")))
    }

    pub fn save_bank(&self, bank: &Bank) -> Result<()> {
        let json = serde_json::to_vec(bank).map_err(|e| Error::Damaged(e.to_string()))?;
        Ok(write_atomic(
            &self.bank,
            &self.key.seal(&json, &self.bank_aad),
        )?)
    }

    /// The logo has a file of its own: the state is written with every
    /// change of a draft.
    pub fn logo(&self) -> Result<Option<Vec<u8>>> {
        let sealed = match fs::read(&self.logo) {
            Ok(sealed) => sealed,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let logo = self.key.open(&sealed, &self.logo_aad);
        logo.map(Some)
            .map_err(|e| Error::Damaged(format!("logo: {e}")))
    }

    pub fn save_logo(&self, logo: &[u8]) -> Result<()> {
        let sealed = self.key.seal(logo, &self.logo_aad);
        Ok(write_atomic(&self.logo, &sealed)?)
    }

    pub fn remove_logo(&self) -> Result<()> {
        match fs::remove_file(&self.logo) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_from_before_payments_loads() {
        let id = InvoiceId::new();
        let desk = Desk {
            set_aside: [id].into(),
            ..Desk::default()
        };
        let mut old = serde_json::to_value(&desk).unwrap();
        assert!(old.as_object_mut().unwrap().remove("paid").is_some());
        let desk: Desk = serde_json::from_value(old).unwrap();
        assert!(desk.paid.is_empty() && desk.set_aside.contains(&id));
    }
}
