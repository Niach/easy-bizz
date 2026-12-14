//! The shell as a person uses it, headless: real clicks, typing and drops on
//! the painted window, answered by the demo backend.

#[path = "../examples/screenshot/demo.rs"]
mod demo;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use easy_bizz_desktop::backend::{
    Backend, InvoiceRow, Month, NewInvoice, Result, Settings, UserError,
};
use easy_bizz_desktop::init;
use easy_bizz_desktop::screens::Screen;
use easy_bizz_desktop::shell::Shell;
use easy_bizz_desktop::theme::Appearance;
use eui_core::theme::Mode;
use gpui::{
    Entity, ExternalPaths, FileDropEvent, Modifiers, Pixels, Point, TestAppContext,
    VisualTestContext, WindowAppearance, point, prelude::*, px,
};
use serde_json::{Value, json};

use demo::Demo;

struct App<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
}

fn start(cx: &mut TestAppContext, backend: impl Backend) -> App<'_> {
    cx.update(init);
    let mut shell = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let built = cx.new(|cx| {
            Shell::new(
                Arc::new(backend),
                Screen::default(),
                Appearance::System,
                window,
                cx,
            )
        });
        shell = Some(built.clone());
        gpui_component::Root::new(built, window, cx)
    });
    let mut app = App {
        shell: shell.expect("the window was built"),
        cx,
    };
    app.settle();
    app
}

impl App<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.executor().advance_clock(Duration::from_millis(500));
            self.cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        self.cx.run_until_parked();
        let issues = self.shell.read_with(self.cx, |s, cx| s.issues(cx).to_vec());
        assert!(issues.is_empty(), "{issues:#?}");
    }

    fn at(&mut self, surface: &str, id: &str) -> Point<Pixels> {
        self.shell.read_with(self.cx, |shell, cx| {
            let view = shell.surface(surface, cx).expect(surface);
            let view = view.read(cx);
            let index = view.index_of(id).unwrap_or_else(|| panic!("no {id}"));
            let frame = view.frame(index).expect("it is laid out");
            view.origin() + point(px(frame.x + frame.w / 2.0), px(frame.y + frame.h / 2.0))
        })
    }

    fn click(&mut self, surface: &str, id: &str) {
        let at = self.at(surface, id);
        self.cx.simulate_click(at, Modifiers::default());
        self.settle();
    }

    fn type_into(&mut self, screen: Screen, id: &str, text: &str) {
        self.click(screen.id(), &format!("{id}.field"));
        self.cx.simulate_input(text);
        self.settle();
    }

    fn go(&mut self, screen: Screen) {
        let index = Screen::ALL.iter().position(|s| *s == screen).unwrap();
        self.click("leiste", &format!("bar.links.link.{index}"));
        assert_eq!(self.screen(), screen);
    }

    fn screen(&mut self) -> Screen {
        self.shell.read_with(self.cx, |s, _| s.screen())
    }

    fn notice(&mut self) -> Option<String> {
        self.shell.read_with(self.cx, |s, cx| s.notice(cx))
    }

    fn data(&mut self, screen: Screen, path: &str) -> Value {
        self.shell.read_with(self.cx, |s, cx| {
            let data = s.data(screen.id(), cx).expect("the screen was opened");
            data.pointer(path).cloned().unwrap_or_default()
        })
    }

    fn drop_files(&mut self, paths: &[&str]) {
        let position = point(px(400.0), px(400.0));
        let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        self.cx.simulate_event(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(paths.into()),
        });
        self.cx.simulate_event(FileDropEvent::Submit { position });
        self.settle();
    }
}

#[gpui::test]
fn the_bar_opens_every_screen(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::new());
    assert_eq!(app.data(Screen::Invoices, "/state"), "liste");
    assert_eq!(app.data(Screen::Invoices, "/rows/0/total"), 1273.82);
    assert_eq!(app.data(Screen::Invoices, "/rows/0/date"), "2027-01-28");
    for screen in Screen::ALL.into_iter().rev() {
        app.go(screen);
    }
    assert_eq!(app.data(Screen::Settings, "/form/company"), "Muster GmbH");
    assert_eq!(
        app.data(Screen::Bookkeeping, "/months/0/label"),
        "Januar 2027"
    );
}

#[gpui::test]
fn picked_files_are_imported(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::empty());
    assert_eq!(app.data(Screen::Invoices, "/state"), "leer");
    app.click("rechnungen", "import");
    assert!(app.cx.did_prompt_for_paths());
    app.cx
        .simulate_path_prompt_response(|_| Some(vec!["a.xml".into(), "b.pdf".into()]));
    app.settle();
    assert_eq!(app.notice().as_deref(), Some("2 Rechnungen importiert"));
    assert_eq!(app.data(Screen::Invoices, "/state"), "liste");
    assert_eq!(app.data(Screen::Invoices, "/busy"), false);
}

