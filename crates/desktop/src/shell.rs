//! The window's content: the navigation bar, the one place for notices, and
//! the open screen. It carries events from the surfaces to the routes and
//! their answers back.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use eui_core::theme::{Mode, ResolvedTheme};
use eui_gpui::host::{ActionEvent, HostPlugin, UploadEvent};
use eui_gpui::runtime::{ExponentialHost, HostIssue, HostOptions};
use eui_gpui::view::SurfaceView;
use gpui::{
    App, Context, Entity, ExternalPaths, PathPromptOptions, SharedString, WeakEntity, Window,
    WindowAppearance, div, prelude::*, px,
};
use serde_json::{Map, Value, json};

use crate::backend::{Backend, Result, UserError};
use crate::format::GermanFormatter;
use crate::router::{self, Ask, OPEN, Request, Update};
use crate::screens::Screen;
use crate::theme::{self, Appearance};
use crate::{icons, strings};

const BAR: &str = "leiste";
const NOTICE: &str = "hinweis";
const BAR_SURFACE: &str = include_str!("../surfaces/leiste.a2ui");
const NOTICE_SURFACE: &str = include_str!("../surfaces/hinweis.a2ui");

/// The content column: its widest extent and the space around it.
const CONTENT_WIDTH: f32 = 1080.0;
const CONTENT_PADDING: f32 = 32.0;

/// Where surface events enter the shell.
struct Events(WeakEntity<Shell>);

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

    fn on_upload(&self, event: &UploadEvent, cx: &mut App) {
        let event = event.clone();
        self.send(cx, move |shell, cx| {
            if let Some(screen) = Screen::from_id(&event.surface_id) {
                let mut request = Request::new(screen, event.name);
                request.paths = event.paths;
                shell.submit(request, cx);
            }
        });
    }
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
        self.waiting.contains(request)
            || (request.event != OPEN && self.running.as_ref() == Some(request))
    }
}

pub struct Shell {
    backend: Arc<dyn Backend>,
    host: Entity<ExponentialHost>,
    theme: Arc<ResolvedTheme>,
    appearance: Appearance,
    mode: Mode,
    screen: Screen,
    notice: bool,
    queues: HashMap<Screen, Queue>,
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

