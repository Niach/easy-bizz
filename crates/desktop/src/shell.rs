//! The window's content: the navigation bar, the one place for notices, and
//! the open screen. It carries events from the surfaces to the routes and
//! their answers back.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use eui_core::express::compile;
use eui_core::format::Formatter;
use eui_core::surface::{Frame, SurfaceCommand};
use eui_core::theme::{Mode, ResolvedTheme};
use eui_gpui::host::{ActionEvent, HostPlugin, InputEvent};
use eui_gpui::runtime::{ExponentialHost, HostIssue, HostOptions};
use eui_gpui::view::SurfaceView;
use futures::channel::oneshot;
use gpui::{
    App, Context, Div, Entity, ExternalPaths, FocusHandle, KeyBinding, PathPromptOptions, Pixels,
    ScrollHandle, SharedString, WeakEntity, Window, WindowAppearance, actions, canvas, div, point,
    prelude::*, px,
};
use serde_json::{Map, Value, json};

use crate::backend::{
    Backend, BankProblem, BankTalk, Fetched, LastLook, Login, Result, StatementImport, TILL,
    UserError, Version, is_till_export, release_page,
};
use crate::format::GermanFormatter;
use crate::lang::{self, said, t};
use crate::paper::{self, Paper};
use crate::router::{self, Action, Ask, CHANGE, FIELD, Go, Notice, OPEN, Request, Tone, Update};
use crate::screens::{
    BACK, DOWNLOAD, EXPORTS, IMPORT, READ_BANK, READ_FOLDER, STATEMENTS, Screen, UPDATE,
    bank_offer, bank_waits, closing_summary, fetch_summary, statement_summary, update_news,
};
use crate::theme::{self, Appearance};
use crate::tr;
use crate::{icons, strings};

const BAR: &str = "leiste";
const NOTICE: &str = "hinweis";
const BAR_SURFACE: &str = include_str!("../surfaces/leiste.a2ui");
const NOTICE_SURFACE: &str = include_str!("../surfaces/hinweis.a2ui");

/// The content column: its widest extent and the space around it.
const CONTENT_WIDTH: f32 = 1088.0;
const CONTENT_PADDING: f32 = 32.0;
const CONTENT_SIDE: f32 = 56.0;
/// A window narrower than this spends its width on the content instead.
const ROOMY: f32 = 1100.0;
/// From here on a page fits beside its form.
const BESIDE: f32 = 1040.0;
/// The notice: its width, its distance from the window's edge, and the room
/// the content leaves for it at its end.
const NOTICE_WIDTH: f32 = 600.0;
const NOTICE_SPACE: f32 = 24.0;
const NOTICE_ROOM: f32 = 136.0;
/// The buttons at the foot of a screen that has the whole window.
const FOOT: f32 = 72.0;

/// How long a notice about something that worked stays.
const NOTICE_TIME: Duration = Duration::from_secs(8);
/// The same with a button in it: that takes a moment more.
const OFFER_TIME: Duration = Duration::from_secs(20);

/// How often the app looks whether an extension's next fetch is due.
const FETCH_TICK: Duration = Duration::from_secs(60);

/// How often the app looks for a PDF to read, and how often the list says
/// how far it is.
const READ_TICK: Duration = Duration::from_secs(3);

/// How long after the start the app looks for a new version, how often then,
/// and when again if there was no network.
const FIRST_LOOK: Duration = Duration::from_secs(10);
const LOOK_AGAIN: Duration = Duration::from_secs(6 * 60 * 60);
const LOOK_SOON: Duration = Duration::from_secs(30 * 60);
/// How often the app looks whether it may close for an update.
const LEAVE_TICK: Duration = Duration::from_millis(250);

/// The room a field reached by Tab keeps to the edge of the content.
const FOCUS_SPACE: f32 = 40.0;

const KEYS: &str = "EasyBizz";
/// A text field on a screen: one of several lines would type the Tab.
const FIELD_KEYS: &str = "EasyBizz > Input && !ExponentialUiModal";

actions!(
    easy_bizz,
    [NextField, PreviousField, PageUp, PageDown, OtherSide, Leave]
);

/// Tab goes through everything one can press or fill in. gpui-component's own
/// Tab, bound for the whole window, knows text fields only. An open dialog
/// keeps its keys to itself.
pub(crate) fn bind_keys(cx: &mut App) {
    for keys in [KEYS, FIELD_KEYS] {
        cx.bind_keys([
            KeyBinding::new("tab", NextField, Some(keys)),
            KeyBinding::new("shift-tab", PreviousField, Some(keys)),
            KeyBinding::new("pageup", PageUp, Some(keys)),
            KeyBinding::new("pagedown", PageDown, Some(keys)),
            KeyBinding::new("f6", OtherSide, Some(keys)),
        ]);
    }
    cx.bind_keys([KeyBinding::new("escape", Leave, Some(KEYS))]);
}

/// Something the person did, and waits for.
fn is_action(request: &Request) -> bool {
    ![OPEN, CHANGE, FIELD].contains(&request.event.as_str())
}

/// Where surface events enter the shell.
struct Events(WeakEntity<Shell>);

/// The room a surface leaves for the [`Paper`].
const PAPER: &str = "paper";

impl Events {
    /// After the surface's own update: the shell writes to that surface.
    fn send(&self, cx: &mut App, f: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static) {
        let shell = self.0.clone();
        cx.defer(move |cx| {
            let _ = shell.update(cx, f);
        });
    }
}

impl HostPlugin for Events {
    fn icon(&self, name: &str) -> Option<SharedString> {
        icons::path(name)
    }

    fn on_action(&self, event: &ActionEvent, cx: &mut App) {
        let event = event.clone();
        self.send(cx, move |shell, cx| shell.action(&event, cx));
    }

    fn on_input(&self, event: &InputEvent, cx: &mut App) {
        let surface = event.surface_id.clone();
        // The rest of a screen's data is what it shows, not what it keeps.
        let form = event.path.as_deref().is_some_and(|p| {
            let p = p.trim_start_matches('/');
            p == "form" || p.starts_with("form/")
        });
        self.send(cx, move |shell, cx| {
            if let Some(screen) = Screen::from_id(&surface) {
                if form {
                    shell.typed.insert(screen);
                }
                if screen.route(CHANGE).is_some() {
                    shell.enqueue(Request::new(screen, CHANGE), cx);
                }
            }
        });
    }
}

