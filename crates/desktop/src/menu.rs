//! The menu bar of a Mac and its keys. Without it Cmd+Q, Cmd+H, Cmd+M and
//! Cmd+W do nothing, and copy and paste fail in the system's file dialogs:
//! those find them through the "Bearbeiten" menu.

use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, Window, actions};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

actions!(
    easy_bizz,
    [Quit, Hide, HideOthers, ShowAll, Minimize, Zoom, Close]
);

pub(crate) fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| on_window(cx, |window| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| on_window(cx, |window| window.zoom_window()));
    cx.on_action(|_: &Close, cx| on_window(cx, |window| window.remove_window()));
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-w", Close, None),
    ]);
    // After the keys: the menus show them.
    cx.set_menus(menus());
}

/// The window is busy while it passes an action on.
fn on_window(cx: &mut App, f: impl FnOnce(&mut Window) + 'static) {
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, _| f(window));
        }
    });
}

/// In the words macOS uses.
fn menus() -> [Menu; 3] {
    [
        Menu::new("easy-bizz").items([
            MenuItem::action("easy-bizz ausblenden", Hide),
            MenuItem::action("Andere ausblenden", HideOthers),
            MenuItem::action("Alle einblenden", ShowAll),
            MenuItem::separator(),
            MenuItem::action("easy-bizz beenden", Quit),
        ]),
        Menu::new("Bearbeiten").items([
            MenuItem::os_action("Widerrufen", Undo, OsAction::Undo),
            MenuItem::os_action("Wiederholen", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Ausschneiden", Cut, OsAction::Cut),
            MenuItem::os_action("Kopieren", Copy, OsAction::Copy),
            MenuItem::os_action("Einsetzen", Paste, OsAction::Paste),
            MenuItem::os_action("Alles auswählen", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Fenster").items([
            MenuItem::action("Schließen", Close),
            MenuItem::action("Im Dock ablegen", Minimize),
            MenuItem::action("Zoomen", Zoom),
        ]),
    ]
}