#[gpui::test]
fn a_cancelled_dialog_changes_nothing(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::empty());
    app.click("rechnungen", "import");
    app.cx.simulate_path_prompt_response(|_| None);
    app.settle();
    assert_eq!(app.notice(), None);
    assert_eq!(app.data(Screen::Invoices, "/state"), "leer");
}

#[gpui::test]
fn dropped_files_are_imported_once(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::empty());
    app.drop_files(&["a.xml"]);
    assert_eq!(app.notice().as_deref(), Some("1 Rechnung importiert"));
    assert_eq!(app.data(Screen::Invoices, "/rows/1"), Value::Null);
}

#[gpui::test]
fn an_error_is_shown_and_can_be_closed(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::new());
    app.drop_files(&["urlaub.jpg"]);
    let shown = app.notice().expect("the error is shown");
    assert!(shown.contains("urlaub.jpg"), "{shown}");
    assert_eq!(app.data(Screen::Invoices, "/busy"), false);
    app.click("hinweis", "close");
    assert_eq!(app.notice(), None);
}

#[gpui::test]
fn a_form_reaches_the_backend(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::empty());
    let form = Screen::NewInvoice;
    app.go(form);
    // Empty: the form itself says what is missing.
    app.click(form.id(), "actions.submit");
    assert_eq!(app.screen(), form);
    app.type_into(form, "customer", "Beispiel AG");
    app.type_into(form, "description", "Beratung");
    app.type_into(form, "net", "1.250,50");
    app.click(form.id(), "actions.submit");
    assert_eq!(
        app.notice().as_deref(),
        Some("Rechnung RE-2027-001 erstellt")
    );
    assert_eq!(app.screen(), Screen::Invoices);
    assert_eq!(app.data(Screen::Invoices, "/rows/0/party"), "Beispiel AG");
    assert_eq!(app.data(Screen::Invoices, "/rows/0/total"), 1250.5);
    assert_eq!(app.data(form, "/form/customer"), "");
}

#[gpui::test]
fn what_was_typed_survives_a_visit_elsewhere(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::new());
    let form = Screen::NewInvoice;
    app.go(form);
    app.type_into(form, "customer", "Beispiel AG");
    app.go(Screen::Settings);
    app.go(form);
    assert_eq!(app.data(form, "/form/customer"), "Beispiel AG");
}

#[gpui::test]
fn the_export_asks_for_a_folder(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::new());
    app.go(Screen::Bookkeeping);
    app.click("buchhaltung", "export");
    app.cx
        .simulate_path_prompt_response(|_| Some(vec!["Export".into()]));
    app.settle();
    let file = Path::new("Export").join("DATEV_2027-01.zip");
    assert_eq!(
        app.notice(),
        Some(format!("Gespeichert: {}", file.display()))
    );
}

#[gpui::test]
fn dark_mode_follows_the_system(cx: &mut TestAppContext) {
    let mut app = start(cx, Demo::new());
    let mode = |app: &mut App| app.shell.read_with(app.cx, |s, _| s.mode());
    assert_eq!(mode(&mut app), Mode::Light);
    app.shell
        .update(app.cx, |s, cx| s.follow(WindowAppearance::Dark, cx));
    app.settle();
    assert_eq!(mode(&mut app), Mode::Dark);
    app.go(Screen::Settings);
    let painted = app.shell.read_with(app.cx, |shell, cx| {
        let view = shell.surface("einstellungen", cx).unwrap();
        view.read(cx).surface().mode()
    });
    assert_eq!(painted, Mode::Dark);
}

/// Fails every way a backend can.
struct Broken;

impl Backend for Broken {
    fn invoices(&self) -> Result<Vec<InvoiceRow>> {
        Err(UserError::new("Die Rechnungen lassen sich nicht laden."))
    }
    fn import(&self, _: &[PathBuf]) -> Result<usize> {
        panic!("a bug")
    }
    fn create_invoice(&self, _: &NewInvoice) -> Result<String> {
        unimplemented!()
    }
    fn months(&self) -> Result<Vec<String>> {
        unimplemented!()
    }
    fn month(&self, _: &str) -> Result<Month> {
        unimplemented!()
    }
    fn export_datev(&self, _: &str, _: &Path) -> Result<PathBuf> {
        unimplemented!()
    }
    fn settings(&self) -> Result<Settings> {
        Ok(Settings::default())
    }
    fn save_settings(&self, _: &Settings) -> Result<()> {
        unimplemented!()
    }
}

#[gpui::test]
fn a_broken_backend_is_an_error_not_a_crash(cx: &mut TestAppContext) {
    let mut app = start(cx, Broken);
    assert_eq!(
        app.notice().as_deref(),
        Some("Die Rechnungen lassen sich nicht laden.")
    );
    app.drop_files(&["a.xml"]);
    assert_eq!(
        app.notice().as_deref(),
        Some("Das hat leider nicht geklappt.")
    );
    app.go(Screen::Settings);
    assert_eq!(app.notice(), None);
    assert_eq!(app.data(Screen::Settings, "/form/company"), json!(""));
}
