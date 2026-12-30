//! Optional extensions: what the app offers, what the owner switched on, and
//! fetching.
//!
//! One reads invoices from a mailbox, one the daily closings of a till from a
//! folder. Their packages are part of the app, but nothing of them is active
//! until the owner adds it and enters a mail account or picks the folder. The
//! password lies sealed in the vault; server and folders are the owner's
//! grant, which the extension cannot change.
//!
//! A fetch takes its time, so it does not hold the workspace:
//! [`Workspace::fetch_job`] takes what it needs, [`FetchJob::run`] asks for
//! the workspace again for every single step, and [`Workspace::fetched`]
//! keeps the report.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, SecondsFormat, TimeDelta, Utc};
use ext_runtime::host::HostSide;
use ext_runtime::http::NoNetwork;
use ext_runtime::rpc::Job;
use ext_runtime::{ErrorKind, Failure, Limits};
use intake::manifest::{CredentialKind, Manifest, Trigger};
use intake::{IntakeHost, MailboxGrant, Put, PutOutcome};
use serde::{Deserialize, Serialize};
use serde_json::json;
use vault::{Sha256, TypeRegistry};

pub use ext_runtime::mail;
pub use ext_runtime::worker::{Runner, worker_main};

use self::mail::MailTransport;
use crate::error::{Error, FieldProblem, Result};
use crate::workspace::Workspace;

/// A package that comes with the app.
struct Package {
    manifest: &'static str,
    script: &'static str,
}

/// What the app offers.
const OFFERED: &[Package] = &[
    Package {
        manifest: include_str!("../../../examples/extensions/imap-intake/manifest.json"),
        script: include_str!("../../../examples/extensions/imap-intake/main.rhai"),
    },
    Package {
        manifest: include_str!("../../../examples/extensions/till-closings/manifest.json"),
        script: include_str!("../../../examples/extensions/till-closings/main.rhai"),
    },
];

/// The extension that reads a mailbox.
pub const MAILBOX: &str = "easybizz.intake.imap";
/// The extension that reads the daily closings of a till.
pub const TILL: &str = "easybizz.intake.till";

/// How long one fetch may take.
const TIMEOUT_MS: u64 = 5 * 60 * 1000;

/// An extension as the owner sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extension {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// One or two sentences about it.
    pub description: String,
    /// What it may do, one sentence each.
    pub access: Vec<String>,
    /// Whether the owner added it.
    pub added: bool,
    /// The mail account it reads, once entered.
    pub account: Option<MailAccount>,
    /// The folder it reads, once picked.
    pub folder: Option<PathBuf>,
    /// It leaves out what is older than this day.
    pub from: Option<NaiveDate>,
    /// Minutes between fetches while the app is open.
    pub every_minutes: Option<u32>,
    /// The last fetch.
    pub last: Option<Fetched>,
}

/// A mail account, without its password.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailAccount {
    /// `imap.example.org`, with a port only if it is not 993.
    pub server: String,
    /// The folder, `INBOX` for the inbox.
    pub folder: String,
    /// Usually the mail address.
    pub username: String,
}

/// What a fetch did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fetched {
    /// The extension that ran.
    #[serde(default)]
    pub extension: String,
    /// When it ended.
    pub at: DateTime<Utc>,
    /// New invoices or closings.
    pub new: usize,
    /// Those that were there already.
    #[serde(default)]
    pub known: usize,
    /// What could not be taken in, one sentence each.
    pub remarks: Vec<String>,
    /// Why it stopped early.
    pub problem: Option<FetchProblem>,
}

/// Why a fetch stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchProblem {
    /// What is wrong and what to do about it.
    pub text: String,
    /// The technical original.
    pub original: String,
    /// The same would happen again until the owner changes something. Asking
    /// with a wrong password every half hour can get an account locked.
    pub permanent: bool,
}

/// What the workspace remembers of an added extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Added {
    pub id: String,
    #[serde(default)]
    pub mailbox: Option<MailboxGrant>,
    #[serde(default)]
    pub folder: Option<PathBuf>,
    #[serde(default)]
    pub from: Option<NaiveDate>,
    #[serde(default)]
    pub last: Option<Fetched>,
}