/// What a system dialog gives back.
enum Answer {
    Paths(oneshot::Receiver<gpui::Result<Option<Vec<PathBuf>>>>),
    File(oneshot::Receiver<gpui::Result<Option<PathBuf>>>),
}

/// A screen's requests run one after the other, so an older answer never
/// overwrites a newer one. Screens do not wait for each other.
#[derive(Default)]
struct Queue {
    running: Option<Request>,
    waiting: VecDeque<Request>,
}

impl Queue {
    /// Whether `request` is the second half of a double click.
    fn repeats(&self, request: &Request) -> bool {
        let same = |r: &Request| {
            r.event == request.event && r.values == request.values && r.paths == request.paths
        };
        let again = request.event == OPEN || request.event == CHANGE;
        self.waiting.iter().any(same) || (!again && self.running.as_ref().is_some_and(same))
    }
}

pub struct Shell {
    backend: Arc<dyn Backend>,
    host: Entity<ExponentialHost>,
    theme: Arc<ResolvedTheme>,
    appearance: Appearance,
    mode: Mode,
    screen: Screen,
    /// Where the app goes once its data is open.
    home: Screen,
    /// How far each screen is scrolled.
    scrolls: HashMap<Screen, ScrollHandle>,
    /// Takes the keys while no field has them.
    focus: FocusHandle,
    /// Another screen is open: Tab starts there, not where it was pressed.
    unfocus: bool,
    /// What an answer gave the keys to, once it is painted.
    focus_on: Option<(Screen, String)>,
    /// What an answer brings into view, once it is painted.
    reveal: Option<(Screen, String)>,
    /// The field of [`Screen::Review`] that has the keys.
    field: Option<&'static str>,
    /// The page of a PDF beside its form.
    paper: Entity<Paper>,
    /// Where it lies, as the surface was painted last.
    paper_room: Option<Frame>,
    notice: bool,
    /// The button in it.
    offer: Option<Action>,
    /// Counts the notices, so a timer closes only its own.
    notices: usize,
    queues: HashMap<Screen, Queue>,
    /// It was said that the folder has statements of a new account.
    asked_account: bool,
    /// Something was typed there that is not saved.
    typed: HashSet<Screen>,
    /// The new version that was said.
    told: Option<Version>,
    /// It ends for an update as soon as nothing runs any more.
    leaving: bool,
    /// The window was painted, and the core answered: this version works.
    painted: bool,
    settled: bool,
}

/// A surface as A2UI messages, in the app's language.
fn messages(id: &str) -> Vec<Value> {
    let compiled = match id {
        BAR => compile(BAR_SURFACE, id),
        NOTICE => compile(NOTICE_SURFACE, id),
        id => Screen::from_id(id).map_or(Ok(Vec::new()), Screen::messages),
    };
    let mut messages = compiled.unwrap_or_else(|e| panic!("{id}: {e}"));
    messages.iter_mut().for_each(lang::surface);
    messages
}

impl Shell {
    pub fn new(
        backend: Arc<dyn Backend>,
        screen: Screen,
        appearance: Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = theme::load().unwrap_or_else(|issues| panic!("theme.json: {issues:#?}"));
        let mode = appearance.mode(window.appearance());
        theme::apply(&theme, mode, cx);

        let paper = cx.new(|_| Paper::new(backend.clone()));
        cx.subscribe(&paper, |this, _, said: &paper::Said, cx| {
            this.paper_said(said, cx);
        })
        .detach();

        let options = HostOptions {
            theme: Some(theme.clone()),
            mode,
            formatter: Some(Arc::new(GermanFormatter)),
            plugin: Rc::new(Events(cx.weak_entity())),
            on_issue: Some(Rc::new(|issue| eprintln!("surface issue: {issue:?}"))),
            lift_layers: true,
            ..Default::default()
        };
        let host = cx.new(|cx| ExponentialHost::new(options, cx));
        cx.observe(&host, |_, _, cx| cx.notify()).detach();
        cx.observe_window_appearance(window, |this, window, cx| {
            this.follow(window.appearance(), cx);
        })
        .detach();

        let focus = cx.focus_handle();
        // The field that had the keys is gone, with its form.
        cx.on_focus_lost(window, |this, window, cx| {
            window.focus(&this.focus, cx);
        })
        .detach();

        let mut shell = Shell {
            backend,
            host,
            theme,
            appearance,
            mode,
            screen: Screen::Setup,
            home: screen,
            scrolls: HashMap::new(),
            focus,
            unfocus: true,
            focus_on: None,
            field: None,
            reveal: None,
            paper,
            paper_room: None,
            notice: false,
            offer: None,
            notices: 0,
            queues: HashMap::new(),
            asked_account: false,
            typed: HashSet::new(),
            told: None,
            leaving: false,
            painted: false,
            settled: false,
        };
        for id in [BAR, NOTICE] {
            shell.create(id, messages(id), cx);
        }
        shell.open(Screen::Setup, cx);
        shell.fetch_on_time(cx);
        shell.read_in_the_background(cx);
        shell.look_for_updates(cx);
        shell
    }

