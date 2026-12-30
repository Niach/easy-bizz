//! easy-bizz's desktop shell: one gpui window, its screens painted from A2UI
//! surfaces through `eui-gpui`.
//!
//! - [`backend`]: what the screens need from the app core; [`app`]: the app
//!   core behind it.
//! - [`screens`]: the surfaces and the routes that answer their events.
//! - [`router`]: from a press to a handler and back.
//! - `paper`: the page of a PDF beside its form.
//! - [`shell`]: the navigation, the notices, the open screen.
//! - `menu`: the menu bar of a Mac.
//! - [`theme`], [`icons`]: the look; [`lang`], [`format`](mod@format),
//!   [`strings`]: the language.
//! - [`update`]: the program while it replaces itself with a newer one.

pub mod app;
pub mod backend;
pub mod format;
pub mod icons;
pub mod lang;
#[cfg(target_os = "macos")]
mod menu;
mod paper;
mod placement;
pub mod router;
pub mod screens;
pub mod shell;
pub mod strings;
pub mod theme;
pub mod update;
mod zugferd_port;

use std::sync::Arc;

use gpui::{App, Entity, TitlebarOptions, Window, WindowBounds, WindowOptions, prelude::*};

use backend::Backend;
use screens::Screen;
use shell::Shell;
use theme::Appearance;

/// Once per app, before the first window.
pub fn init(cx: &mut App) {
    gpui_component::init(cx);
    eui_gpui::view::init(cx);
    theme::register_fonts(cx);
    shell::bind_keys(cx);
    #[cfg(target_os = "macos")]
    menu::init(cx);
}

/// A window's content: the shell inside gpui-component's root, which its
/// text fields need.
pub fn root(
    backend: Arc<dyn Backend>,
    screen: Screen,
    appearance: Appearance,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<gpui_component::Root>, Entity<Shell>) {
    let shell = cx.new(|cx| Shell::new(backend, screen, appearance, window, cx));
    let root = cx.new(|cx| gpui_component::Root::new(shell.clone(), window, cx));
    (root, shell)
}

/// Opens the app's window and runs until it is closed.
pub fn run(backend: Arc<dyn Backend>) {
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let ends = backend.clone();
            cx.on_app_quit(move |_| {
                ends.ends();
                async {}
            })
            .detach();
            let (bounds, minimum) = placement::initial(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(minimum),
                titlebar: Some(TitlebarOptions {
                    title: Some("easy-bizz".into()),
                    ..Default::default()
                }),
                app_id: Some("io.github.niach.easybizz".into()),
                ..Default::default()
            };
            cx.open_window(options, |window, cx| {
                root(backend, Screen::default(), Appearance::System, window, cx).0
            })
            .expect("open the window");
            cx.activate(true);
        });
}