impl Added {
    fn ready(&self) -> bool {
        self.mailbox.is_some() || self.folder.is_some()
    }
}

fn offered(id: &str) -> Result<(Manifest, &'static str)> {
    OFFERED
        .iter()
        .map(|p| Ok((manifest(p)?, p.script)))
        .find(|p: &Result<(Manifest, &str)>| p.as_ref().map_or(true, |(m, _)| m.id == id))
        .unwrap_or_else(|| Err(unknown()))
}

fn manifest(package: &Package) -> Result<Manifest> {
    Ok(Manifest::parse(package.manifest, &TypeRegistry::builtin())?)
}

fn unknown() -> Error {
    Error::Refused("Diese Erweiterung gibt es nicht.".into())
}

fn access(m: &Manifest) -> Vec<String> {
    let mut texts = Vec::new();
    if !m.mailboxes.is_empty() || !m.folders.is_empty() {
        texts.push("Liest nur den Ordner, den Sie angeben.".into());
    }
    if m.credentials
        .iter()
        .any(|c| c.kind == CredentialKind::Password)
    {
        texts.push(
            "Meldet sich mit Ihrem Passwort nur bei diesem Postfach an. Es wird verschlüsselt gespeichert."
                .into(),
        );
    }
    if m.produces.iter().any(|t| t == "eingangsrechnung") {
        texts.push("Legt gefundene Rechnungen bei Ihren Rechnungen ab.".into());
    }
    if m.produces.iter().any(|t| t == "z_bon") {
        texts.push("Legt die Tagesabschlüsse in Ihrer Buchhaltung ab. Einzelne Bons, Kunden und Mitarbeiter liest sie nicht.".into());
    }
    match &m.network {
        Some(n) if !n.origins.is_empty() => {
            texts.push(format!("Verbindet sich mit {}.", n.origins.join(", ")));
        }
        _ if !m.folders.is_empty() => texts.push(
            "Hat sonst keinen Zugriff: nicht auf andere Dateien, nicht auf das Internet.".into(),
        ),
        _ => texts
            .push("Hat sonst keinen Zugriff: nicht auf Dateien, nicht auf das Internet.".into()),
    }
    texts
}

/// The slot of a kind, for what the owner types in.
fn slot(m: &Manifest, kind: CredentialKind) -> Result<&str> {
    let found = m.credentials.iter().find(|c| c.kind == kind);
    found.map(|c| c.id.as_str()).ok_or_else(unknown)
}

fn server(grant: &MailboxGrant) -> String {
    match grant.host_port() {
        (host, 993) => host.into(),
        (host, port) => format!("{host}:{port}"),
    }
}

fn server_problem(typed: &str) -> &'static str {
    if typed.trim().is_empty() {
        "Der Server fehlt."
    } else if typed.contains('@') {
        "Das ist eine E-Mail-Adresse. Gefragt ist der Server, zum Beispiel imap.example.org."
    } else if typed.trim().ends_with(":143") {
        "Über Port 143 wäre die Verbindung nicht verschlüsselt. Bitte Port 993 verwenden."
    } else {
        "Bitte den IMAP-Server Ihres Anbieters angeben, zum Beispiel imap.example.org."
    }
}

impl Workspace {
    /// Registers what the owner added; called when the workspace opens.
    pub(crate) fn load_extensions(&mut self) -> Result<()> {
        for added in self.desk.extensions.clone() {
            // One this version does not offer stays noted, but does nothing.
            if offered(&added.id).is_ok() {
                self.register(&added)?;
            }
        }
        Ok(())
    }

