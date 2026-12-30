//! easy-bizz as its own updater: the program is started once more, with an
//! argument, to replace the one that was closed (crate `updater`).

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use easy_bizz_app::{Error, KeyStore, Workspace, ZugferdPort};
use gpui::{
    App, Context, IntoElement, Render, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use updater::feed::{FEED, Feed};
use updater::{Helper, Mode, Place, Program, Updater, Version, trust};

use crate::app::Places;
use crate::lang::t;
use crate::theme::{self, Appearance};
use crate::{icons, zugferd_port::Zugferd};

/// This program's version.
pub fn own() -> Version {
    let own = env!("CARGO_PKG_VERSION").parse();
    own.expect("Cargo's version has three numbers")
}

/// The app's updater. A program from `cargo run` leaves the release page
/// alone.
pub fn updater(places: &Places) -> Option<Updater> {
    let feed = match std::env::var(FEED) {
        Ok(list) if !list.is_empty() => Feed::at(&list),
        _ if cfg!(debug_assertions) => return None,
        _ => Feed::default(),
    };
    let files = places.update_files();
    Some(Updater::new(
        files,
        Place::here(),
        own(),
        feed,
        trust::keys(),
    ))
}

/// The program of the last version, while it replaces itself with the next.
pub fn help(places: &Places, mode: Option<&str>) -> ExitCode {
    let helper = Helper::new(places.update_files(), own(), trust::keys());
    let (Some(helper), Some(mode)) = (helper, mode.and_then(Mode::from_word)) else {
        return ExitCode::FAILURE;
    };
    let helper = Arc::new(helper);
    let (done, wait) = channel::<()>();
    let work = helper.clone();
    std::thread::spawn(move || {
        work.run(mode);
        drop(done);
    });
    // Until somebody waits for the app there is nothing to see. A first start
    // only takes a moment.
    let pause = Duration::from_millis(200);
    let mut patience = if mode == Mode::First { 25 } else { 0 };
    loop {
        match wait.recv_timeout(pause) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return ExitCode::SUCCESS,
        }
        if mode == Mode::Quiet && !helper.wanted() {
            continue;
        }
        if patience == 0 {
            break;
        }
        patience -= 1;
    }
    show_progress(wait);
    ExitCode::SUCCESS
}

/// A small window as long as it takes. The work goes on if it is closed, or
/// if there is none.
fn show_progress(wait: Receiver<()>) {
    let wait = Arc::new(std::sync::Mutex::new(wait));
    let until = wait.clone();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            crate::init(cx);
            let bounds = gpui::Bounds::centered(None, size(px(460.0), px(132.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("easy-bizz".into()),
                    ..Default::default()
                }),
                is_resizable: false,
                is_minimizable: false,
                app_id: Some("io.github.niach.easybizz".into()),
                ..Default::default()
            };
            let opened = cx.open_window(options, |window, cx| {
                let mode = Appearance::System.mode(window.appearance());
                cx.new(|_| Progress { mode })
            });
            if let Err(e) = opened {
                eprintln!("update: {e:#}");
            }
            cx.activate(true);
            cx.spawn(async move |cx| {
                loop {
                    let ended = !matches!(
                        until.lock().map(|w| w.try_recv()),
                        Ok(Err(std::sync::mpsc::TryRecvError::Empty))
                    );
                    if ended {
                        // On a Mac the program ends in here.
                        cx.update(|cx| cx.quit());
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                }
            })
            .detach();
        });
    // The window was closed, but the work may go on.
    if let Ok(wait) = wait.lock() {
        let _ = wait.recv();
    }
}

/// What the helper shows.
pub struct Progress {
    pub mode: eui_core::theme::Mode,
}

impl Render for Progress {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::load().unwrap_or_else(|issues| panic!("theme.json: {issues:#?}"));
        let color = |token| theme::color(&theme, self.mode, token);
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(6.0))
            .px(px(28.0))
            .bg(color("background"))
            .text_color(color("foreground"))
            .child(
                div()
                    .text_size(px(17.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t("easy-bizz wird aktualisiert …")),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .text_color(color("mutedForeground"))
                    .child(t("easy-bizz öffnet sich danach automatisch.")),
            )
    }
}

/// Answers the helper's question about this program, without a window.
pub fn probe(places: &Places, keys: &dyn KeyStore, words: &[String]) -> ExitCode {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let answer = match words[..] {
        [Program::VERSION, version] if version == own().to_string() => Program::YES,
        [Program::DATA] => data(places, keys),
        [Program::RESTORE, version] => restore(places, keys, version),
        _ => Program::NO,
    };
    ExitCode::from(answer)
}

/// Opens the data that would be opened at the start.
fn data(places: &Places, keys: &dyn KeyStore) -> u8 {
    let Some(folder) = places.last().filter(|f| Workspace::exists(f)) else {
        return Program::UNKNOWN;
    };
    let zugferd: Arc<dyn ZugferdPort> = Arc::new(Zugferd);
    match Workspace::open_with(&folder, keys, zugferd) {
        Ok(_) => Program::YES,
        Err(e) => {
            eprintln!("update: {e}");
            match e {
                Error::NoCopy(_) => Program::NO_ROOM,
                // As it was before the update, too.
                Error::InUse
                | Error::KeyMissing
                | Error::WrongKey
                | Error::KeyStore(_)
                | Error::NotFound(_)
                | Error::Io(_) => Program::UNKNOWN,
                _ => Program::NO,
            }
        }
    }
}

fn restore(places: &Places, keys: &dyn KeyStore, version: &str) -> u8 {
    let Some(folder) = places.last() else {
        return Program::UNKNOWN;
    };
    match Workspace::undo_update(&folder, version, keys, Arc::new(Zugferd)) {
        Ok(aside) => {
            eprintln!("update: what was there is in {}", aside.display());
            Program::YES
        }
        Err(e) => {
            eprintln!("update: {e}");
            Program::NO
        }
    }
}