    /// Reads the plain PDFs that wait, one after the other, as long as the
    /// window is open. The list says how far it is.
    fn read_in_the_background(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // Read, and not said yet.
            let mut unsaid = false;
            let mut said = std::time::Instant::now();
            loop {
                let Ok((backend, leaving)) =
                    this.update(cx, |this, _| (this.backend.clone(), this.leaving))
                else {
                    return;
                };
                if leaving {
                    cx.background_executor().timer(READ_TICK).await;
                    continue;
                }
                let next = cx.background_spawn(async move { backend.read_next() });
                let more = next.await.unwrap_or(false);
                unsaid |= more;
                if unsaid && (!more || said.elapsed() >= READ_TICK) {
                    (unsaid, said) = (false, std::time::Instant::now());
                    let told = this.update(cx, |this, cx| {
                        if this.screen == Screen::Invoices {
                            this.enqueue(Request::new(Screen::Invoices, OPEN), cx);
                        }
                    });
                    if told.is_err() {
                        return;
                    }
                }
                if !more {
                    cx.background_executor().timer(READ_TICK).await;
                }
            }
        })
        .detach();
    }

    /// Fetches in the background as long as the window is open. New invoices
    /// are said; so is what the person has to put right.
    fn fetch_on_time(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FETCH_TICK).await;
                let Ok((backend, leaving)) =
                    this.update(cx, |this, _| (this.backend.clone(), this.leaving))
                else {
                    return;
                };
                if leaving {
                    continue;
                }
                let due = cx.background_spawn(async move { backend.fetch_due() });
                let fetched = due.await;
                let told = this.update(cx, |this, cx| match fetched {
                    Ok(fetched) => fetched.iter().for_each(|f| this.tell_fetched(f, cx)),
                    Err(e) => eprintln!("fetch: {} {}", e.title, e.detail),
                });
                if told.is_err() {
                    return;
                }
                let _ = this.update(cx, |this, cx| this.read_statements(cx));
                let Ok(backend) = this.update(cx, |this, _| this.backend.clone()) else {
                    return;
                };
                let read = cx.background_spawn(async move { backend.read_banks_due() });
                let read = read.await;
                let _ = this.update(cx, |this, cx| match read {
                    Ok(read) => read.iter().for_each(|(l, t)| this.tell_bank(l, t, cx)),
                    Err(e) => eprintln!("bank: {} {}", e.title, e.detail),
                });
            }
        })
        .detach();
    }

    /// Looks for new versions in the background, and says when one is ready.
    fn look_for_updates(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_LOOK).await;
            loop {
                let Ok(backend) = this.update(cx, |this, _| this.backend.clone()) else {
                    return;
                };
                let look = cx.background_spawn(async move {
                    if backend.updates().is_some_and(|u| u.on)
                        && let Err(e) = backend.look_for_update()
                    {
                        eprintln!("update: {}", e.title);
                    }
                    backend.updates()
                });
                let updates = look.await;
                let offline = updates
                    .as_ref()
                    .and_then(|u| u.last)
                    .is_some_and(|(_, look)| look == LastLook::Offline);
                if let Some(updates) = updates.filter(|u| u.on) {
                    let news = match (updates.by_hand(), updates.ready) {
                        (Some(version), _) => Some((version, false)),
                        (None, ready) => ready.map(|version| (version, true)),
                    };
                    if let Some((version, ready)) = news {
                        // One thing at a time.
                        while this.update(cx, |this, _| this.notice).unwrap_or(false) {
                            cx.background_executor().timer(READ_TICK).await;
                        }
                        let told =
                            this.update(cx, |this, cx| this.tell_version(version, ready, cx));
                        if told.is_err() {
                            return;
                        }
                    }
                }
                let pause = if offline { LOOK_SOON } else { LOOK_AGAIN };
                cx.background_executor().timer(pause).await;
            }
        })
        .detach();
    }

    /// Once: the settings say it from then on.
    pub fn tell_version(&mut self, version: Version, ready: bool, cx: &mut Context<Self>) {
        if self.told == Some(version) || self.leaving {
            return;
        }
        self.told = Some(version);
        let (title, detail, label, event) = if ready {
            (
                tr!("Version {} ist bereit.", version),
                t("Sie wird installiert, wenn Sie easy-bizz schließen."),
                t("Jetzt aktualisieren"),
                UPDATE,
            )
        } else {
            (
                tr!("Version {} ist erschienen.", version),
                t("Bitte laden Sie sie herunter und installieren Sie sie."),
                t("Herunterladen"),
                DOWNLOAD,
            )
        };
        let notice = Notice {
            tone: Tone::Done,
            title,
            detail: detail.into(),
            action: Some(Action {
                label,
                screen: Screen::Settings,
                event,
                values: Map::new(),
            }),
        };
        self.notify(notice, cx);
    }

    /// This version works. What it says about the last update is said once.
    fn settle_in(&mut self, cx: &mut Context<Self>) {
        if self.settled || !self.painted {
            return;
        }
        self.settled = true;
        let backend = self.backend.clone();
        let news = cx.background_spawn(async move {
            let own = backend.updates()?.own;
            Some((backend.settled_in()?, own))
        });
        cx.spawn(async move |this, cx| {
            if let Some((news, own)) = news.await {
                let _ = this.update(cx, |this, cx| this.notify(update_news(news, own), cx));
            }
        })
        .detach();
    }

    /// Ends the app for the update that is ready, once nothing is running.
    /// What was typed and not saved stops it.
    fn leave_for_update(&mut self, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        cx.spawn(async move |this, cx| {
            let mut said = false;
            loop {
                let Ok(gone) = this.update(cx, |this, cx| this.try_to_leave(&mut said, cx)) else {
                    return;
                };
                if gone {
                    return;
                }
                cx.background_executor().timer(LEAVE_TICK).await;
            }
        })
        .detach();
    }

    /// Whether that is decided.
    fn try_to_leave(&mut self, said: &mut bool, cx: &mut Context<Self>) -> bool {
        if self.typed.contains(&self.screen) || self.backend.talks_to_bank() {
            self.leaving = false;
            let error = UserError::new("Sie haben noch nicht gespeicherte Eingaben.")
                .detail("Bitte speichern oder verwerfen Sie sie zuerst.");
            self.fail(error, cx);
            return true;
        }
        let idle = self
            .queues
            .values()
            .all(|q| q.running.is_none() && q.waiting.is_empty());
        if !idle || self.backend.is_busy() {
            if !std::mem::replace(said, true) {
                let notice = Notice {
                    tone: Tone::Done,
                    title: t("Das Update beginnt gleich.").into(),
                    detail: t("easy-bizz bringt noch etwas zu Ende.").into(),
                    action: None,
                };
                self.notify(notice, cx);
            }
            return false;
        }
        match self.backend.update_and_reopen() {
            Ok(()) => cx.quit(),
            Err(e) => {
                self.leaving = false;
                self.fail(e, cx);
            }
        }
        true
    }

    /// Takes in what is new in the folder with the bank's statements.
    fn read_statements(&self, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let read = cx.background_spawn(async move { backend.read_statement_folder(&[]) });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(read) => this.tell_statements(&read, cx),
                // The settings say so.
                Err(e) => eprintln!("statements: {} {}", e.title, e.detail),
            });
        })
        .detach();
    }

    fn tell_statements(&mut self, read: &StatementImport, cx: &mut Context<Self>) {
        let ask = !read.accounts.is_empty() && !self.asked_account;
        let offer = |label| Action {
            label,
            screen: Screen::Settings,
            event: READ_FOLDER,
            values: Map::new(),
        };
        let notice = if ask {
            self.asked_account = true;
            Notice {
                tone: Tone::Warning,
                title: "Im Ordner liegt ein Kontoauszug von einem neuen Konto.".into(),
                detail: String::new(),
                action: Some(offer(t("Ansehen"))),
            }
        } else if let Some((file, why)) = read.problems.first() {
            Notice {
                tone: Tone::Warning,
                title: "Ein Kontoauszug im Ordner konnte nicht gelesen werden.".into(),
                detail: format!("{file}: {}", said(why)),
                action: None,
            }
        } else if read.new > 0 {
            Notice {
                tone: Tone::Done,
                title: statement_summary(read.new, 0),
                detail: t("Aus Ihrem Ordner mit Kontoauszügen").into(),
                action: None,
            }
        } else {
            return;
        };
        if read.new > 0 && self.screen == Screen::Payments {
            self.enqueue(Request::new(Screen::Payments, OPEN), cx);
        }
        self.notify(notice, cx);
    }

    fn tell_bank(&mut self, login: &Login, talk: &BankTalk, cx: &mut Context<Self>) {
        let notice = match talk {
            BankTalk::Done(done) if done.new > 0 => Notice {
                tone: Tone::Done,
                title: statement_summary(done.new, 0),
                detail: login.bank.clone(),
                action: None,
            },
            // Later it is tried again by itself.
            BankTalk::Failed(problem) if *problem != BankProblem::Unreachable => Notice {
                tone: Tone::Warning,
                title: bank_waits(problem),
                detail: login.bank.clone(),
                action: Some(bank_offer(login)),
            },
            _ => return,
        };
        if self.screen == Screen::Payments {
            self.enqueue(Request::new(Screen::Payments, OPEN), cx);
        }
        self.notify(notice, cx);
    }

    fn tell_closings(&mut self, fetched: &Fetched, cx: &mut Context<Self>) {
        // What did not work is in the settings, under the folder.
        if fetched.new == 0 {
            return;
        }
        if self.screen == Screen::Bookkeeping {
            self.enqueue(Request::new(Screen::Bookkeeping, OPEN), cx);
        }
        let notice = Notice {
            tone: Tone::Done,
            title: closing_summary(fetched.new, 0),
            detail: t("Aus Ihrem Ordner mit Kassenexporten").into(),
            action: None,
        };
        self.notify(notice, cx);
    }

    fn tell_fetched(&mut self, fetched: &Fetched, cx: &mut Context<Self>) {
        if fetched.extension == TILL {
            return self.tell_closings(fetched, cx);
        }
        if fetched.new > 0 {
            if self.screen == Screen::Invoices {
                self.enqueue(Request::new(Screen::Invoices, OPEN), cx);
            }
            let notice = Notice {
                tone: Tone::Done,
                title: fetch_summary(fetched),
                detail: t("Aus Ihrem E-Mail-Postfach").into(),
                action: None,
            };
            self.notify(notice, cx);
        } else if let Some(problem) = fetched.problem.as_ref().filter(|p| p.permanent) {
            let notice = Notice {
                tone: Tone::Warning,
                title: "Das E-Mail-Postfach wird nicht mehr abgerufen.".into(),
                detail: problem.text.clone(),
                action: None,
            };
            self.notify(notice, cx);
        }
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Opens a screen and loads its data. What the screen showed before
    /// stays until the answer is there.
    pub fn open(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.unfocus |= self.screen != screen;
        self.screen = screen;
        if self.host.read(cx).surface(screen.id()).is_none() {
            self.create(screen.id(), messages(screen.id()), cx);
        }
        let tab = match screen {
            Screen::Invoice => self.data(screen.id(), cx).and_then(|d| {
                let from = d.get("back")?.as_str()?;
                let from = Screen::from_id(from);
                Some(from?).map(|s| {
                    if s == Screen::Assign {
                        Screen::Payments
                    } else {
                        s
                    }
                })
            }),
            Screen::Assign => Some(Screen::Payments),
            Screen::Closing => Some(Screen::Bookkeeping),
            // No tab of its own, and no bar either.
            screen if screen.full() => Some(Screen::Invoices),
            _ => None,
        };
        self.set(BAR, "/screen", tab.unwrap_or(screen).id().into(), cx);
        self.enqueue(Request::new(screen, OPEN), cx);
        cx.notify();
    }

    /// Opens a screen with data of its own, from the top.
    pub fn go(&mut self, go: Go, cx: &mut Context<Self>) {
        let leaving_setup = self.screen == Screen::Setup;
        if leaving_setup {
            self.read_statements(cx);
        }
        let screen = if leaving_setup { self.home } else { go.screen };
        if !go.data.is_empty() {
            if screen == Screen::Invoice {
                self.scrolls.remove(&screen);
            }
            if self.host.read(cx).surface(screen.id()).is_none() {
                self.create(screen.id(), messages(screen.id()), cx);
            }
            for (path, value) in go.data {
                self.set(screen.id(), &path, value, cx);
            }
        }
        self.open(screen, cx);
    }

    /// Starts over with the data that is open now.
    fn restart(&mut self, cx: &mut Context<Self>) {
        // A surface lives as long as the window; its data starts over.
        for screen in Screen::ALL {
            if self.host.read(cx).surface(screen.id()).is_some() {
                let messages = screen.messages().unwrap_or_default();
                let empty = messages
                    .iter()
                    .find_map(|m| m.pointer("/createSurface/dataModel").cloned());
                self.set(screen.id(), "/", empty.unwrap_or_default(), cx);
            }
        }
        self.queues.clear();
        self.paper.update(cx, |paper, cx| paper.clear(cx));
        self.home = Screen::default();
        self.open(Screen::Setup, cx);
    }

    /// The painted surface of a screen, of the bar or of the notice.
    pub fn surface(&self, id: &str, cx: &App) -> Option<Entity<SurfaceView>> {
        self.host.read(cx).surface(id)
    }

    /// What the surfaces got wrong so far; empty unless a surface is broken.
    pub fn issues<'a>(&self, cx: &'a App) -> &'a [HostIssue] {
        self.host.read(cx).issues()
    }

    /// The notice on show: its title, if there is one.
    pub fn notice(&self, cx: &App) -> Option<String> {
        let data = self.data(NOTICE, cx).filter(|_| self.notice)?;
        Some(data.get("title")?.as_str()?.to_string())
    }

    /// A surface's data model, as it is now.
    pub fn data(&self, surface: &str, cx: &App) -> Option<Value> {
        let view = self.surface(surface, cx)?;
        Some(view.read(cx).surface().data().clone())
    }

    /// Runs what the person did, after asking for the files or the folder
    /// it needs.
    pub fn submit(&mut self, request: Request, cx: &mut Context<Self>) {
        let ask = request
            .screen
            .route(&request.event)
            .map_or(Ask::Nothing, |r| r.ask);
        if ask == Ask::Nothing || !request.paths.is_empty() {
            self.enqueue(request, cx);
            return;
        }
        let answer = if ask == Ask::Save {
            let folder = dirs::document_dir().or_else(dirs::home_dir);
            let name = request.text("name");
            let answer = cx.prompt_for_new_path(
                &folder.unwrap_or_default(),
                Some(name).filter(|n| !n.is_empty()),
            );
            Answer::File(answer)
        } else {
            Answer::Paths(cx.prompt_for_paths(PathPromptOptions {
                files: ask != Ask::Folder,
                directories: ask == Ask::Folder,
                multiple: ask == Ask::Files,
                prompt: Some(t("Auswählen").into()),
            }))
        };
        cx.spawn(async move |this, cx| {
            let answer = match answer {
                Answer::Paths(paths) => paths.await,
                Answer::File(file) => file
                    .await
                    .map(|file| file.map(|file| file.map(|file| vec![file]))),
            };
            let _ = this.update(cx, |this, cx| match answer {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    this.enqueue(Request { paths, ..request }, cx);
                }
                // Cancelled.
                Ok(Ok(_)) | Err(_) => {}
                Ok(Err(e)) => {
                    eprintln!("file dialog: {e:#}");
                    let error = UserError::new("Die Dateiauswahl lässt sich nicht öffnen.");
                    this.fail(error, cx);
                }
            });
        })
        .detach();
    }

    fn action(&mut self, event: &ActionEvent, cx: &mut Context<Self>) {
        let mut values = Map::new();
        if let Value::Object(context) = &event.context {
            values.extend(context.clone());
        }
        match event.surface_id.as_str() {
            BAR => {
                let target = values.get("value").and_then(Value::as_str);
                if let Some(screen) = target.and_then(Screen::from_id) {
                    self.close_notice(cx);
                    self.open(screen, cx);
                }
            }
            NOTICE => {
                let offer = self.offer.take().filter(|_| event.name == "aktion");
                self.close_notice(cx);
                if let Some(offer) = offer {
                    if offer.event == UPDATE {
                        return self.leave_for_update(cx);
                    }
                    if offer.event == DOWNLOAD {
                        if let Some(version) = self.told {
                            cx.open_url(&release_page(version));
                        }
                        return;
                    }
                    // It asks something there.
                    if [READ_FOLDER, READ_BANK].contains(&offer.event)
                        && self.screen != offer.screen
                    {
                        self.go(Go::to(offer.screen).with("/tab", "erweiterungen"), cx);
                    }
                    let request = Request::new(offer.screen, offer.event);
                    let values = offer.values;
                    self.submit(Request { values, ..request }, cx);
                }
            }
            id => {
                if let Some(screen) = Screen::from_id(id) {
                    let request = Request::new(screen, &event.name);
                    self.submit(Request { values, ..request }, cx);
                }
            }
        }
    }

    fn enqueue(&mut self, request: Request, cx: &mut Context<Self>) {
        let queue = self.queues.entry(request.screen).or_default();
        if queue.repeats(&request) {
            return;
        }
        let screen = request.screen;
        queue.waiting.push_back(request);
        self.run_next(screen, cx);
    }

    fn run_next(&mut self, screen: Screen, cx: &mut Context<Self>) {
        let queue = self.queues.entry(screen).or_default();
        if queue.running.is_some() {
            return;
        }
        let Some(request) = queue.waiting.pop_front() else {
            return;
        };
        // As it is now: an answer before this one may have changed it.
        let data = self.data(screen.id(), cx).unwrap_or_default();
        let request = Request { data, ..request };
        let queue = self.queues.entry(screen).or_default();
        queue.running = Some(request.clone());
        if is_action(&request) {
            self.set(screen.id(), "/busy", true.into(), cx);
        }
        let backend = self.backend.clone();
        let work = cx.background_spawn(async move {
            let answer = router::run(&*backend, &request);
            (request, answer)
        });
        cx.spawn(async move |this, cx| {
            let (request, answer) = work.await;
            let _ = this.update(cx, |this, cx| this.finish(&request, answer, cx));
        })
        .detach();
    }

    fn finish(&mut self, request: &Request, answer: Result<Update>, cx: &mut Context<Self>) {
        let screen = request.screen;
        let action = is_action(request);
        self.queues.entry(screen).or_default().running = None;
        if action {
            self.set(screen.id(), "/busy", false.into(), cx);
            self.set(screen.id(), "/problems", json!({}), cx);
        }
        if screen == Screen::Setup {
            // Whatever it said: the program works.
            self.settle_in(cx);
        }
        match answer {
            Ok(update) => {
                let saved = update.go.is_some()
                    || update.restart
                    || (action && update.notice.as_ref().is_some_and(|n| n.tone == Tone::Done))
                    || update.data.iter().any(|(path, _)| path == "/form")
                    // It keeps a draft of everything.
                    || (screen == Screen::NewInvoice && request.event == CHANGE);
                if saved {
                    self.typed.remove(&screen);
                }
                if let Some(bank) = update.bank {
                    self.set(BAR, "/bank", bank.into(), cx);
                }
                for (path, value) in update.data {
                    if action {
                        self.assign(screen.id(), &path, value, cx);
                    } else {
                        self.set(screen.id(), &path, value, cx);
                    }
                }
                match update.notice {
                    Some(notice) => self.notify(notice, cx),
                    // It worked now: an error from before is history.
                    None if action => self.close_notice(cx),
                    None => {}
                }
                if let Some(file) = update.show {
                    cx.open_with_system(&file);
                }
                if let Some(url) = update.browse {
                    cx.open_url(&url);
                }
                if update.leave {
                    self.leave_for_update(cx);
                }
                if let Some(event) = update.then
                    && self.screen == screen
                {
                    self.submit(Request::new(screen, event), cx);
                }
                if let Some(paper) = update.paper {
                    self.show_paper(paper, cx);
                }
                if let Some(id) = update.reveal {
                    self.reveal = Some((screen, id));
                    cx.notify();
                }
                if let Some(id) = update.focus {
                    self.focus_on = Some((screen, id));
                    cx.notify();
                }
                if update.language {
                    self.relabel(cx);
                }
                if update.restart {
                    self.restart(cx);
                    return;
                }
                if let Some(go) = update.go
                    && self.screen == screen
                {
                    self.go(go, cx);
                }
            }
            Err(error) => {
                let problems = router::problems(&error.fields);
                self.set(screen.id(), "/problems", problems, cx);
                self.fail(error, cx);
            }
        }
        self.run_next(screen, cx);
    }

    /// The page shows the place that belongs to the field with the keys. The
    /// surfaces do not say when a field gets them.
    fn follow_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_keys = |view: &gpui::App, field: &&str| {
            let view = self.surface(Screen::Review.id(), view)?.read(view);
            let index = view.index_of(&format!("{field}.field"))?;
            (view.focused() == Some(index)).then_some(())
        };
        let field = match self.screen {
            Screen::Review => Screen::REVIEWED
                .into_iter()
                .find(|field| has_keys(cx, field).is_some()),
            _ => None,
        };
        if self.field == field {
            return;
        }
        self.field = field;
        let Some(field) = field else { return };
        cx.defer_in(window, move |this, _, cx| {
            let mut request = Request::new(Screen::Review, FIELD);
            request.values.insert("field".into(), field.into());
            this.submit(request, cx);
        });
    }

    fn show_paper(&mut self, change: router::Paper, cx: &mut Context<Self>) {
        let screen = self.screen;
        self.paper.update(cx, |paper, cx| paper.enter(screen, cx));
        self.paper.update(cx, |paper, cx| match change {
            router::Paper::Turn(page) => paper.turn(page, cx),
            router::Paper::Zoom(zoom) => paper.zoom(zoom, cx),
            router::Paper::Show {
                id,
                place,
                top,
                next,
            } => paper.show(id, place, top, next, cx),
        });
    }

    fn page_key(&mut self, up: bool, cx: &mut Context<Self>) {
        if matches!(self.screen, Screen::Review | Screen::Document) {
            self.paper.update(cx, |paper, cx| paper.page_key(up, cx));
        } else {
            cx.propagate();
        }
    }

    /// In a small window: from the form to the page and back.
    fn other_side(&mut self, cx: &mut Context<Self>) {
        let id = self.screen.id();
        let data = self.data(id, cx).unwrap_or_default();
        if self.screen == Screen::Review && data["narrow"] == true {
            let other = if data["side"] == "beleg" {
                "angaben"
            } else {
                "beleg"
            };
            self.set(id, "/side", other.into(), cx);
        }
    }

    /// For the buttons beside the pages.
    fn paper_said(&mut self, news: &paper::Said, cx: &mut Context<Self>) {
        if !self.screen.full() {
            return;
        }
        let id = self.screen.id();
        match news {
            paper::Said::Turned(page) => self.set(id, "/page", (*page).into(), cx),
            paper::Said::Zoomed { out, more, fit } => {
                let zoom = json!({"out": out, "in": more, "fit": fit});
                self.set(id, "/zoom", zoom, cx);
            }
            paper::Said::Opened(pages) => {
                self.set(id, "/pages", pages.map_or(Value::Null, Value::from), cx);
                self.set(id, "/unshown", pages.is_none().into(), cx);
            }
        }
    }

    fn fail(&mut self, error: UserError, cx: &mut Context<Self>) {
        let notice = Notice {
            tone: Tone::Error,
            title: error.title,
            detail: error.detail,
            action: None,
        };
        self.notify(notice, cx);
    }

    /// Says something, for pictures.
    pub fn say(&mut self, notice: Notice, cx: &mut Context<Self>) {
        self.notify(notice, cx);
    }

    /// The one place where the app says what worked and what did not. What
    /// worked goes away on its own.
    fn notify(&mut self, notice: Notice, cx: &mut Context<Self>) {
        let kind = match notice.tone {
            Tone::Done => "done",
            Tone::Warning => "warning",
            Tone::Error => "error",
        };
        self.notice = true;
        self.notices += 1;
        for (path, value) in [
            ("/kind", kind.into()),
            ("/title", said(&notice.title)),
            ("/detail", said(&notice.detail)),
            (
                "/action",
                notice.action.as_ref().map_or("", |a| a.label).into(),
            ),
        ] {
            self.set(NOTICE, path, value.into(), cx);
        }
        let time = match notice.action {
            Some(_) => OFFER_TIME,
            None => NOTICE_TIME,
        };
        self.offer = notice.action;
        if notice.tone == Tone::Done {
            let mine = self.notices;
            let timer = cx.background_executor().timer(time);
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    if this.notices == mine {
                        this.close_notice(cx);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn close_notice(&mut self, cx: &mut Context<Self>) {
        self.notice = false;
        cx.notify();
    }

    /// Files dropped anywhere are invoices to import, but statements where
    /// the bank account is, and exports of a till are never anything else.
    fn drop_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.screen == Screen::Setup || paths.is_empty() {
            return;
        }
        if paths.iter().all(|p| is_till_export(p)) {
            if self.screen != Screen::Settings {
                self.go(Go::to(Screen::Settings).with("/tab", "erweiterungen"), cx);
            }
            let request = Request::new(Screen::Settings, EXPORTS);
            self.submit(Request { paths, ..request }, cx);
            return;
        }
        let extensions = self.screen == Screen::Settings
            && self
                .data(Screen::Settings.id(), cx)
                .is_some_and(|d| d["tab"] == "erweiterungen");
        if self.screen == Screen::Payments || extensions {
            let request = Request::new(self.screen, STATEMENTS);
            self.submit(Request { paths, ..request }, cx);
            return;
        }
        if self.screen != Screen::Invoices {
            self.open(Screen::Invoices, cx);
        }
        let request = Request::new(Screen::Invoices, IMPORT);
        self.submit(Request { paths, ..request }, cx);
    }

    /// To the next or the previous thing one can press or fill in: through the
    /// screen, the notice and the bar, and round again.
    fn move_focus(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut round = vec![self.screen.id()];
        round.extend(self.notice.then_some(NOTICE));
        let bar = self.screen != Screen::Setup && !self.screen.full();
        round.extend(bar.then_some(BAR));
        let views: Vec<_> = round
            .into_iter()
            .filter_map(|id| Some((id, self.surface(id, cx)?)))
            .filter(|(_, view)| !view.read(cx).focus_order().is_empty())
            .collect();
        if views.is_empty() {
            return;
        }
        let count = views.len();
        let now = views
            .iter()
            .position(|(_, v)| v.read(cx).focused().is_some());
        let next = match now {
            None if back => count - 1,
            None => 0,
            Some(at) => {
                let view = views[at].1.read(cx);
                let order = view.focus_order();
                let end = if back { order.first() } else { order.last() };
                match (end == view.focused().as_ref(), back) {
                    (false, _) => at,
                    (true, false) => (at + 1) % count,
                    (true, true) => (at + count - 1) % count,
                }
            }
        };
        let (id, view) = &views[next];
        let index = view.update(cx, |view, cx| view.focus_next(back, window, cx));
        if let Some(index) = index
            && *id == self.screen.id()
        {
            self.reveal(view, index, cx);
        }
        cx.notify();
    }

    /// Scrolls the screen to a component of its surface.
    fn reveal(&mut self, view: &Entity<SurfaceView>, index: u32, cx: &App) {
        let view = view.read(cx);
        if let Some(frame) = view.frame(index) {
            let top = view.origin().y + px(frame.y);
            self.scroll_to(top, top + px(frame.h));
        }
    }

    /// Gives the keys to a component of the open screen.
    fn focus_component(&mut self, screen: Screen, id: &str, cx: &mut Context<Self>) {
        let Some(view) = self
            .surface(screen.id(), cx)
            .filter(|_| screen == self.screen)
        else {
            return;
        };
        let focus = SurfaceCommand::Focus { id: id.into() };
        view.update(cx, |view, cx| view.command(&focus, cx));
        if screen.full() {
            self.scroll_inside(screen, id, cx);
        } else if let Some(index) = view.read(cx).index_of(id) {
            self.reveal(&view, index, cx);
        }
        cx.notify();
    }

    /// Brings a component into view in the scroller of its surface.
    fn scroll_inside(&mut self, screen: Screen, id: &str, cx: &mut Context<Self>) {
        if let Some(view) = self.surface(screen.id(), cx) {
            let scroll = SurfaceCommand::ScrollIntoView { id: id.into() };
            view.update(cx, |view, cx| view.command(&scroll, cx));
            cx.notify();
        }
    }

    /// Scrolls the screen just as far as it takes to see from `top` to
    /// `bottom`, as they lie in the window now.
    fn scroll_to(&mut self, top: Pixels, bottom: Pixels) {
        let scroll = self.scrolls.entry(self.screen).or_default();
        let (seen, offset) = (scroll.bounds(), scroll.offset());
        let below = if self.notice {
            NOTICE_ROOM
        } else {
            FOCUS_SPACE
        };
        let over = bottom - (seen.bottom() - px(below));
        let under = (seen.top() + px(FOCUS_SPACE)) - top;
        let by = if under > px(0.0) {
            under
        } else {
            -over.max(px(0.0))
        };
        let y = (offset.y + by).clamp(-scroll.max_offset().y, px(0.0));
        scroll.set_offset(point(offset.x, y));
    }

    /// The system turned light or dark.
    pub fn follow(&mut self, system: WindowAppearance, cx: &mut Context<Self>) {
        let mode = self.appearance.mode(system);
        if mode != self.mode {
            self.mode = mode;
            theme::apply(&self.theme, mode, cx);
            self.host.update(cx, |host, cx| host.set_mode(mode, cx));
            cx.notify();
        }
    }

    fn create(&mut self, id: &str, messages: Vec<Value>, cx: &mut Context<Self>) {
        self.host.update(cx, |host, cx| {
            for message in &messages {
                host.receive_trusted(message, cx);
            }
        });
        self.configure(id, cx);
    }

    /// The language, today's date and the mode of a surface.
    fn configure(&self, id: &str, cx: &mut Context<Self>) {
        let Some(view) = self.host.read(cx).surface(id) else {
            return;
        };
        view.update(cx, |view, cx| {
            let mut settings = view.surface().settings().clone();
            settings.locale = GermanFormatter.locale();
            settings.strings = strings::current();
            settings.today = Some(chrono::Local::now().date_naive().to_string());
            view.surface_mut().set_settings(settings);
            view.set_mode(self.mode, cx);
        });
    }

    /// The words of every surface once more, in the language chosen now. What
    /// was typed stays.
    fn relabel(&mut self, cx: &mut Context<Self>) {
        let screens = Screen::ALL.map(Screen::id);
        for id in [BAR, NOTICE].into_iter().chain(screens) {
            if self.surface(id, cx).is_none() {
                continue;
            }
            for message in messages(id) {
                let Some(components) = message.pointer("/createSurface/components") else {
                    continue;
                };
                let update = json!({"version": "1.0", "updateComponents": {"surfaceId": id, "components": components}});
                self.host
                    .update(cx, |host, cx| host.receive_trusted(&update, cx));
            }
            self.configure(id, cx);
        }
        #[cfg(target_os = "macos")]
        crate::menu::show(cx);
        cx.notify();
    }

    /// Puts a value into a surface's data, as a field would.
    pub fn put(&mut self, surface: &str, path: &str, value: Value, cx: &mut Context<Self>) {
        self.set(surface, path, value, cx);
    }

    fn set(&self, surface: &str, path: &str, value: Value, cx: &mut Context<Self>) {
        let message = json!({"version": "1.0", "updateDataModel": {"surfaceId": surface, "path": path, "value": value}});
        self.host
            .update(cx, |host, cx| host.receive_trusted(&message, cx));
    }

    /// Like `set`, and the field that has the keys shows the value too: `set`
    /// leaves it what the person typed.
    fn assign(&self, surface: &str, path: &str, value: Value, cx: &mut Context<Self>) {
        let assigned = self.surface(surface, cx).is_some_and(|view| {
            let value = Some(value.clone());
            view.update(cx, |view, cx| view.assign_data(path, value, cx).is_ok())
        });
        if !assigned {
            self.set(surface, path, value, cx);
        }
    }
}

impl Shell {
    /// A column as wide as the content.
    fn column(window: &Window) -> Div {
        let side = if window.viewport_size().width < px(ROOMY) {
            CONTENT_PADDING
        } else {
            CONTENT_SIDE
        };
        div()
            .w_full()
            .max_w(px(CONTENT_WIDTH + 2.0 * side))
            .px(px(side))
    }
}

impl Shell {
    /// After the surface is laid out: the paper goes where it has room now.
    fn follow_room(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (this, before) = (cx.entity().downgrade(), self.paper_room);
        let view = self.surface(self.screen.id(), cx);
        canvas(
            move |_, _, cx| {
                let room = view.and_then(|view| {
                    let view = view.read(cx);
                    view.frame(view.index_of(PAPER)?)
                });
                let room = room.filter(|r| r.w > 1.0 && r.h > 1.0);
                if room != before {
                    cx.defer(move |cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.paper_room = room;
                            cx.notify();
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_0()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !std::mem::replace(&mut self.painted, true) {
            cx.defer_in(window, |this, _, cx| {
                let answered = this
                    .queues
                    .get(&Screen::Setup)
                    .is_some_and(|q| q.running.is_none());
                if answered {
                    this.settle_in(cx);
                }
            });
        }
        if std::mem::take(&mut self.unfocus) {
            window.focus(&self.focus, cx);
        }
        // It is there to be focused after this frame.
        if let Some((screen, id)) = self.focus_on.take() {
            cx.defer_in(window, move |this, _, cx| {
                this.focus_component(screen, &id, cx);
            });
        }
        if let Some((screen, id)) = self.reveal.take() {
            cx.defer_in(window, move |this, _, cx| {
                this.scroll_inside(screen, &id, cx);
            });
        }
        self.follow_field(window, cx);
        let full = self.screen.full();
        if full && let Some(view) = self.surface(self.screen.id(), cx) {
            let height = window.viewport_size().height;
            // Too narrow for a page beside its form: one at a time.
            let narrow = Value::from(window.viewport_size().width < px(BESIDE));
            if self
                .data(self.screen.id(), cx)
                .is_some_and(|d| d["narrow"] != narrow)
            {
                self.set(self.screen.id(), "/narrow", narrow, cx);
            }
            view.update(cx, |view, cx| {
                view.set_viewport_height(height.into(), cx);
                view.set_fill_height(true, cx);
            });
        }
        let color = |token| theme::color(&self.theme, self.mode, token);
        let room = full.then(|| self.follow_room(cx));
        let host = self.host.read(cx);
        let setup = self.screen == Screen::Setup;
        // One scroller per screen, so each keeps its place.
        let place = SharedString::from(format!("inhalt-{}", self.screen.id()));
        let scroll = self.scrolls.entry(self.screen).or_default().clone();
        let bar = div()
            .flex_none()
            .w_full()
            .flex()
            .justify_center()
            .border_b_1()
            .border_color(color("border"))
            .bg(color("card"))
            .child(Self::column(window).children(host.surface(BAR)));
        // Over the content, so nothing moves under the pointer when it comes
        // or goes; the content gets room to scroll clear of it.
        let notice = div()
            .absolute()
            .bottom(px(NOTICE_SPACE + if full { FOOT } else { 0.0 }))
            .left_0()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(NOTICE_WIDTH))
                    .rounded(px(12.0))
                    .shadow_lg()
                    .children(host.surface(NOTICE)),
            );
        let content = div()
            .id(place)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .items_center()
            .child(
                Self::column(window)
                    .pt(px(CONTENT_PADDING))
                    .pb(px(if self.notice {
                        NOTICE_ROOM
                    } else {
                        CONTENT_PADDING
                    }))
                    .children(host.surface(self.screen.id())),
            );
        // It scrolls inside: its head and its buttons stay.
        let whole = full.then(|| {
            div()
                .relative()
                .size_full()
                .children(host.surface(self.screen.id()))
                .children(self.paper_room.map(|room| {
                    div()
                        .absolute()
                        .left(px(room.x))
                        .top(px(room.y))
                        .w(px(room.w))
                        .h(px(room.h))
                        .occlude()
                        .child(self.paper.clone())
                }))
                .children(room)
        });
        let drop_here = div()
            .id("ablage")
            .absolute()
            .inset_0()
            .p(px(CONTENT_PADDING))
            .opacity(0.0)
            .drag_over::<ExternalPaths>(|style, _, _, _| style.opacity(0.96))
            .on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| {
                this.drop_files(files.paths().to_vec(), cx)
            }))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(12.0))
                    .border_2()
                    .border_dashed()
                    .border_color(color("primary"))
                    .bg(color("accent"))
                    .text_color(color("accentForeground"))
                    .text_size(px(20.0))
                    .child(t("Zum Importieren loslassen")),
            );
        div()
            .key_context(KEYS)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextField, window, cx| {
                this.move_focus(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousField, window, cx| {
                this.move_focus(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.page_key(true, cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.page_key(false, cx)))
            .on_action(cx.listener(|this, _: &OtherSide, _, cx| this.other_side(cx)))
            .on_action(cx.listener(|this, _: &Leave, _, cx| match this.screen {
                Screen::Document => this.submit(Request::new(Screen::Document, BACK), cx),
                _ => cx.propagate(),
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(color("background"))
            .text_color(color("foreground"))
            .when(!setup && !full, |el| el.child(bar))
            .map(|el| {
                if full {
                    el.children(whole)
                } else {
                    el.child(content)
                }
            })
            .when(self.notice, |el| el.child(notice))
            .when(!setup, |el| el.child(drop_here))
    }
}