    fn register(&mut self, added: &Added) -> Result<()> {
        let (manifest, _) = offered(&added.id)?;
        let mailbox = manifest.mailboxes.first().map(|m| m.id.clone());
        let folder = manifest.folders.first().map(|f| f.id.clone());
        if self.intake.manifest(&added.id).is_none() {
            self.intake.install(manifest, self.space)?;
        }
        if let (Some(grant), Some(mailbox)) = (&added.mailbox, mailbox) {
            // Checked again here; a refused grant must not keep the owner
            // from their data, the next fetch says that it is missing.
            let _ = self.intake.set_mailbox(&added.id, &mailbox, grant.clone());
        }
        if let (Some(dir), Some(folder)) = (&added.folder, folder) {
            self.intake.set_folder(&added.id, &folder, dir)?;
        }
        Ok(())
    }

    fn added(&self, id: &str) -> Option<&Added> {
        self.desk.extensions.iter().find(|e| e.id == id)
    }

    fn secret(&self, m: &Manifest, kind: CredentialKind) -> Result<Option<String>> {
        let name = m.secret_slot(slot(m, kind)?);
        let secret = self.vault().secret(self.space, &name)?;
        Ok(secret
            .and_then(|s| String::from_utf8(s).ok())
            .filter(|s| !s.is_empty()))
    }

    /// What the app offers, with what the owner made of it.
    pub fn extensions(&self) -> Result<Vec<Extension>> {
        let mut all = Vec::new();
        for package in OFFERED {
            let m = manifest(package)?;
            let added = self.added(&m.id);
            let account = match added.and_then(|a| a.mailbox.as_ref()) {
                Some(grant) => Some(MailAccount {
                    server: server(grant),
                    folder: grant.folder.clone(),
                    username: self
                        .secret(&m, CredentialKind::Username)?
                        .unwrap_or_default(),
                }),
                None => None,
            };
            all.push(Extension {
                access: access(&m),
                added: added.is_some(),
                account,
                folder: added.and_then(|a| a.folder.clone()),
                from: added.and_then(|a| a.from),
                every_minutes: every(&m),
                last: added.and_then(|a| a.last.clone()),
                id: m.id,
                name: m.name,
                description: m.description.unwrap_or_default(),
            });
        }
        Ok(all)
    }

    /// Adds an offered extension. It does nothing before it has an account or
    /// a folder.
    pub fn add_extension(&mut self, id: &str) -> Result<()> {
        if self.added(id).is_some() {
            return Ok(());
        }
        let added = Added {
            id: id.into(),
            mailbox: None,
            folder: None,
            from: None,
            last: None,
        };
        self.register(&added)?;
        self.desk.extensions.push(added);
        self.save().inspect_err(|_| {
            self.desk.extensions.pop();
        })
    }

    /// Takes an extension away, with its access and its password. The
    /// documents it brought stay.
    pub fn remove_extension(&mut self, id: &str) -> Result<()> {
        let (manifest, _) = offered(id)?;
        if self.added(id).is_none() {
            return Ok(());
        }
        for mailbox in &manifest.mailboxes {
            self.intake.clear_mailbox(id, &mailbox.id);
        }
        for credential in &manifest.credentials {
            self.intake.set_credential(id, &credential.id, b"")?;
        }
        self.desk.extensions.retain(|e| e.id != id);
        self.save()
    }

