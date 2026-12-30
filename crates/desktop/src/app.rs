//! The [`Backend`] over a real workspace: where its data lies, which one is
//! open, and the core's commands one at a time.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, Utc};
use easy_bizz_app::mail::{MailTransport, NetMail};
use easy_bizz_app::{
    BankStep, BankVisit, FetchJob, Https, KeyStore, Line, NetOutbox, Outbox, ReadError, Reader,
    Runner, Workspace, ZugferdPort,
};
use serde::{Deserialize, Serialize};
use updater::{Found, Mode, Trouble, Updater};
use uuid::Uuid;

use crate::backend::*;
use crate::lang::Language;
use crate::zugferd_port::Zugferd;

/// The folders of the app on this computer.
#[derive(Debug, Clone)]
pub struct Places {
    /// For the data.
    pub data: PathBuf,
    /// For the app's own notes: which data was open last.
    pub config: PathBuf,
    /// For new versions of the program.
    pub updates: PathBuf,
}

impl Places {
    /// Where this operating system keeps them.
    pub fn system() -> Option<Self> {
        Some(Places {
            data: dirs::data_dir()?.join("easy-bizz"),
            config: dirs::config_dir()?.join("easy-bizz"),
            updates: dirs::data_local_dir()?.join("easy-bizz").join("updates"),
        })
    }

    /// All inside one folder.
    pub fn inside(folder: &Path) -> Self {
        Places {
            data: folder.join("data"),
            config: folder.join("config"),
            updates: folder.join("updates"),
        }
    }

    /// Where the updater keeps its things.
    pub fn update_files(&self) -> updater::Files {
        updater::Files {
            folder: self.updates.clone(),
            settings: self.config.join("updates.json"),
        }
    }

    fn note(&self) -> PathBuf {
        self.config.join("easy-bizz.json")
    }

    fn language_note(&self) -> PathBuf {
        self.config.join("language")
    }

    /// The language the person chose, if they did.
    pub fn language(&self) -> Option<Language> {
        let code = fs::read_to_string(self.language_note()).ok()?;
        Language::from_code(code.trim())
    }

    /// Copies for other programs to show; emptied at every start.
    fn copies(&self) -> PathBuf {
        self.data.join("ansicht")
    }

    /// A folder for new data: the first free one.
    fn free(&self) -> PathBuf {
        let name = |n: u32| match n {
            1 => "daten".to_string(),
            n => format!("daten-{n}"),
        };
        (1..)
            .map(|n| self.data.join(name(n)))
            .find(|f| !f.exists())
            .expect("some number is free")
    }

    /// The folder opened last; without a note the usual one, if it has data.
    pub(crate) fn last(&self) -> Option<PathBuf> {
        let note = fs::read(self.note()).ok();
        let note = note.and_then(|b| serde_json::from_slice::<Note>(&b).ok());
        note.map(|n| n.folder)
            .or_else(|| Some(self.data.join("daten")).filter(|f| Workspace::exists(f)))
    }

    fn remember(&self, folder: &Path) -> std::io::Result<()> {
        let note = Note {
            folder: std::path::absolute(folder)?,
        };
        fs::create_dir_all(&self.config)?;
        fs::write(self.note(), serde_json::to_vec_pretty(&note)?)
    }
}

#[derive(Serialize, Deserialize)]
struct Note {
    folder: PathBuf,
}

/// What waits for its recovery key.
enum Locked {
    Folder(PathBuf),
    Backup(PathBuf),
}

struct State {
    workspace: Option<Workspace>,
    locked: Option<Locked>,
    keys: Box<dyn KeyStore>,
}

/// What fetching needs outside the workspace.
struct Outside {
    /// Where an extension's script runs.
    runner: Runner,
    mail: Box<dyn MailTransport + Send>,
}

/// How the program reaches banks.
struct Online {
    /// The number easy-bizz is registered with (Deutsche Kreditwirtschaft).
    product: String,
    line: Arc<dyn Line>,
}

/// A conversation with the bank that waits for the person.
struct Talk {
    visit: BankVisit,
    /// The bank does not want to be asked before.
    ask_from: Instant,
    /// What it wants.
    step: BankTalk,
}

