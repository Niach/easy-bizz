//! easy-bizz's desktop shell: one gpui window, its screens painted from A2UI
//! surfaces through `eui-gpui`.
//!
//! - [`backend`]: what the screens need from the app core.
//! - [`screens`]: the surfaces and the routes that answer their events.
//! - [`router`]: from a press to a handler and back.
//! - [`shell`]: the navigation, the notices, the open screen.
//! - [`theme`], [`format`](mod@format), [`icons`], [`strings`]: the look and
//!   the language.

pub mod backend;
pub mod format;
pub mod icons;
pub mod router;
pub mod screens;
pub mod shell;
pub mod strings;
pub mod theme;

use std::sync::Arc;

use gpui::{
    App, Bounds, Entity, TitlebarOptions, Window, WindowBounds, WindowOptions, prelude::*, px, size,
};

use backend::Backend;
use screens::Screen;
use shell::Shell;
use theme::Appearance;

/// Once per app, before the first window.
pub fn init(cx: &mut App) {
    gpui_component::init(cx);
    eui_gpui::view::init(cx);
    theme::register_fonts(cx);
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
            let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(800.0), px(560.0))),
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