    /// Stores the account an extension reads. Without a password the one
    /// entered before stays, as long as it goes to the same account.
    pub fn set_mail_account(
        &mut self,
        id: &str,
        account: &MailAccount,
        password: &str,
    ) -> Result<()> {
        let (manifest, _) = offered(id)?;
        let mailbox = manifest.mailboxes.first().ok_or_else(unknown)?.id.clone();
        if self.added(id).is_none() {
            return Err(unknown());
        }
        let username = account.username.trim();
        let mut problems = Vec::new();
        let mut bad = |field: &str, message: &str| {
            problems.push(FieldProblem::new(field, message));
        };
        let folder = account.folder.trim();
        // The folder is checked on its own, so each field gets its message.
        let grant = match MailboxGrant::new(&account.server, "INBOX") {
            Ok(g) => Some(g),
            Err(_) => {
                bad("server", server_problem(&account.server));
                None
            }
        };
        if folder.is_empty() {
            bad("folder", "Der Ordner fehlt. Der Posteingang heißt INBOX.");
        } else if folder.chars().count() > 255 || folder.chars().any(char::is_control) {
            bad("folder", "Diesen Ordner kann es nicht geben.");
        }
        if username.is_empty() {
            bad("username", "Der Benutzername fehlt.");
        }
        if password.is_empty() {
            // A stored password never goes to a server it was not entered for.
            let before = self.added(id).and_then(|a| a.mailbox.as_ref());
            let same = before.is_some_and(|b| Some(&b.origin) == grant.as_ref().map(|g| &g.origin))
                && self.secret(&manifest, CredentialKind::Username)?.as_deref() == Some(username);
            if !same || self.secret(&manifest, CredentialKind::Password)?.is_none() {
                bad("password", "Das Passwort fehlt.");
            }
        }
        let Some(grant) = grant.filter(|_| problems.is_empty()) else {
            return Err(Error::Invalid(problems));
        };
        let grant = MailboxGrant {
            folder: folder.into(),
            ..grant
        };
        // Without an account in between: a crash halfway must not leave the
        // old server with the new password.
        self.intake.clear_mailbox(id, &mailbox);
        self.note(id, |e| {
            e.mailbox = None;
            e.last = None;
        })?;
        let user_slot = slot(&manifest, CredentialKind::Username)?;
        self.intake
            .set_credential(id, user_slot, username.as_bytes())?;
        if !password.is_empty() {
            let slot = slot(&manifest, CredentialKind::Password)?;
            self.intake.set_credential(id, slot, password.as_bytes())?;
        }
        self.intake.set_mailbox(id, &mailbox, grant.clone())?;
        self.note(id, |e| e.mailbox = Some(grant))
    }

    /// Lets an extension read `folder` from now on, leaving out what is older
    /// than `from`; without a folder it stops.
    pub fn set_extension_folder(
        &mut self,
        id: &str,
        folder: Option<&Path>,
        from: Option<NaiveDate>,
    ) -> Result<()> {
        let (manifest, _) = offered(id)?;
        let slot = manifest.folders.first().ok_or_else(unknown)?.id.clone();
        if self.added(id).is_none() {
            return Err(unknown());
        }
        if let Some(folder) = folder {
            if !folder.is_dir() {
                return Err(Error::Refused("Diesen Ordner gibt es nicht.".into()));
            }
            self.intake.set_folder(id, &slot, folder)?;
        }
        // Everything in it counts as new: what is there already is known.
        self.intake.run(id)?.set_cursor("[]")?;
        self.note(id, |e| {
            e.folder = folder.map(Into::into);
            e.from = from;
            e.last = None;
        })
    }

    fn note(&mut self, id: &str, change: impl FnOnce(&mut Added)) -> Result<()> {
        if let Some(e) = self.desk.extensions.iter_mut().find(|e| e.id == id) {
            change(e);
        }
        self.save()
    }

    /// What a fetch needs.
    pub fn fetch_job(&self, id: &str) -> Result<FetchJob> {
        let (manifest, script) = offered(id)?;
        let Some(added) = self.added(id).filter(|a| a.ready()) else {
            return Err(Error::Refused(
                if manifest.folders.is_empty() {
                    "Die Zugangsdaten fehlen noch."
                } else {
                    "Der Ordner fehlt noch."
                }
                .into(),
            ));
        };
        Ok(FetchJob {
            folder: self.dir.clone(),
            mailbox: added.mailbox.clone(),
            files: added.folder.clone(),
            from: added.from,
            once: None,
            manifest,
            script,
        })
    }

    /// What it takes to let an extension read these files once, whether it
    /// has a folder or not. The files stay where they are.
    pub fn file_job(&mut self, id: &str, files: &[PathBuf]) -> Result<FetchJob> {
        let (manifest, script) = offered(id)?;
        self.add_extension(id)?;
        Ok(FetchJob {
            folder: self.dir.clone(),
            mailbox: None,
            files: None,
            from: None,
            once: Some(Arc::new(Once::copy(files)?)),
            manifest,
            script,
        })
    }