        let mut shell = Shell {
            backend,
            host,
            theme,
            appearance,
            mode,
            screen,
            notice: false,
            queues: HashMap::new(),
        };
        for (id, source) in [(BAR, BAR_SURFACE), (NOTICE, NOTICE_SURFACE)] {
            let messages = eui_core::express::compile(source, id);
            shell.create(id, messages.unwrap_or_else(|e| panic!("{id}: {e}")), cx);
        }
        shell.open(screen, cx);
        shell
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
        self.screen = screen;
        if self.host.read(cx).surface(screen.id()).is_none() {
            let messages = screen.messages();
            let messages = messages.unwrap_or_else(|e| panic!("{}: {e}", screen.id()));
            self.create(screen.id(), messages, cx);
        }
        self.set(BAR, "/screen", screen.id().into(), cx);
        let mut request = Request::new(screen, OPEN);
        if let Some(Value::Object(data)) = self.data(screen.id(), cx) {
            request.values = data;
        }
        self.enqueue(request, cx);
        cx.notify();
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
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: ask == Ask::Files,
            directories: ask == Ask::Folder,
            multiple: ask == Ask::Files,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    this.enqueue(Request { paths, ..request }, cx);
                }
                // Cancelled.
                Ok(Ok(_)) | Err(_) => {}
                Ok(Err(e)) => {
                    eprintln!("file dialog: {e:#}");
                    let error = UserError::new("Die Dateiauswahl lässt sich nicht öffnen.");
                    this.notify_about(Err(error), cx);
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
        // A form's submit brings its fields.
        if let Some(Value::Object(fields)) = event.payload.as_ref().and_then(|p| p.get("values")) {
            values.extend(fields.clone());
        }
        match event.surface_id.as_str() {
            BAR => {
                let target = values.get("value").and_then(Value::as_str);
                if let Some(screen) = target.and_then(Screen::from_id) {
                    self.close_notice(cx);
                    self.open(screen, cx);
                }
            }
            NOTICE => self.close_notice(cx),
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
        queue.running = Some(request.clone());
        if request.event != OPEN {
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
        self.queues.entry(screen).or_default().running = None;
        if request.event != OPEN {
            self.set(screen.id(), "/busy", false.into(), cx);
        }
        match answer {
            Ok(update) => {
                for (path, value) in update.data {
                    self.set(screen.id(), path, value, cx);
                }
                match update.done {
                    Some(done) => self.notify_about(Ok(done), cx),
                    // It worked now: an error from before is history.
                    None if request.event != OPEN => self.close_notice(cx),
                    None => {}
                }
                if let Some(next) = update.go
                    && self.screen == screen
                {
                    self.open(next, cx);
                }
            }
            Err(error) => self.notify_about(Err(error), cx),
        }
        self.run_next(screen, cx);
    }

    /// The one place where the app says what worked and what did not.
    fn notify_about(&mut self, what: Result<String>, cx: &mut Context<Self>) {
        let (kind, title, detail) = match what {
            Ok(done) => ("done", done, String::new()),
            Err(error) => ("error", error.title, error.detail),
        };
        self.notice = true;
        for (path, value) in [("/kind", kind), ("/title", &title), ("/detail", &detail)] {
            self.set(NOTICE, path, value.into(), cx);
        }
        cx.notify();
    }

    fn close_notice(&mut self, cx: &mut Context<Self>) {
        self.notice = false;
        cx.notify();
    }

    fn drop_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(route) = self.screen.drop_route()
            && !paths.is_empty()
        {
            let request = Request::new(self.screen, route.event);
            self.submit(Request { paths, ..request }, cx);
        }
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
        let Some(view) = self.host.read(cx).surface(id) else {
            return;
        };
        view.update(cx, |view, cx| {
            let mut settings = view.surface().settings().clone();
            settings.locale = "de-DE".into();
            settings.strings = strings::german();
            settings.today = Some(chrono::Local::now().date_naive().to_string());
            view.surface_mut().set_settings(settings);
            view.set_mode(self.mode, cx);
        });
    }

    fn set(&self, surface: &str, path: &str, value: Value, cx: &mut Context<Self>) {
        let message = json!({"version": "1.0", "updateDataModel": {"surfaceId": surface, "path": path, "value": value}});
        self.host
            .update(cx, |host, cx| host.receive_trusted(&message, cx));
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        static SCROLL: LazyLock<HashMap<Screen, SharedString>> = LazyLock::new(|| {
            let id = |s: Screen| (s, SharedString::from(format!("inhalt-{}", s.id())));
            Screen::ALL.into_iter().map(id).collect()
        });
        let color = |token| theme::color(&self.theme, self.mode, token);
        let host = self.host.read(cx);
        let takes_files = self.screen.drop_route().is_some();
        let accent = color("accent");
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(color("background"))
            .text_color(color("foreground"))
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .justify_center()
                    .border_b_1()
                    .border_color(color("border"))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(CONTENT_WIDTH + 2.0 * CONTENT_PADDING))
                            .px(px(CONTENT_PADDING))
                            .children(host.surface(BAR)),
                    ),
            )
            .child(
                // One scroller per screen, so each keeps its place.
                div()
                    .id(SCROLL[&self.screen].clone())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .when(takes_files, |el| {
                        el.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(accent))
                            .on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| {
                                this.drop_files(files.paths().to_vec(), cx)
                            }))
                    })
                    .child(
                        div()
                            .w_full()
                            .max_w(px(CONTENT_WIDTH + 2.0 * CONTENT_PADDING))
                            .p(px(CONTENT_PADDING))
                            .flex()
                            .flex_col()
                            .gap(px(24.0))
                            .when(self.notice, |el| el.children(host.surface(NOTICE)))
                            .children(host.surface(self.screen.id())),
                    ),
            )
    }
}