pub struct App {
    places: Places,
    zugferd: Arc<dyn ZugferdPort>,
    /// Held during a fetch, so there is one at a time.
    outside: Mutex<Outside>,
    outbox: Box<dyn Outbox>,
    online: Option<Online>,
    talk: Mutex<Option<Talk>>,
    /// Where PDFs are opened.
    reader: Reader,
    /// Held while a file is read, so there is one at a time.
    reading: Mutex<()>,
    state: Mutex<State>,
    updater: Option<Updater>,
    /// When it looked for a new version, and what came of it.
    looked: Mutex<Option<(DateTime<Utc>, LastLook)>>,
    /// The update is under way: the end of the app is no reason for another.
    handed_over: AtomicBool,
}

/// Sharp in half a window of a fine screen, and good on a whole one.
const PAGE_WIDTH: u32 = 1800;

/// No bank writes a larger statement.
const MAX_STATEMENT: u64 = 64 << 20;

fn io(e: std::io::Error) -> UserError {
    Error::Io(e).into()
}

impl App {
    pub fn new(places: Places, keys: Box<dyn KeyStore>) -> Self {
        App {
            places,
            zugferd: Arc::new(Zugferd),
            outside: Mutex::new(Outside {
                runner: worker(),
                mail: Box::new(NetMail::default()),
            }),
            outbox: Box::new(NetOutbox::default()),
            online: registered().map(|product| Online {
                product,
                line: Arc::new(Https::default()),
            }),
            talk: Mutex::default(),
            reader: std::env::current_exe().map_or(Reader::Here, Reader::Process),
            reading: Mutex::default(),
            state: Mutex::new(State {
                workspace: None,
                locked: None,
                keys,
            }),
            updater: None,
            looked: Mutex::default(),
            handed_over: AtomicBool::new(false),
        }
    }

    /// Looks for new versions; without one it does not.
    pub fn with_updater(mut self, updater: Option<Updater>) -> Self {
        self.updater = updater;
        self
    }

    /// Another mail server and another place for scripts, for tests.
    pub fn with_outside(mut self, runner: Runner, mail: Box<dyn MailTransport + Send>) -> Self {
        self.outside = Mutex::new(Outside { runner, mail });
        self
    }

    /// Another way for mail to go out, for tests.
    pub fn with_outbox(mut self, outbox: Box<dyn Outbox>) -> Self {
        self.outbox = outbox;
        self
    }

    /// Another bank, for tests; without one the program does not offer it.
    pub fn with_bank(mut self, line: Option<Arc<dyn Line>>) -> Self {
        self.online = line.map(|line| Online {
            product: "TEST".into(),
            line,
        });
        self
    }