    /// The extensions whose next fetch is due.
    #[must_use]
    pub fn due_fetches(&self, now: DateTime<Utc>) -> Vec<String> {
        let due = |e: &&Added| {
            let Some(minutes) = offered(&e.id).ok().and_then(|(m, _)| every(&m)) else {
                return false;
            };
            e.ready()
                && e.last.as_ref().is_none_or(|l| {
                    let stopped = l.problem.as_ref().is_some_and(|p| p.permanent);
                    !stopped && now - l.at >= TimeDelta::minutes(minutes.into())
                })
        };
        let due = self.desk.extensions.iter().filter(due);
        due.map(|e| e.id.clone()).collect()
    }

    /// Keeps the report of a fetch, unless it belongs to other data or to an
    /// account that was changed meanwhile.
    pub fn fetched(&mut self, job: &FetchJob, report: &Fetched) -> Result<()> {
        let added = self.added(&job.manifest.id);
        let same =
            |a: &Added| a.mailbox == job.mailbox && a.folder == job.files && a.from == job.from;
        if self.dir != job.folder || job.once.is_some() || !added.is_some_and(same) {
            return Ok(());
        }
        self.note(&job.manifest.id, |e| e.last = Some(report.clone()))
    }
}

fn every(m: &Manifest) -> Option<u32> {
    match m.trigger {
        Trigger::Schedule { every_minutes } => Some(every_minutes),
        _ => None,
    }
}

/// Lends the workspace for one step. It may be a different one by now, or
/// none: then the step is not called.
pub type Access<'a> = &'a dyn Fn(&mut dyn FnMut(&mut Workspace));

/// One fetch of one extension.
#[derive(Debug, Clone)]
pub struct FetchJob {
    /// The data folder it belongs to. A restored backup is other data, even
    /// with the same ids.
    folder: PathBuf,
    mailbox: Option<MailboxGrant>,
    /// The folder the owner picked for it.
    files: Option<PathBuf>,
    from: Option<NaiveDate>,
    once: Option<Arc<Once>>,
    manifest: Manifest,
    script: &'static str,
}

/// Files the owner picked themselves, in a folder of their own: the extension
/// sees nothing next to them.
#[derive(Debug)]
struct Once {
    dir: PathBuf,
    /// Names of files that are no ZIP.
    others: Vec<String>,
}

impl Once {
    fn copy(files: &[PathBuf]) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("easy-bizz-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir)?;
        let mut once = Once {
            dir,
            others: Vec::new(),
        };
        for (i, file) in files.iter().enumerate() {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if !name.to_lowercase().ends_with(".zip") {
                once.others.push(name.into_owned());
                continue;
            }
            let mut to = once.dir.join(name.trim_start_matches('.'));
            if to.exists() {
                to = once.dir.join(format!("{} {name}", i + 1));
            }
            std::fs::copy(file, to)?;
        }
        Ok(once)
    }
}

/// Whether a file is an export of a till: files are dropped where statements
/// of the bank go, too.
#[must_use]
pub fn is_till_export(file: &Path) -> bool {
    let zip = std::fs::File::open(file).ok().map(zip::ZipArchive::new);
    let Some(Ok(zip)) = zip else { return false };
    let table = |name: &str| name.to_lowercase().ends_with("cashpointclosing.csv");
    zip.file_names().any(|n| n.is_ok_and(|n| table(&n)))
}