    /// Another place to read PDFs, for tests.
    pub fn with_reader(mut self, reader: Reader) -> Self {
        self.reader = reader;
        self
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f` on the open workspace.
    fn with<T>(&self, f: impl FnOnce(&mut Workspace) -> easy_bizz_app::Result<T>) -> Result<T> {
        match &mut self.state().workspace {
            Some(ws) => Ok(f(ws)?),
            None => Err(UserError::new("Es sind keine Daten geöffnet.")),
        }
    }

    /// Runs an extension.
    fn run(
        &self,
        job: impl FnOnce(&mut Workspace) -> easy_bizz_app::Result<FetchJob>,
    ) -> Result<Fetched> {
        let mut outside = self.outside.lock().unwrap_or_else(PoisonError::into_inner);
        let Outside { runner, mail } = &mut *outside;
        let job = self.with(job)?;
        // The workspace is free while the mail server takes its time.
        let fetched = job.run(runner, mail.as_mut(), &|step| {
            if let Some(ws) = &mut self.state().workspace {
                step(ws);
            }
        });
        self.with(|ws| ws.fetched(&job, &fetched))?;
        Ok(fetched)
    }

    fn online(&self) -> Result<&Online> {
        let none = || UserError::new("Diese Version von easy-bizz liest keine Bankkonten.");
        self.online.as_ref().ok_or_else(none)
    }

    fn talk(&self) -> MutexGuard<'_, Option<Talk>> {
        self.talk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps what a step of the conversation led to.
    fn went(
        &self,
        talk: &mut Option<Talk>,
        mut visit: BankVisit,
        went: std::result::Result<BankStep, BankProblem>,
    ) -> Result<BankTalk> {
        let step = match went {
            Ok(BankStep::Done) => {
                return Ok(BankTalk::Done(self.with(|ws| ws.bank_visited(visit))?));
            }
            Err(problem) => {
                visit.leave();
                self.with(|ws| ws.bank_visit_failed(&visit, &problem))?;
                return Ok(BankTalk::Failed(problem));
            }
            Ok(BankStep::Device) => BankTalk::Device,
            Ok(BankStep::Approve(challenge)) => BankTalk::Approve(challenge),
            Ok(BankStep::Choose(accounts)) => BankTalk::Choose(accounts),
        };
        let wait = match &step {
            BankTalk::Approve(Challenge {
                proof: Proof::App { wait, .. },
                ..
            }) => *wait,
            _ => Duration::ZERO,
        };
        *talk = Some(Talk {
            visit,
            ask_from: Instant::now() + wait,
            step: step.clone(),
        });
        Ok(step)
    }

    /// The next step of the conversation.
    fn go_on(
        &self,
        step: impl FnOnce(&mut BankVisit) -> std::result::Result<BankStep, BankProblem>,
    ) -> Result<BankTalk> {
        let mut talk = self.talk();
        let Some(mut now) = talk.take() else {
            return Ok(BankTalk::Failed(BankProblem::Expired));
        };
        let went = step(&mut now.visit);
        self.went(&mut talk, now.visit, went)
    }

    fn end_talk(&self, talk: &mut Option<Talk>) -> Result<()> {
        let Some(mut now) = talk.take() else {
            return Ok(());
        };
        now.visit.leave();
        self.with(|ws| ws.bank_visit_failed(&now.visit, &BankProblem::Approval))
    }

    /// Takes what opening gave; a missing key becomes a question.
    fn take(
        &self,
        state: &mut State,
        opened: easy_bizz_app::Result<Workspace>,
        what: Locked,
    ) -> Result<Start> {
        match opened {
            Ok(ws) => {
                self.places.remember(ws.dir()).map_err(io)?;
                state.workspace = Some(ws);
                state.locked = None;
                Ok(Start::Ready)
            }
            Err(Error::KeyMissing) => {
                state.locked = Some(what);
                Ok(Start::KeyNeeded)
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// The number of easy-bizz with the banks. Only official builds have it:
/// whoever builds the program registers their own.
fn registered() -> Option<String> {
    let number = option_env!("EASY_BIZZ_FINTS_PRODUCT").unwrap_or("").trim();
    Some(number.to_owned()).filter(|n| !n.is_empty())
}

/// The argument that makes the app serve one run of an extension instead of
/// opening a window.
pub const WORKER: &str = "worker";

/// Scripts run in a process of their own: this program once more.
fn worker() -> Runner {
    match std::env::current_exe() {
        Ok(program) => Runner::Process {
            program,
            args: vec![WORKER.into()],
        },
        Err(_) => Runner::process("easy-bizz"),
    }
}

/// The folder a person means: the one picked, or the data folder inside it.
fn data_folder(picked: &Path) -> PathBuf {
    let inside = picked.join("daten");
    if !Workspace::exists(picked) && Workspace::exists(&inside) {
        inside
    } else {
        picked.to_owned()
    }
}

impl Backend for App {
    fn updates(&self) -> Option<Updates> {
        let status = self.updater.as_ref()?.status();
        let last = *self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        Some(Updates {
            own: status.own,
            on: status.on,
            ready: status.ready,
            last,
        })
    }

    fn look_for_update(&self) -> Result<()> {
        let Some(updater) = &self.updater else {
            return Ok(());
        };
        updater.tidy();
        let look = match updater.look() {
            Ok(Found::ByHand(version)) => LastLook::Fine(Some(version)),
            Ok(Found::Nothing | Found::Ready(_)) => LastLook::Fine(None),
            Err(trouble) => {
                eprintln!("update: {trouble:?}");
                match trouble {
                    Trouble::Offline(_) => LastLook::Offline,
                    Trouble::Untrusted(_) => LastLook::Untrusted,
                    Trouble::Disk(_) => LastLook::Disk,
                }
            }
        };
        let mut looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        *looked = Some((Utc::now(), look));
        Ok(())
    }

    fn set_updates(&self, on: bool) -> Result<()> {
        let Some(updater) = &self.updater else {
            return Ok(());
        };
        updater.set_on(on).map_err(|e| {
            eprintln!("update: {e:?}");
            UserError::new("Die Einstellung konnte nicht gespeichert werden.")
        })
    }

    fn settled_in(&self) -> Option<News> {
        let updater = self.updater.as_ref()?;
        updater.confirm();
        updater.news()
    }

    fn is_busy(&self) -> bool {
        fn held<T>(lock: &Mutex<T>) -> bool {
            matches!(lock.try_lock(), Err(TryLockError::WouldBlock))
        }
        held(&self.state) || held(&self.outside) || held(&self.reading) || held(&self.talk)
    }

    fn talks_to_bank(&self) -> bool {
        // Held while the bank answers: then it waits for nobody.
        self.talk.try_lock().is_ok_and(|talk| talk.is_some())
    }

    fn update_and_reopen(&self) -> Result<()> {
        let done = match &self.updater {
            Some(updater) => updater.hand_over(Mode::Show),
            None => return Ok(()),
        };
        done.map_err(|e| {
            eprintln!("update: {e:?}");
            UserError::new("Das Update konnte nicht gestartet werden.")
        })?;
        self.handed_over.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn ends(&self) {
        if let Some(updater) = &self.updater
            && !self.handed_over.swap(true, Ordering::SeqCst)
        {
            updater.at_close();
        }
    }

    fn keep_language(&self, language: Language) -> Result<()> {
        fs::create_dir_all(&self.places.config).map_err(io)?;
        fs::write(self.places.language_note(), language.code()).map_err(io)
    }

    fn start(&self) -> Result<Start> {
        let mut state = self.state();
        if state.locked.is_some() {
            return Ok(Start::KeyNeeded);
        }
        if state.workspace.is_some() {
            return Ok(Start::Ready);
        }
        // Left from the last time: readable copies of sealed files.
        let _ = fs::remove_dir_all(self.places.copies());
        let Some(folder) = self.places.last() else {
            return Ok(Start::New);
        };
        if !Workspace::exists(&folder) {
            return Err(
                UserError::new("Ihre Daten wurden nicht gefunden.").detail(format!(
                    "Sie lagen im Ordner {}. Ist ein Laufwerk nicht angeschlossen?",
                    folder.display()
                )),
            );
        }
        let opened = Workspace::open_with(&folder, state.keys.as_ref(), self.zugferd.clone());
        self.take(&mut state, opened, Locked::Folder(folder))
    }

    fn create(&self, company: &Company) -> Result<()> {
        let mut settings = Settings {
            company: company.clone(),
            ..Settings::default()
        };
        // Before anything is on disk.
        let problems = settings.check();
        if !problems.is_empty() {
            return Err(UserError::fields(problems));
        }
        let mut state = self.state();
        let folder = self.places.free();
        let mut ws = Workspace::create_with(&folder, state.keys.as_ref(), self.zugferd.clone())?;
        ws.set_settings(settings)?;
        self.places.remember(&folder).map_err(io)?;
        state.workspace = Some(ws);
        Ok(())
    }

    fn open_folder(&self, folder: &Path) -> Result<Start> {
        let folder = data_folder(folder);
        let mut state = self.state();
        let opened = Workspace::open_with(&folder, state.keys.as_ref(), self.zugferd.clone());
        self.take(&mut state, opened, Locked::Folder(folder))
    }

    fn restore(&self, backup: &Path) -> Result<Start> {
        let mut state = self.state();
        let opened = Workspace::restore(
            backup,
            &self.places.free(),
            state.keys.as_ref(),
            None,
            self.zugferd.clone(),
        );
        self.take(&mut state, opened, Locked::Backup(backup.into()))
    }

    fn unlock(&self, recovery_key: &str) -> Result<()> {
        let mut state = self.state();
        let keys = state.keys.as_ref();
        let opened = match &state.locked {
            Some(Locked::Folder(folder)) => {
                Workspace::open_with_recovery_key(folder, keys, recovery_key, self.zugferd.clone())
            }
            Some(Locked::Backup(file)) => Workspace::restore(
                file,
                &self.places.free(),
                keys,
                Some(recovery_key),
                self.zugferd.clone(),
            ),
            None => return Ok(()),
        };
        let ws = opened.map_err(|e| match e {
            Error::RecoveryKey | Error::WrongKey => UserError {
                fields: vec![FieldProblem {
                    field: "key".into(),
                    message: e.to_string(),
                }],
                ..UserError::new(e.to_string())
            },
            e => e.into(),
        })?;
        self.places.remember(ws.dir()).map_err(io)?;
        state.workspace = Some(ws);
        state.locked = None;
        Ok(())
    }

    fn forget_locked(&self) -> Result<Start> {
        let mut state = self.state();
        state.locked = None;
        Ok(match state.workspace {
            Some(_) => Start::Ready,
            None => Start::New,
        })
    }

    fn recovery_key(&self) -> Result<String> {
        self.with(|ws| Ok(ws.recovery_key()))
    }

    fn backup(&self, file: &Path) -> Result<()> {
        self.with(|ws| ws.backup(file))
    }

    fn last_backup(&self) -> Result<Option<DateTime<Utc>>> {
        self.with(|ws| Ok(ws.last_backup()))
    }

    fn unsaved_since(&self) -> Result<Option<DateTime<Utc>>> {
        self.with(|ws| Ok(ws.unsaved_since()))
    }

    fn folder(&self) -> Result<PathBuf> {
        self.with(|ws| Ok(ws.dir().to_owned()))
    }

    fn settings(&self) -> Result<Settings> {
        self.with(|ws| Ok(ws.settings().clone()))
    }

    fn save_settings(&self, settings: &Settings) -> Result<()> {
        self.with(|ws| ws.set_settings(settings.clone()))
    }

    fn chart_fixed(&self) -> Result<bool> {
        self.with(|ws| Ok(ws.chart_fixed()))
    }

    fn logo(&self) -> Result<Option<Vec<u8>>> {
        self.with(|ws| ws.logo())
    }

    fn set_logo(&self, file: &Path) -> Result<()> {
        self.with(|ws| ws.set_logo(file))
    }

    fn remove_logo(&self) -> Result<()> {
        self.with(Workspace::remove_logo)
    }

    fn next_number(&self) -> Result<String> {
        self.with(|ws| Ok(ws.next_number()))
    }

    fn set_next_number(&self, next: u32) -> Result<()> {
        self.with(|ws| ws.set_next_number(next))
    }

    fn invoices(&self, filter: &Filter) -> Result<Vec<InvoiceRow>> {
        self.with(|ws| Ok(ws.invoices(filter)))
    }

    fn invoice(&self, id: InvoiceId) -> Result<InvoiceDetail> {
        self.with(|ws| ws.invoice(id))
    }

    fn set_paid(&self, id: InvoiceId, day: Option<NaiveDate>) -> Result<()> {
        self.with(|ws| ws.set_paid(id, day))
    }

    fn import(&self, files: &[PathBuf]) -> Result<Vec<ImportedFile>> {
        let mut out = Vec::new();
        for file in files {
            // One at a time, so the other screens get their turn.
            let result = self.with(|ws| match ws.import_file(file) {
                Err(Error::Io(e)) => Ok(Imported::Unreadable {
                    reason: io_text(&e),
                }),
                other => other,
            })?;
            let name = file.file_name().unwrap_or(file.as_os_str());
            out.push(ImportedFile {
                name: name.to_string_lossy().into_owned(),
                result,
            });
        }
        Ok(out)
    }

    fn view_copy(&self, id: InvoiceId) -> Result<PathBuf> {
        let folder = self.places.copies().join(id.to_string());
        private_folder(&folder).map_err(io)?;
        self.with(|ws| {
            let name = ws.invoice(id)?.file.name;
            let name = Path::new(&name).file_name().unwrap_or("rechnung".as_ref());
            let file = folder.join(name);
            ws.export_original(id, &file)?;
            Ok(file)
        })
    }

    fn save_copy(&self, id: InvoiceId, file: &Path) -> Result<()> {
        self.with(|ws| ws.export_original(id, file))
    }

    fn customers(&self) -> Result<Vec<Customer>> {
        self.with(|ws| Ok(ws.customers().to_vec()))
    }

    fn drafts(&self) -> Result<Vec<Draft>> {
        self.with(|ws| Ok(ws.drafts().to_vec()))
    }

    fn save_draft(&self, draft: &Draft) -> Result<Uuid> {
        self.with(|ws| ws.save_draft(draft.clone()))
    }

    fn delete_draft(&self, id: Uuid) -> Result<()> {
        self.with(|ws| ws.delete_draft(id))
    }

    fn preview(&self, draft: &Draft) -> Result<Preview> {
        self.with(|ws| Ok(ws.preview(draft)))
    }

    fn check_draft(&self, draft: &Draft) -> Result<Vec<FieldProblem>> {
        self.with(|ws| ws.check_draft(draft))
    }

    fn issue(&self, draft: Uuid) -> Result<InvoiceId> {
        self.with(|ws| ws.issue(draft))
    }

    fn cancel(&self, id: InvoiceId) -> Result<InvoiceId> {
        self.with(|ws| ws.cancel(id))
    }

    fn months(&self) -> Result<Vec<Month>> {
        self.with(|ws| Ok(ws.months()))
    }

    fn postings(&self, month: Period) -> Result<Vec<PostingRow>> {
        self.with(|ws| Ok(ws.postings(Some(month))))
    }

    fn accounts(&self, direction: Direction) -> Result<Vec<AccountInfo>> {
        self.with(|ws| Ok(ws.accounts(direction)))
    }

    fn proposal(&self, id: InvoiceId) -> Result<Proposal> {
        self.with(|ws| ws.proposal(id))
    }

    fn book(&self, id: InvoiceId, booking: &Booking) -> Result<usize> {
        self.with(|ws| {
            match ws.invoice(id)?.row.status {
                Status::Booked | Status::Locked => ws.correct(id, booking)?,
                _ => ws.confirm(id, booking)?,
            }
            if booking.remember {
                ws.accept_like(id)
            } else {
                Ok(0)
            }
        })
    }

    fn set_aside(&self, id: InvoiceId) -> Result<()> {
        self.with(|ws| ws.set_aside(id))
    }

    fn read_next(&self) -> Result<bool> {
        let _one = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        let job = match &mut self.state().workspace {
            Some(ws) => ws.next_to_read()?,
            None => None,
        };
        let Some(job) = job else {
            return Ok(false);
        };
        let found = job.run(&self.reader);
        self.with(|ws| ws.read(&job, found))?;
        Ok(true)
    }

    fn queue(&self) -> Result<Queue> {
        self.with(|ws| Ok(ws.queue()))
    }

    fn suggestion(&self, id: InvoiceId) -> Result<Option<Suggestion>> {
        self.with(|ws| Ok(ws.suggestion(id).cloned()))
    }

    fn page(&self, id: InvoiceId, page: usize) -> Result<Page> {
        let (bytes, turns) = self.with(|ws| {
            let turns = ws.suggestion(id).map(|s| s.turns.clone());
            Ok((ws.original(id)?, turns.unwrap_or_default()))
        })?;
        let turn = |page: usize| turns.get(page).copied().unwrap_or_default();
        let drawn = self.reader.picture(bytes, page, PAGE_WIDTH, turn(page));
        let (png, mut shapes) = drawn.map_err(|e| match e {
            ReadError::Locked => UserError::new("Die PDF ist mit einem Passwort geschützt."),
            _ => UserError::new("PDF kann nicht angezeigt werden."),
        })?;
        for (page, shape) in shapes.iter_mut().enumerate() {
            if turn(page) % 2 == 1 {
                *shape = 1.0 / *shape;
            }
        }
        Ok(Page { png, shapes })
    }

    fn confirm_details(&self, id: InvoiceId, details: &Details) -> Result<Status> {
        self.with(|ws| ws.confirm_details(id, details.clone()))
    }

    fn sort_out(&self, aside: &[InvoiceId], keep: &[InvoiceId]) -> Result<()> {
        self.with(|ws| {
            for id in aside {
                ws.set_aside(*id)?;
            }
            ws.keep_for_review(keep)
        })
    }

    fn take_back(&self, ids: &[InvoiceId]) -> Result<()> {
        self.with(|ws| ws.take_back(ids))
    }

    fn export_blockers(&self, month: Period) -> Result<Vec<String>> {
        self.with(|ws| Ok(ws.export_blockers(month)))
    }

    fn export_datev(&self, month: Period, folder: &Path) -> Result<ExportRecord> {
        self.with(|ws| ws.datev_export(month, folder))
    }

    fn has_bank(&self) -> Result<bool> {
        self.with(|ws| Ok(ws.has_bank()))
    }

    fn bank_accounts(&self) -> Result<Vec<BankAccount>> {
        self.with(|ws| Ok(ws.bank_accounts().to_vec()))
    }

    fn import_statements(&self, files: &[PathBuf], accept: &[String]) -> Result<StatementImport> {
        let mut read = Vec::new();
        let mut problems = Vec::new();
        for file in files {
            let name = file.file_name().unwrap_or(file.as_os_str());
            let name = name.to_string_lossy().into_owned();
            // One byte more than is allowed: enough to say that it is too
            // large.
            let bytes = fs::File::open(file).and_then(|f| {
                let mut bytes = Vec::new();
                f.take(MAX_STATEMENT + 1).read_to_end(&mut bytes)?;
                Ok(bytes)
            });
            match bytes {
                Ok(bytes) => read.push((name, bytes)),
                Err(e) => problems.push((name, io_text(&e))),
            }
        }
        let mut done = self.with(|ws| ws.import_statements(&read, accept))?;
        done.problems.extend(problems);
        Ok(done)
    }

    fn statement_folder(&self) -> Result<Option<PathBuf>> {
        self.with(|ws| Ok(ws.statement_folder().map(Path::to_owned)))
    }

    fn set_statement_folder(&self, folder: Option<&Path>) -> Result<()> {
        self.with(|ws| ws.set_statement_folder(folder.map(Path::to_owned)))
    }

    fn read_statement_folder(&self, accept: &[String]) -> Result<StatementImport> {
        self.with(|ws| ws.read_statement_folder(accept))
    }

    fn decline_account(&self, iban: &str) -> Result<()> {
        self.with(|ws| ws.decline_account(iban))
    }

    fn remove_account(&self, iban: &str) -> Result<()> {
        self.with(|ws| ws.remove_account(iban))
    }

    fn has_online_banking(&self) -> bool {
        self.online.is_some()
    }

    fn bank_logins(&self) -> Result<Vec<Login>> {
        self.with(|ws| Ok(ws.bank_logins()))
    }

    fn sign_in_at_bank(&self, bank: &str, user: &str, pin: &str) -> Result<BankTalk> {
        let online = self.online()?;
        let mut talk = self.talk();
        self.end_talk(&mut talk)?;
        let mut visit = self.with(|ws| ws.new_bank_visit(bank, user, pin))?;
        // The workspace is free while the bank takes its time.
        let went = visit.start(&online.product, online.line.clone());
        self.went(&mut talk, visit, went)
    }

    fn read_bank(&self, login: LoginId, pin: Option<&str>) -> Result<BankTalk> {
        let online = self.online()?;
        let mut talk = self.talk();
        self.end_talk(&mut talk)?;
        let mut visit = self.with(|ws| ws.bank_visit(login, pin))?;
        let went = visit.start(&online.product, online.line.clone());
        self.went(&mut talk, visit, went)
    }

    fn name_tan_device(&self, name: &str) -> Result<BankTalk> {
        self.go_on(|visit| visit.device(name))
    }

    fn send_tan(&self, tan: &str) -> Result<BankTalk> {
        self.go_on(|visit| visit.tan(tan))
    }

    fn await_approval(&self) -> Result<BankTalk> {
        const MOMENT: Duration = Duration::from_millis(700);
        let left = match self.talk().as_ref() {
            Some(talk) => talk.ask_from.saturating_duration_since(Instant::now()),
            None => return Ok(BankTalk::Failed(BankProblem::Expired)),
        };
        // Short, so that a person who gives up is not kept waiting.
        std::thread::sleep(left.min(MOMENT));
        if left > MOMENT
            && let Some(talk) = self.talk().as_ref()
        {
            return Ok(talk.step.clone());
        }
        self.go_on(BankVisit::approved)
    }

    fn choose_accounts(&self, ibans: Vec<String>) -> Result<BankTalk> {
        self.go_on(|visit| visit.choose(ibans))
    }

    fn leave_bank(&self) -> Result<()> {
        self.end_talk(&mut self.talk())
    }

    fn read_banks_due(&self) -> Result<Vec<(Login, BankTalk)>> {
        let Some(online) = &self.online else {
            return Ok(Vec::new());
        };
        // A person is talking to the bank: another time.
        let mut talk = match self.talk.try_lock() {
            Ok(talk) if talk.is_none() => talk,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            _ => return Ok(Vec::new()),
        };
        let due = match &self.state().workspace {
            Some(ws) => ws.banks_due(),
            None => return Ok(Vec::new()),
        };
        let mut all = Vec::new();
        for id in due {
            let mut visit = self.with(|ws| ws.bank_visit(id, None))?;
            let went = match visit.start(&online.product, online.line.clone()) {
                // For that a person has to be there.
                Ok(step) if step != BankStep::Done => Err(BankProblem::Approval),
                went => went,
            };
            let went = self.went(&mut talk, visit, went)?;
            let logins = self.with(|ws| Ok(ws.bank_logins()))?;
            all.extend(logins.into_iter().find(|l| l.id == id).map(|l| (l, went)));
        }
        Ok(all)
    }

    fn set_bank_daily(&self, login: LoginId, daily: bool) -> Result<()> {
        self.with(|ws| ws.set_bank_daily(login, daily))
    }

    fn payments(&self) -> Result<Vec<PaymentRow>> {
        self.with(|ws| Ok(ws.payments()))
    }

    fn to_settle_with(&self, payment: PaymentId) -> Result<Vec<OpenInvoice<InvoiceId>>> {
        self.with(|ws| ws.to_settle_with(payment))
    }

    fn settle(&self, payment: PaymentId, parts: Vec<Part<InvoiceId>>) -> Result<()> {
        self.with(|ws| ws.settle(payment, parts))
    }

    fn settle_as_suggested(&self, shown: &[(PaymentId, Vec<Part<InvoiceId>>)]) -> Result<()> {
        self.with(|ws| ws.settle_as_suggested(shown))
    }

    fn settle_as_other(&self, payment: PaymentId, always: bool) -> Result<usize> {
        self.with(|ws| ws.settle_as_other(payment, always))
    }

    fn unsettle(&self, payment: PaymentId) -> Result<()> {
        self.with(|ws| ws.unsettle(payment))
    }

    fn paid_by(&self, invoice: InvoiceId) -> Result<Vec<PaidBy>> {
        self.with(|ws| Ok(ws.paid_by(invoice)))
    }

    fn extensions(&self) -> Result<Vec<Extension>> {
        self.with(|ws| ws.extensions())
    }

    fn add_extension(&self, id: &str) -> Result<()> {
        self.with(|ws| ws.add_extension(id))
    }

    fn remove_extension(&self, id: &str) -> Result<()> {
        self.with(|ws| ws.remove_extension(id))
    }

    fn set_mail_account(&self, id: &str, account: &MailAccount, password: &str) -> Result<()> {
        self.with(|ws| ws.set_mail_account(id, account, password))
    }

    fn closings(&self, month: Option<Period>) -> Result<Vec<ClosingRow>> {
        self.with(|ws| Ok(ws.closings(month)))
    }

    fn closing(&self, id: InvoiceId) -> Result<ClosingRow> {
        self.with(|ws| ws.closing(id))
    }

    fn closing_gaps(&self) -> Result<Vec<ClosingGap>> {
        self.with(|ws| Ok(ws.closing_gaps()))
    }

    fn closing_accounts(&self) -> Result<Vec<AccountInfo>> {
        self.with(|ws| Ok(ws.closing_accounts()))
    }

    fn confirm_closing(
        &self,
        id: InvoiceId,
        answers: &[(Ask, u32)],
        remember: bool,
    ) -> Result<usize> {
        self.with(|ws| ws.confirm_closing(id, answers, remember))
    }

    fn set_closing_aside(&self, id: InvoiceId) -> Result<()> {
        self.with(|ws| ws.set_closing_aside(id))
    }

    fn reopen_closing(&self, id: InvoiceId) -> Result<()> {
        self.with(|ws| ws.reopen_closing(id))
    }

    fn read_closings(&self, files: &[PathBuf]) -> Result<Fetched> {
        self.run(|ws| ws.file_job(TILL, files))
    }

    fn set_till_folder(&self, folder: Option<&Path>, from: Option<NaiveDate>) -> Result<()> {
        self.with(|ws| {
            ws.add_extension(TILL)?;
            ws.set_extension_folder(TILL, folder, from)
        })
    }

    fn fetch(&self, id: &str) -> Result<Fetched> {
        self.run(|ws| ws.fetch_job(id))
    }

    fn fetch_due(&self) -> Result<Vec<Fetched>> {
        let due = match &self.state().workspace {
            Some(ws) => ws.due_fetches(chrono::Utc::now()),
            None => Vec::new(),
        };
        due.iter().map(|id| self.fetch(id)).collect()
    }

    fn smtp_account(&self) -> Result<Option<SmtpAccount>> {
        self.with(|ws| Ok(ws.smtp_account().cloned()))
    }

    fn set_smtp_account(&self, account: &SmtpAccount, password: &str) -> Result<()> {
        // The workspace is free while the mail server takes its time.
        let (account, password) = self.with(|ws| ws.complete_smtp_account(account, password))?;
        self.outbox.check(&account, &password)?;
        self.with(|ws| ws.set_smtp_account(&account, &password))
    }

    fn remove_smtp_account(&self) -> Result<()> {
        self.with(Workspace::remove_smtp_account)
    }

    fn customer_email(&self, id: InvoiceId) -> Result<Option<String>> {
        self.with(|ws| ws.customer_email(id))
    }

    fn last_sent(&self, id: InvoiceId) -> Result<Option<Sent>> {
        self.with(|ws| Ok(ws.last_sent(id).cloned()))
    }

    fn send(&self, id: InvoiceId, letter: &Letter) -> Result<Sent> {
        let job = self.with(|ws| ws.send_job(id, letter))?;
        let sent = job.run(self.outbox.as_ref())?;
        self.with(|ws| ws.sent(&job, sent.clone()))?;
        Ok(sent)
    }
}

/// A folder only this user can look into.
fn private_folder(folder: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}