impl Drop for Once {
    fn drop(&mut self) {
        // Left behind it is only a copy; the system clears the folder.
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl FetchJob {
    /// Runs the extension in `runner`. `mail` is the only thing it reaches
    /// outside the workspace.
    pub fn run(&self, runner: &Runner, mail: &mut dyn MailTransport, access: Access) -> Fetched {
        if let Some(dir) = self.files.as_ref().filter(|dir| !dir.is_dir()) {
            return Fetched {
                extension: self.manifest.id.clone(),
                at: Utc::now(),
                new: 0,
                known: 0,
                remarks: Vec::new(),
                problem: Some(FetchProblem {
                    text: "Der Ordner ist nicht erreichbar.".into(),
                    original: dir.display().to_string(),
                    permanent: false,
                }),
            };
        }
        let limits = Limits {
            timeout_ms: TIMEOUT_MS,
            ..Limits::default()
        };
        let types = TypeRegistry::builtin();
        let mut lent = Lent { job: self, access };
        let mut network = NoNetwork;
        let mut host = HostSide::new(&mut lent, &types, &mut network, limits).with_mail(mail);
        let job = Job {
            script: self.script.into(),
            entry: self.manifest.sandbox.entry.clone().unwrap_or_default(),
            context: json!({
                "extension": self.manifest.id,
                "trigger": "schedule",
                "from": self.from,
                "now": Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            }),
            limits,
        };
        let outcome = runner.run(&job, &mut host);
        let trace = host.trace;
        let count = |what: &str| trace.puts.iter().filter(|p| p.outcome == what).count();
        Fetched {
            extension: self.manifest.id.clone(),
            at: Utc::now(),
            new: count("filed") + count("inbox"),
            known: count("existing"),
            remarks: self
                .once
                .iter()
                .flat_map(|o| &o.others)
                .map(|name| {
                    format!("Nicht übernommen: {name}: Das ist kein DSFinV-K-Export einer Kasse.")
                })
                .chain(
                    trace
                        .logs
                        .into_iter()
                        // The extension's own words for the owner; the host's
                        // warnings are English.
                        .filter(|l| l.level == "warn" && l.message.starts_with("Nicht übernommen"))
                        .map(|l| l.message),
                )
                .collect(),
            problem: outcome.err().map(|f| problem(&f)),
        }
    }
}

/// The workspace as one extension sees it, lent step by step.
struct Lent<'a> {
    job: &'a FetchJob,
    access: Access<'a>,
}

impl Lent<'_> {
    fn step<T>(
        &self,
        f: impl FnOnce(&mut Workspace, &str) -> intake::Result<T>,
    ) -> intake::Result<T> {
        let id = &self.job.manifest.id;
        let mut f = Some(f);
        let mut out = None;
        (self.access)(&mut |ws| {
            if ws.dir == self.job.folder
                && ws.added(id).is_some()
                && let Some(f) = f.take()
            {
                out = Some(f(ws, id));
            }
        });
        out.unwrap_or_else(|| Err(intake::Error::UnknownExtension(id.clone())))
    }
}

impl IntakeHost for Lent<'_> {
    fn manifest(&self) -> &Manifest {
        &self.job.manifest
    }

    fn put(&mut self, put: Put) -> intake::Result<PutOutcome> {
        self.step(|ws, id| {
            // An invoice that is already there, whoever brought it, is not
            // taken in a second time.
            let sha = Sha256::of(&put.original);
            if let Some(d) = ws.vault().documents().find(|d| d.sha256 == sha) {
                return Ok(PutOutcome::Existing { guid: d.guid });
            }
            if let Some(outcome) = ws.known_closing(id, &put)? {
                return Ok(outcome);
            }
            let outcome = ws.intake.put(id, put)?;
            if let Some(guid) = outcome.guid() {
                ws.file_empty_closing(guid)?;
            }
            ws.save()
                .map_err(|e| intake::Error::Io(std::io::Error::other(e.to_string())))?;
            Ok(outcome)
        })
    }

    fn cursor(&self) -> intake::Result<Option<String>> {
        if self.job.once.is_some() {
            return Ok(None);
        }
        self.step(|ws, id| ws.intake.run(id)?.cursor())
    }

    fn set_cursor(&mut self, cursor: &str) -> intake::Result<()> {
        if self.job.once.is_some() {
            return Ok(());
        }
        self.step(|ws, id| ws.intake.run(id)?.set_cursor(cursor))
    }

    fn credential(&self, slot: &str) -> intake::Result<Option<Vec<u8>>> {
        self.step(|ws, id| ws.intake.run(id)?.credential(slot))
    }

    fn folder(&self, slot: &str) -> intake::Result<Option<PathBuf>> {
        let granted = self.step(|ws, id| ws.intake.run(id)?.folder(slot))?;
        Ok(match &self.job.once {
            Some(once) => Some(once.dir.clone()),
            // Never another one than the owner sees in the settings.
            None => granted.filter(|dir| self.job.files.as_ref() == Some(dir)),
        })
    }

    fn mailbox(&self, slot: &str) -> intake::Result<Option<MailboxGrant>> {
        self.step(|ws, id| ws.intake.run(id)?.mailbox(slot))
    }
}

/// A failed fetch in German. The mail client says what went wrong in English
/// only, so this goes by its words; what it does not know stays general.
fn problem(f: &Failure) -> FetchProblem {
    let says = |words: &[&str]| words.iter().any(|w| f.message.contains(w));
    let (permanent, text) = match f.error {
        Some(ErrorKind::MissingMailbox | ErrorKind::MissingCredential) => {
            (true, "Die Zugangsdaten fehlen noch.")
        }
        Some(ErrorKind::MissingFolder) => (true, "Der Ordner fehlt noch."),
        Some(ErrorKind::Imap) if says(&["refused the login"]) => (
            true,
            "Die Anmeldung wurde abgelehnt. Bitte Benutzername und Passwort prüfen. Viele Anbieter verlangen ein App-Passwort.",
        ),
        Some(ErrorKind::Imap) if says(&["does not take a user name and password"]) => (
            true,
            "Dieser Anbieter erlaubt die Anmeldung mit einem Passwort nicht.",
        ),
        Some(ErrorKind::Imap) if says(&["refused to open the folder"]) => (
            true,
            "Den Ordner gibt es in diesem Postfach nicht. Der Posteingang heißt INBOX.",
        ),
        Some(ErrorKind::Imap) if says(&["too many messages"]) => (
            true,
            "In diesem Ordner liegen zu viele E-Mails. Bitte einen eigenen Ordner für Rechnungen verwenden.",
        ),
        Some(ErrorKind::Imap) if says(&["certificate"]) => (
            true,
            "Der Server kann sich nicht ausweisen. Bitte den Namen des Servers prüfen.",
        ),
        Some(ErrorKind::Imap) if says(&[" not found: ", "cannot connect to"]) => (
            false,
            "Der Server ist nicht erreichbar. Bitte seinen Namen und die Internetverbindung prüfen.",
        ),
        Some(ErrorKind::Imap) if says(&["did not answer in time", "closed the connection"]) => (
            false,
            "Der Server antwortet nicht. Bitte später noch einmal versuchen.",
        ),
        Some(ErrorKind::Imap) => (false, "Das Postfach lässt sich nicht lesen."),
        _ if f.limit.as_deref() == Some("timeout") => (
            false,
            "Der Abruf hat zu lange gedauert. Der nächste macht dort weiter.",
        ),
        _ => (false, "Der Abruf ist fehlgeschlagen."),
    };
    FetchProblem {
        text: text.into(),
        // Without the place in the script.
        original: f
            .message
            .split(" (uncaught, at line")
            .next()
            .unwrap_or_default()
            .into(),
        permanent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_offered_package_fits_the_contract() {
        for package in OFFERED {
            let m = manifest(package).unwrap();
            assert!(offered(&m.id).is_ok());
            assert!(!m.bundled && m.network.is_none());
            assert_eq!(m.mailboxes.len() + m.folders.len(), 1);
            let mail = !m.mailboxes.is_empty();
            assert_eq!(slot(&m, CredentialKind::Username).is_ok(), mail);
            assert_eq!(slot(&m, CredentialKind::Password).is_ok(), mail);
            assert!(every(&m).is_some());
            assert_eq!(access(&m).len(), if mail { 4 } else { 3 });
        }
        assert!(offered(MAILBOX).is_ok() && offered(TILL).is_ok());
        assert!(offered("example.intake.other").is_err());
    }
}
