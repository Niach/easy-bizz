//! The shell as a person uses it, headless: real clicks, typing and drops on
//! the painted window, answered by the real app core in a folder of its own.

#[path = "../examples/screenshot/demo.rs"]
mod demo;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use easy_bizz_app::mail::NetMail;
use easy_bizz_app::{FixedKeyStore, KeyStore, MasterKey, Reader, Runner};
use easy_bizz_desktop::app::{App, Places};
use easy_bizz_desktop::backend::{
    Backend, ClosingState, Filter, InvoiceId, MailAccount, Status, TILL,
};
use easy_bizz_desktop::init;
use easy_bizz_desktop::router::Request;
use easy_bizz_desktop::screens::Screen;
use easy_bizz_desktop::shell::Shell;
use easy_bizz_desktop::theme::Appearance;
use eui_core::theme::Mode;
use gpui::{
    Entity, ExternalPaths, FileDropEvent, Modifiers, Pixels, Point, TestAppContext,
    VisualTestContext, WindowAppearance, point, prelude::*, px, size,
};
use serde_json::{Value, json};

use demo::{BANK, Demo, DemoBank, Mailbox, PIN, Received, TanMethod, plain_pdf, releases};

struct Window<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
}

fn start<'a>(cx: &'a mut TestAppContext, demo: &Demo) -> Window<'a> {
    let backend = demo.app.clone();
    cx.update(init);
    let mut shell = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let built =
            cx.new(|cx| Shell::new(backend, Screen::default(), Appearance::System, window, cx));
        shell = Some(built.clone());
        gpui_component::Root::new(built, window, cx)
    });
    // High enough to click without scrolling.
    cx.simulate_resize(size(px(1200.0), px(1600.0)));
    let mut app = Window {
        shell: shell.expect("the window was built"),
        cx,
    };
    app.settle();
    app
}

const ROSES: Received = Received {
    seller: "Gärtnerei Grün GmbH",
    number: "G-5521",
    date: "2026-11-02",
    due: "2026-11-16",
    rate: 7,
    lines: &[("Schnittrosen", "200", "0.85")],
};

impl Window<'_> {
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

    fn close(self) {
        self.cx.update(|window, _| window.remove_window());
        self.cx.run_until_parked();
    }

    /// A point of a component, `across` its width.
    fn at(&mut self, surface: &str, id: &str, across: f32) -> Point<Pixels> {
        self.shell.read_with(self.cx, |shell, cx| {
            let view = shell.surface(surface, cx).expect(surface);
            let view = view.read(cx);
            let index = view.index_of(id).unwrap_or_else(|| panic!("no {id}"));
            let frame = view.frame(index).expect("it is laid out");
            point(px(frame.x + frame.w * across), px(frame.y + frame.h / 2.0))
        })
    }

    fn origin(&mut self, surface: &str) -> Point<Pixels> {
        self.shell.read_with(self.cx, |shell, cx| {
            shell.surface(surface, cx).expect(surface).read(cx).origin()
        })
    }

    fn press(&mut self, at: Point<Pixels>) {
        self.cx.simulate_click(at, Modifiers::default());
        self.settle();
    }

    fn click(&mut self, surface: &str, id: &str) {
        let at = self.origin(surface) + self.at(surface, id, 0.5);
        self.press(at);
    }

    /// In a dialog, which starts at the top of the window.
    fn click_dialog(&mut self, surface: &str, id: &str) {
        let at = self.at(surface, id, 0.5);
        let x = self.origin(surface).x;
        self.press(point(x + at.x, at.y));
    }

    fn type_into(&mut self, screen: Screen, id: &str, text: &str) {
        self.click(screen.id(), &format!("{id}.field"));
        self.cx.simulate_input(text);
        self.settle();
    }

    fn has_focus(&mut self, surface: &str, id: &str) -> bool {
        self.shell.read_with(self.cx, |shell, cx| {
            let view = shell.surface(surface, cx).expect(surface).read(cx);
            view.focused().is_some() && view.focused() == view.index_of(id)
        })
    }

    fn key(&mut self, key: &str) {
        self.cx.simulate_keystrokes(key);
        self.settle();
    }

    fn tab_to(&mut self, surface: &str, id: &str) {
        for _ in 0..60 {
            self.key("tab");
            if self.has_focus(surface, id) {
                return;
            }
        }
        panic!("Tab does not reach {id}");
    }

    fn go(&mut self, screen: Screen) {
        let index = Screen::TABS.iter().position(|s| *s == screen);
        let index = index.unwrap_or(3); // Zahlungen, before the settings
        // With a bank account there is another bar.
        let has = |shell: &Shell, cx: &gpui::App, id: &str| {
            let bar = shell.surface("leiste", cx).expect("the bar");
            bar.read(cx).index_of(id).is_some()
        };
        let bank = self
            .shell
            .read_with(self.cx, |shell, cx| has(shell, cx, "bank_bar.links.link.0"));
        let bank = if bank { "bank_" } else { "" };
        // The settings stand apart, at the end of the bar.
        let link = match screen {
            Screen::Settings => format!("{bank}settings.links.link.0"),
            _ => format!("{bank}bar.links.link.{index}"),
        };
        self.click("leiste", &link);
        assert_eq!(self.screen(), screen);
    }

    /// Opens an invoice from the list.
    fn show(&mut self, id: InvoiceId) {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                let mut request = Request::new(Screen::Invoices, "zeigen");
                request.values.insert("id".into(), id.to_string().into());
                shell.submit(request, cx);
            })
        });
        self.settle();
        assert_eq!(self.data(Screen::Invoice, "/id"), id.to_string());
    }

    /// Chooses something from the menu of an invoice line.
    fn line_menu(&mut self, key: &str, what: &str) {
        self.click("neue-rechnung", &format!("line_more.{key}"));
        let items = self.data(Screen::NewInvoice, "/form/lines/0/menu");
        let items = items.as_array().unwrap();
        assert!(items.iter().any(|i| i["value"] == what), "{items:?}");
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                let mut request = Request::new(Screen::NewInvoice, "position-mehr");
                request.values.insert("key".into(), key.into());
                request.values.insert("what".into(), what.into());
                shell.submit(request, cx);
            })
        });
        self.settle();
        self.cx.simulate_keystrokes("escape");
        self.settle();
    }

    fn shows(&mut self, surface: &str, id: &str) -> bool {
        self.shell.read_with(self.cx, |shell, cx| {
            let view = shell.surface(surface, cx).expect(surface);
            view.read(cx).index_of(id).is_some()
        })
    }

    /// Answers the system's dialog for files or a folder.
    fn pick(&mut self, paths: Vec<PathBuf>) {
        assert!(self.cx.did_prompt_for_paths());
        self.cx.simulate_path_prompt_response(|_| Some(paths));
        self.settle();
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

    fn drop_files(&mut self, paths: &[PathBuf]) {
        let position = point(px(400.0), px(400.0));
        let paths = paths.to_vec();
        self.cx.simulate_event(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(paths.into()),
        });
        self.cx.simulate_event(FileDropEvent::Submit { position });
        self.settle();
    }
}

#[gpui::test]
fn the_first_start_sets_up_and_the_next_one_opens(cx: &mut TestAppContext) {
    let demo = Demo::fresh();
    let mut app = start(cx, &demo);
    let setup = Screen::Setup;
    assert_eq!(app.screen(), setup);
    assert_eq!(app.data(setup, "/state"), "neu");
    // Nothing typed: the fields say what is missing.
    app.click(setup.id(), "create.submit");
    assert_eq!(app.data(setup, "/state"), "neu");
    assert_eq!(
        app.data(setup, "/problems/name"),
        "Bitte den Firmennamen eingeben."
    );
    assert!(app.has_focus(setup.id(), "name.field"));
    for (field, text) in [
        ("name", "Blumen Beispiel"),
        ("street", "Musterweg 1"),
        ("post_code", "10115"),
        ("city", "Berlin"),
        ("vat_id", "DE123456789"),
        ("iban", "DE02 1203 0000 0000 2020 51"),
    ] {
        app.type_into(setup, field, text);
    }
    app.click(setup.id(), "create.submit");
    assert_eq!(app.data(setup, "/state"), "schluessel");
    assert_eq!(app.notice(), None);
    app.click(setup.id(), "key_save");
    let file = demo.folder.path().join("schluessel.txt");
    app.cx.simulate_new_path_selection(|_| Some(file.clone()));
    app.settle();
    assert_eq!(app.screen(), Screen::Invoices);
    assert_eq!(app.data(Screen::Invoices, "/state"), "leer");
    let key = demo.app.recovery_key().unwrap();
    assert!(std::fs::read_to_string(file).unwrap().contains(&key));
    assert_eq!(app.data(setup, "/key/first"), "");

    // Another start of the app.
    app.close();
    let demo = demo.reopened();
    let mut app = start(cx, &demo);
    assert_eq!(app.screen(), Screen::Invoices);
    app.go(Screen::Settings);
    assert_eq!(
        app.data(Screen::Settings, "/form/company/name"),
        "Blumen Beispiel"
    );
}

#[gpui::test]
fn data_that_is_gone_is_said_and_can_be_tried_again(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let folder = demo.app.folder().unwrap();
    let away = demo.folder.path().join("away");
    std::fs::rename(&folder, &away).unwrap();
    let demo = demo.reopened();
    let mut app = start(cx, &demo);
    assert_eq!(app.data(Screen::Setup, "/state"), "fehler");
    std::fs::rename(&away, &folder).unwrap();
    app.click("einrichten", "error_again");
    assert_eq!(app.screen(), Screen::Invoices);
}

#[gpui::test]
fn the_bar_opens_every_screen(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    assert_eq!(app.data(Screen::Invoices, "/state"), "liste");
    assert_eq!(app.data(Screen::Invoices, "/rows/0/state"), "Entwurf");
    for screen in Screen::TABS.into_iter().rev() {
        app.go(screen);
    }
    assert_eq!(
        app.data(Screen::Settings, "/form/company/name"),
        "Blumen Beispiel"
    );
    // The month of the cancellation, which is today's.
    assert_eq!(app.data(Screen::Bookkeeping, "/state"), "liste");
}

#[gpui::test]
fn files_are_imported_and_summed_up(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let mut app = start(cx, &demo);
    let roses = demo.file("rosen.xml", ROSES.xml());
    app.click("rechnungen", "empty_import");
    app.pick(vec![roses.clone(), demo.file("bon.pdf", plain_pdf())]);
    assert_eq!(
        app.notice().as_deref(),
        Some("2 neu (1 davon keine E-Rechnung)")
    );
    assert_eq!(app.data(Screen::Invoices, "/state"), "liste");
    assert_eq!(app.data(Screen::Invoices, "/busy"), false);

    // Dropped, while another screen is open.
    app.go(Screen::Settings);
    app.drop_files(&[roses, demo.file("foto.jpg", "kein Bild")]);
    assert_eq!(app.screen(), Screen::Invoices);
    assert_eq!(
        app.notice().as_deref(),
        Some("1 schon vorhanden, 1 konnte nicht gelesen werden")
    );
    assert_eq!(app.data(Screen::Invoices, "/rows/2"), Value::Null);
    app.click("hinweis", "close");
    assert_eq!(app.notice(), None);
}

#[gpui::test]
fn a_cancelled_dialog_changes_nothing(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let mut app = start(cx, &demo);
    app.click("rechnungen", "empty_import");
    app.cx.simulate_path_prompt_response(|_| None);
    app.settle();
    assert_eq!(app.notice(), None);
    assert_eq!(app.data(Screen::Invoices, "/state"), "leer");
}

#[gpui::test]
fn the_list_is_searched_while_typing(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    app.type_into(Screen::Invoices, "search", "stadtwerke");
    assert_eq!(
        app.data(Screen::Invoices, "/rows/1/party"),
        "Stadtwerke Musterstadt"
    );
    assert_eq!(app.data(Screen::Invoices, "/rows/2"), Value::Null);
}

#[gpui::test]
fn an_invoice_is_written_saved_as_a_draft_and_issued(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let mut app = start(cx, &demo);
    let form = Screen::NewInvoice;
    app.go(form);
    // Empty: the fields say what is missing.
    app.click(form.id(), "issue");
    assert_eq!(app.data(form, "/asking"), false);
    assert_eq!(
        app.data(form, "/form/lines/0/problems/price"),
        "Der Preis fehlt."
    );
    app.type_into(form, "customer", "Café Muster");
    app.type_into(form, "street", "Beispielstraße 2");
    app.type_into(form, "post_code", "10117");
    app.type_into(form, "city", "Berlin");
    let key = app.data(form, "/form/lines/0/key");
    let key = key.as_str().unwrap();
    app.type_into(form, &format!("line_name.{key}"), "Tischgesteck");
    app.type_into(form, &format!("price.{key}"), "1.250,50");
    assert_eq!(app.data(form, "/sums/gross"), "1.488,10\u{a0}€");
    // It is safe without being asked for, and survives a visit elsewhere.
    assert_eq!(demo.app.drafts().unwrap().len(), 1);
    app.go(Screen::Settings);
    app.go(form);
    assert_eq!(app.data(form, "/form/customer/name"), "Café Muster");
    app.click(form.id(), "issue");
    assert_eq!(app.data(form, "/asking"), true, "{:?}", app.notice());
    app.click_dialog(form.id(), "ask_yes");
    assert_eq!(app.screen(), Screen::Invoice, "{:?}", app.notice());
    assert_eq!(app.data(Screen::Invoice, "/invoice/title"), "Café Muster");
    assert_eq!(app.data(Screen::Invoice, "/invoice/check/kind"), "gut");
    assert!(demo.app.drafts().unwrap().is_empty());

    // And cancelled.
    app.click("rechnung", "cancel");
    app.click_dialog("rechnung", "ask_yes");
    assert_eq!(app.notice().as_deref(), Some("Stornorechnung erstellt"));
    assert_eq!(app.data(Screen::Invoice, "/invoice/to_cancel"), false);
    let invoices = demo.app.invoices(&Filter::default()).unwrap();
    assert_eq!(invoices.len(), 2);
    app.go(form);
    assert_eq!(app.data(form, "/form/customer/name"), "");
}

#[gpui::test]
fn what_an_invoice_can_do_without_is_there_on_demand(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    let (form, id) = (Screen::NewInvoice, "neue-rechnung");
    app.go(form);
    let key = app.data(form, "/form/lines/0/key");
    let key = key.as_str().unwrap();
    let description = format!("description.{key}");
    for hidden in [description.as_str(), "period", "order"] {
        assert!(!app.shows(id, hidden), "{hidden}");
    }
    app.type_into(form, "customer", "Café");
    app.click(id, "suggestion.0");
    app.type_into(form, &format!("line_name.{key}"), "Kranz");
    app.type_into(form, &format!("price.{key}"), "40");
    // A single line cannot be removed, only described.
    assert_eq!(app.data(form, "/form/lines/0/menu/1"), Value::Null);
    app.line_menu(key, "beschreibung");
    app.type_into(form, &description, "Tanne, 40 cm");
    app.click(id, "order_add");
    assert!(!app.shows(id, "order_add"));
    app.type_into(form, "order", "B-4711");
    app.click(id, "period_switch");
    assert!(app.shows(id, "period") && !app.shows(id, "delivery"));

    // A period needs its days; the field says so.
    app.click(id, "issue");
    assert_eq!(app.data(form, "/asking"), false);
    let missing = app.data(form, "/problems/period_start");
    assert_eq!(missing, "Der Leistungszeitraum fehlt.");
    assert!(app.shows(id, "period_problem"));
    for (path, day) in [("start", "2026-12-01"), ("end", "2026-12-05")] {
        let path = format!("/form/period_{path}");
        app.shell
            .update(app.cx, |s, cx| s.put(id, &path, day.into(), cx));
    }
    // The day comes back, and so does the period.
    app.click(id, "period_switch");
    assert!(app.shows(id, "delivery") && !app.shows(id, "period"));
    app.click(id, "period_switch");

    // All of it is in the draft.
    let draft = demo.app.drafts().unwrap()[0].clone();
    assert_eq!(draft.delivery_date, None);
    assert_eq!(draft.period_end, "2026-12-05".parse().ok());
    assert_eq!(draft.order_reference, "B-4711");
    assert_eq!(draft.lines[0].description, "Tanne, 40 cm");

    app.click(id, "issue");
    assert_eq!(app.data(form, "/asking"), true, "{:?}", app.notice());
    app.click_dialog(id, "ask_yes");
    let invoice = Screen::Invoice;
    assert_eq!(app.screen(), invoice, "{:?}", app.notice());
    assert_eq!(app.data(invoice, "/invoice/check/kind"), "gut");
    let shown = |app: &mut Window| {
        let facts = app.data(invoice, "/invoice/facts");
        let fact = |label: &str| {
            let facts = facts.as_array().unwrap();
            let fact = facts.iter().find(|f| f["label"] == label);
            fact.map(|f| f["value"].clone()).unwrap_or_default()
        };
        assert_eq!(fact("Leistungszeitraum"), "01.12.2026 bis 05.12.2026");
        assert_eq!(fact("Bestellnummer"), "B-4711");
        assert_eq!(app.data(invoice, "/invoice/lines/0/more"), "Tanne, 40 cm");
    };
    shown(&mut app);
    app.click("rechnung", "cancel");
    app.click_dialog("rechnung", "ask_yes");
    assert_eq!(app.notice().as_deref(), Some("Stornorechnung erstellt"));
    shown(&mut app);

    // The next form is short again.
    app.go(form);
    for hidden in ["period", "order"] {
        assert!(!app.shows(id, hidden), "{hidden}");
    }
}

#[gpui::test]
fn the_logo_is_chosen_shown_and_removed(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let mut app = start(cx, &demo);
    let (settings, id) = (Screen::Settings, "einstellungen");
    app.go(settings);
    assert!(!app.shows(id, "logo_image") && !app.shows(id, "logo_remove"));
    app.type_into(settings, "phone", "9");
    let typed = app.data(settings, "/form/company/phone");
    app.click(id, "logo_choose");
    app.pick(vec![demo.file("logo.png", "kein Bild")]);
    let refused = app.notice().unwrap();
    assert!(refused.starts_with("Dieses Bild lässt sich nicht verwenden."));
    assert!(!app.shows(id, "logo_image"));

    app.click(id, "logo_choose");
    app.pick(vec![demo.logo()]);
    assert_eq!(app.notice().as_deref(), Some("Logo gespeichert"));
    assert!(app.shows(id, "logo_image"));
    assert!(demo.app.logo().unwrap().is_some());
    // What was typed meanwhile is still there.
    assert_eq!(app.data(settings, "/form/company/phone"), typed);

    app.click(id, "logo_remove");
    assert_eq!(app.notice().as_deref(), Some("Logo entfernt"));
    assert!(!app.shows(id, "logo_image"));
    assert_eq!(demo.app.logo().unwrap(), None);
}

#[gpui::test]
fn an_issued_invoice_is_sent_by_mail(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let id = demo.find("RE-2026-0004");
    let mut app = start(cx, &demo);
    app.show(id);
    // Without an account the button leads to where one is set up.
    app.click("rechnung", "send");
    let settings = Screen::Settings;
    assert_eq!(app.screen(), settings);
    app.click(settings.id(), "smtp_add");
    app.type_into(settings, "smtp_server", "smtp.example.org");
    app.type_into(settings, "smtp_password", "falsch");
    app.click(settings.id(), "smtp_save.submit");
    let problem = app.data(settings, "/smtp/problem");
    assert!(problem.as_str().unwrap().contains("abgelehnt"), "{problem}");
    assert!(demo.app.smtp_account().unwrap().is_none());
    app.shell.update(app.cx, |s, cx| {
        s.put(
            settings.id(),
            "/form/smtp/password",
            demo::PASSWORD.into(),
            cx,
        )
    });
    app.click(settings.id(), "smtp_save.submit");
    assert_eq!(app.data(settings, "/smtp/state"), "bereit");

    app.go(Screen::Invoices);
    app.show(id);
    app.click("rechnung", "send");
    let invoice = Screen::Invoice;
    assert_eq!(app.data(invoice, "/sending"), true);
    let subject = app.data(invoice, "/form/subject");
    assert_eq!(subject, "Rechnung RE-2026-0004 von Blumen Beispiel");
    // An address is needed; the dialog says so and stays.
    app.click_dialog("rechnung", "send_yes");
    assert_eq!(
        app.data(invoice, "/problems/to"),
        "Die E-Mail-Adresse fehlt."
    );
    app.shell.update(app.cx, |s, cx| {
        s.put("rechnung", "/form/to", "kunde@example.org".into(), cx)
    });
    app.settle();
    app.click_dialog("rechnung", "send_yes");
    assert_eq!(app.data(invoice, "/sending"), false);
    assert_eq!(
        app.notice().as_deref(),
        Some("Gesendet an kunde@example.org")
    );
    let sent = app.data(invoice, "/sent");
    assert!(
        sent.as_str().unwrap().ends_with("an kunde@example.org"),
        "{sent}"
    );
}

#[gpui::test]
fn a_month_is_booked_exported_and_closed(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let roses = demo.file("rosen.xml", ROSES.xml());
    demo.app.import(&[roses]).unwrap();
    let mut app = start(cx, &demo);
    let books = Screen::Bookkeeping;
    app.go(books);
    assert_eq!(app.data(books, "/open/0/party"), "Gärtnerei Grün GmbH");
    let id = app.data(books, "/open/0/id");
    let id = id.as_str().unwrap();
    app.click(books.id(), &format!("open_press.{id}"));
    assert_eq!(app.data(books, "/asking"), true);
    app.click_dialog(books.id(), "book");
    assert_eq!(app.data(books, "/refused"), "");
    assert_eq!(app.notice().as_deref(), Some("Gebucht"));
    assert_eq!(app.data(books, "/open"), json!([]));
    assert_eq!(app.data(books, "/rows/0/total"), "181,90\u{a0}€");

    // The tax adviser's numbers are missing: the way there.
    app.click(books.id(), "export");
    assert_eq!(app.screen(), Screen::Settings);
    assert_eq!(app.data(Screen::Settings, "/tab"), "steuerberatung");
    app.type_into(Screen::Settings, "consultant", "1001");
    app.type_into(Screen::Settings, "client", "456");
    assert_eq!(app.data(Screen::Settings, "/form/datev/chart"), "SKR03");
    assert_eq!(app.data(Screen::Settings, "/chart_note"), "");
    app.click("einstellungen", "advisor_save.submit");
    assert_eq!(app.notice().as_deref(), Some("Einstellungen gespeichert"));

    app.go(books);
    // First the folder, then the question; until its answer nothing is
    // written and the month is open.
    let folder = demo.folder.path().join("export");
    let other = demo.folder.path().join("export-2");
    std::fs::create_dir(&folder).unwrap();
    std::fs::create_dir(&other).unwrap();
    let files = |folder: &PathBuf| std::fs::read_dir(folder).unwrap().count();
    app.click(books.id(), "export");
    assert_eq!(app.data(books, "/exporting"), false);
    app.pick(vec![other.clone()]);
    assert_eq!(app.data(books, "/exporting"), true);
    assert_eq!(
        app.data(books, "/export/title"),
        "November 2026 abschließen?"
    );
    assert_eq!(
        app.data(books, "/export/text"),
        "Spätere Änderungen werden im Dezember 2026 gebucht."
    );
    app.click_dialog(books.id(), "export_no");
    assert_eq!(app.data(books, "/exporting"), false);
    assert_eq!(app.data(books, "/closed"), "");
    assert_eq!(files(&other), 0);

    app.click(books.id(), "export");
    app.pick(vec![other.clone()]);
    app.click_dialog(books.id(), "export_change");
    app.pick(vec![folder.clone()]);
    assert_eq!(
        app.data(books, "/export/folder"),
        folder.display().to_string()
    );
    app.click_dialog(books.id(), "export_yes");
    assert!(files(&folder) > 0);
    assert_eq!(files(&other), 0);
    let closed = app.data(books, "/closed");
    assert!(
        closed.as_str().unwrap().starts_with("Abgeschlossen am"),
        "{closed}"
    );
    // The files once more need only a folder.
    app.click(books.id(), "export_again");
    app.pick(vec![other.clone()]);
    assert_eq!(app.data(books, "/exporting"), false);
    assert!(files(&other) > 0);
}

#[gpui::test]
fn the_books_move_to_skr04_until_the_first_export(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    app.go(Screen::Bookkeeping);
    let skr03 = app.data(Screen::Bookkeeping, "/rows").to_string();
    assert!(skr03.contains("8400 Erlöse 19 % USt"), "{skr03}");
    demo.use_skr04();
    app.go(Screen::Settings);
    assert_eq!(app.data(Screen::Settings, "/form/datev/chart"), "SKR04");
    assert_eq!(app.data(Screen::Settings, "/chart_note"), "");
    app.go(Screen::Bookkeeping);
    let skr04 = app.data(Screen::Bookkeeping, "/rows").to_string();
    assert_eq!(
        skr04,
        skr03.replace("8400 ", "4400 ").replace("8300 ", "4300 ")
    );

    demo.hand_over();
    app.go(Screen::Settings);
    let note = app.data(Screen::Settings, "/chart_note");
    let note = note.as_str().unwrap();
    assert!(note.starts_with("Kontenrahmen: SKR04"), "{note}");
}

#[gpui::test]
fn a_backup_is_made_and_opened_again(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    app.go(Screen::Settings);
    let backup = app.origin("einstellungen") + app.at("einstellungen", "tabs", 0.62);
    app.press(backup);
    assert_eq!(app.data(Screen::Settings, "/tab"), "sicherung");
    app.click("einstellungen", "backup");
    let file = demo.folder.path().join("sicherung.zip");
    app.cx.simulate_new_path_selection(|_| Some(file.clone()));
    app.settle();
    assert!(file.exists(), "{:?}", app.notice());
    let last = app.data(Screen::Settings, "/backed_up");
    assert!(
        last.as_str().unwrap().starts_with("Letzte Sicherung heute"),
        "{last}"
    );
    let before = demo.app.folder().unwrap();
    app.click("einstellungen", "restore");
    app.click_dialog("einstellungen", "restore_yes");
    app.pick(vec![file]);
    assert_eq!(app.screen(), Screen::Invoices);
    assert_ne!(demo.app.folder().unwrap(), before);
    assert!(before.exists(), "the data from before stays");
    assert_eq!(app.data(Screen::Invoices, "/state"), "liste");
}

#[gpui::test]
fn the_list_reminds_of_the_backup_until_it_is_made(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    let list = Screen::Invoices;
    assert_eq!(app.data(list, "/unsaved"), false, "all of it arrived today");
    app.shell.update(app.cx, |s, cx| {
        s.put(list.id(), "/unsaved", true.into(), cx)
    });
    app.settle();
    app.click(list.id(), "unsaved_save");
    let file = demo.folder.path().join("sicherung.zip");
    app.cx.simulate_new_path_selection(|_| Some(file.clone()));
    app.settle();
    assert!(file.exists(), "{:?}", app.notice());
    assert_eq!(app.data(list, "/unsaved"), false);
}

/// The key store of another computer: empty until something is kept there.
#[derive(Default)]
struct OtherComputer(Mutex<HashMap<String, MasterKey>>);

impl KeyStore for OtherComputer {
    fn load(&self, id: &str) -> easy_bizz_app::Result<Option<MasterKey>> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }

    fn save(&self, id: &str, key: &MasterKey) -> easy_bizz_app::Result<()> {
        self.0.lock().unwrap().insert(id.into(), key.clone());
        Ok(())
    }
}

#[gpui::test]
fn a_backup_opens_on_another_computer_with_the_recovery_key(cx: &mut TestAppContext) {
    let here = Demo::empty();
    let file = here.folder.path().join("sicherung.zip");
    here.app.backup(&file).unwrap();
    let key = here.app.recovery_key().unwrap();

    let mut there = Demo::fresh();
    let places = Places::inside(there.folder.path());
    there.app = Arc::new(App::new(places, Box::new(OtherComputer::default())));
    let mut app = start(cx, &there);
    let setup = Screen::Setup;
    app.click(setup.id(), "from_backup");
    app.pick(vec![file]);
    assert_eq!(app.data(setup, "/state"), "entsperren");
    app.type_into(setup, "unlock_key", "ABCD");
    app.click(setup.id(), "unlock_actions.submit");
    assert_eq!(app.screen(), setup);
    assert_ne!(app.data(setup, "/problems/key"), Value::Null);
    app.click(setup.id(), "unlock_back");
    assert_eq!(app.data(setup, "/state"), "neu");

    app.click(setup.id(), "from_backup");
    app.pick(vec![here.folder.path().join("sicherung.zip")]);
    app.type_into(setup, "unlock_key", &key);
    app.click(setup.id(), "unlock_actions.submit");
    assert_eq!(app.screen(), Screen::Invoices, "{:?}", app.notice());
    assert_eq!(
        there.app.settings().unwrap().company.name,
        "Blumen Beispiel"
    );
}

#[gpui::test]
fn invoices_are_fetched_from_a_mailbox(cx: &mut TestAppContext) {
    let mut demo = Demo::empty();
    let places = Places::inside(demo.folder.path());
    // The script runs where it does in the app: in a process of its own.
    let runner = Runner::process(env!("CARGO_BIN_EXE_easy-bizz"));
    demo.app = Arc::new(
        App::new(places, Box::new(FixedKeyStore::new([7; 32])))
            .with_outside(runner, Box::new(Mailbox))
            .with_reader(Reader::Here),
    );
    let mut app = start(cx, &demo);
    let (settings, id) = (Screen::Settings, "einstellungen");
    app.go(settings);
    let tab = app.origin(id) + app.at(id, "tabs", 0.95);
    app.press(tab);
    assert_eq!(app.data(settings, "/tab"), "erweiterungen");
    assert_eq!(app.data(settings, "/extension/state"), "neu");
    app.click(id, "mail_add");
    assert_eq!(app.data(settings, "/extension/state"), "zugang");
    app.click(id, "mail_save.submit");
    assert_eq!(
        app.data(settings, "/problems/mail.server"),
        "Der Server fehlt."
    );
    app.type_into(settings, "mail_server", "imap.example.org");
    app.type_into(settings, "mail_user", "laden@example.org");
    app.type_into(settings, "mail_password", "falsch");
    app.click(id, "mail_save.submit");
    assert_eq!(app.data(settings, "/extension/state"), "bereit");
    let problem = app.data(settings, "/extension/problem");
    let problem = problem.as_str().unwrap();
    assert!(
        problem.starts_with("Die Anmeldung wurde abgelehnt."),
        "{problem}"
    );
    // Put right.
    app.click(id, "mail_change");
    assert_eq!(app.data(settings, "/form/mail/password"), "");
    app.type_into(settings, "mail_password", demo::PASSWORD);
    app.click(id, "mail_save.submit");
    assert_eq!(app.data(settings, "/extension/problem"), "");
    assert_eq!(app.notice().as_deref(), Some("2 neue Rechnungen"));
    assert_eq!(app.data(settings, "/extension/remarks/1/text"), Value::Null);
    app.click(id, "mail_fetch");
    assert_eq!(app.notice().as_deref(), Some("Keine neuen Rechnungen"));
    assert_eq!(demo.app.invoices(&Filter::default()).unwrap().len(), 2);

    app.click(id, "mail_remove");
    app.click_dialog(id, "mail_yes");
    assert_eq!(app.data(settings, "/extension/state"), "neu");
    assert_eq!(app.data(settings, "/removing"), false);
    app.go(Screen::Invoices);
    assert_eq!(app.data(Screen::Invoices, "/state"), "liste");
}

#[gpui::test]
fn what_waits_is_found_and_settled_among_the_invoices(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let receipt = demo.file("Kassenbon.pdf", plain_pdf());
    demo.app.import(&[receipt]).unwrap();
    let copy = demo.take_in_twice();
    let first = demo.app.invoice(copy).unwrap().row.duplicate_of.unwrap();
    let mut app = start(cx, &demo);
    let (list, one, books) = (Screen::Invoices, Screen::Invoice, Screen::Bookkeeping);
    assert_eq!(app.data(list, "/waiting"), 4);
    let tab = app.origin(list.id()) + app.at(list.id(), "shown", 0.9);
    app.press(tab);
    assert_eq!(app.data(list, "/shown"), "klaeren");
    let rows = app.data(list, "/rows");
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let row = |id: InvoiceId| rows.iter().find(|r| r["id"] == id.to_string()).unwrap();
    let receipt = rows.iter().find(|r| r["party"] == "Kassenbon.pdf").unwrap();
    // Nothing but a picture of nothing: there is no text to read.
    assert_eq!(receipt["state"], "Kaum lesbar");
    assert_eq!(receipt["variant"], "secondary");
    assert_eq!(row(copy)["state"], "Doppelt");
    // It waits as well, but being late comes first.
    assert_eq!(row(first)["state"], "Überfällig");

    // The copy: says so, leads to the first one, and is put aside.
    app.show(copy);
    let reason = app.data(one, "/invoice/reasons/0/text");
    assert!(reason.as_str().unwrap().contains("Nummer K-2291"));
    assert_eq!(
        app.data(one, "/invoice/known"),
        "Kaffeerösterei Beispiel · K-2291 ist schon vorhanden."
    );
    assert!(!app.shows(one.id(), "reason_book"));
    app.click(one.id(), "copy_other");
    assert_eq!(app.data(one, "/id"), first.to_string());
    app.go(list);
    app.show(copy);
    app.click(one.id(), "copy_aside");
    assert_eq!(app.screen(), list);
    assert_eq!(app.data(list, "/waiting"), 3);
    assert_eq!(app.data(list, "/rows").as_array().unwrap().len(), 3);
    assert_eq!(app.data(list, "/shown"), "klaeren");

    // The first one is booked, and the person is back at the invoice.
    app.show(first);
    app.click(one.id(), "reason_book");
    assert_eq!(app.screen(), books);
    app.click_dialog(books.id(), "book");
    assert_eq!(
        app.notice().as_deref(),
        Some("2 Rechnungen dieses Lieferanten gebucht")
    );
    assert_eq!(app.screen(), one);
    assert_eq!(app.data(one, "/invoice/open"), false);

    // What is put aside is still found, and can be taken back.
    app.click(one.id(), "back");
    let tab = app.origin(list.id()) + app.at(list.id(), "shown", 0.1);
    app.press(tab);
    assert_eq!(app.data(list, "/rows").as_array().unwrap().len(), 3);
    app.type_into(list, "search", "K-2291");
    assert_eq!(app.data(list, "/rows").as_array().unwrap().len(), 2);
    assert_eq!(app.data(list, "/rows/1/state"), "Beiseitegelegt");
    app.show(copy);
    assert_eq!(app.data(one, "/invoice/aside"), true);
}

#[gpui::test]
fn an_invoice_is_marked_as_paid_and_the_list_says_what_is_open(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let id = demo.find("RE-2026-0004");
    let mut app = start(cx, &demo);
    let (list, one) = (Screen::Invoices, Screen::Invoice);
    let state = |app: &mut Window, id: InvoiceId| {
        let rows = app.data(list, "/rows");
        let rows = rows.as_array().unwrap();
        let row = rows.iter().find(|r| r["id"] == id.to_string());
        row.map(|r| (r["state"].clone(), r["variant"].clone()))
    };
    let overdue = Some((json!("Überfällig"), json!("outline")));
    assert_eq!(state(&mut app, id), overdue);
    assert!(!app.shows(list.id(), "owed"));

    let tab = app.origin(list.id()) + app.at(list.id(), "shown", 0.68);
    app.press(tab);
    assert_eq!(app.data(list, "/shown"), "offen");
    assert!(app.shows(list.id(), "owed"));
    // No draft, no cancellation, nothing paid.
    let pay = app.data(list, "/to_pay");
    let get = app.data(list, "/to_get");
    assert_eq!(pay["rows"].as_array().unwrap().len(), 2);
    assert_eq!(get["rows"].as_array().unwrap().len(), 1);
    assert_eq!(get["sum"], get["rows"][0]["total"]);
    assert_eq!(app.data(list, "/rows"), json!([]));
    let fact = |app: &mut Window, label: &str| {
        let facts = app.data(one, "/invoice/facts");
        let facts = facts.as_array().unwrap();
        let fact = facts.iter().find(|f| f["label"] == label);
        fact.map(|f| f["value"].clone())
    };
    let today = chrono::Local::now().date_naive();
    app.show(id);
    assert_eq!(fact(&mut app, "Bezahlt am"), None);
    app.click(one.id(), "pay");
    assert_eq!(app.data(one, "/paying"), true);
    assert_eq!(app.data(one, "/form/paid"), today.to_string());
    let asked = app.data(one, "/invoice/to_pay");
    assert_eq!(asked["title"], "Zahlung erhalten?");
    assert_eq!(asked["line"], "Hotel am Park GmbH  ·  RE-2026-0004");
    assert_eq!(asked["amount"], asked["total"]);
    // Not a day that is still to come; the dialog says so and stays.
    let put = |app: &mut Window, day: String| {
        app.shell.update(app.cx, |s, cx| {
            s.put(one.id(), "/form/paid", day.into(), cx)
        });
        app.settle();
        app.click_dialog(one.id(), "paid_yes");
    };
    put(&mut app, (today + chrono::Days::new(2)).to_string());
    assert_eq!(app.data(one, "/paying"), true);
    let problem = app.data(one, "/problems/paid");
    assert_eq!(problem, "Der Tag liegt in der Zukunft.");
    put(&mut app, "2026-11-20".into());
    assert_eq!(app.data(one, "/paying"), false, "{:?}", app.notice());
    assert_eq!(fact(&mut app, "Bezahlt am"), Some(json!("20.11.2026")));
    assert!(!app.shows(one.id(), "pay"));

    app.go(list);
    assert!(!app.shows(list.id(), "get_card"));
    assert!(app.shows(list.id(), "pay_card"));
    // Among all of them it needs no word any more.
    let tab = app.origin(list.id()) + app.at(list.id(), "shown", 0.05);
    app.press(tab);
    assert_eq!(app.data(list, "/shown"), "alle");
    assert_eq!(state(&mut app, id), Some((json!(""), json!("ghost"))));

    app.show(id);
    app.click(one.id(), "unpay");
    assert_eq!(fact(&mut app, "Bezahlt am"), None);
    assert!(app.shows(one.id(), "pay"));
    app.go(list);
    assert_eq!(state(&mut app, id), overdue);
}

/// Against a real mail server, started by `ext-runtime`'s
/// `tests/dovecot.sh --app`.
#[gpui::test]
#[ignore = "needs tests/dovecot.sh --app"]
fn invoices_arrive_from_a_real_mail_server(cx: &mut TestAppContext) {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let port = std::env::var("IMAP_TEST_PORT").expect("set by dovecot.sh");
    let ca = std::env::var("IMAP_TEST_CA").expect("set by dovecot.sh");
    let open = |demo: &mut Demo| {
        let mut roots = rustls::RootCertStore::empty();
        let ca = CertificateDer::from_pem_file(&ca).expect("the certificate");
        roots.add(ca).expect("a certificate authority");
        let places = Places::inside(demo.folder.path());
        let runner = Runner::process(env!("CARGO_BIN_EXE_easy-bizz"));
        demo.app = Arc::new(
            App::new(places, Box::new(FixedKeyStore::new([7; 32])))
                .with_outside(runner, Box::new(NetMail::with_roots(roots)))
                .with_reader(Reader::Here),
        );
    };
    let mut demo = Demo::empty();
    open(&mut demo);
    let mut app = start(cx, &demo);
    let (settings, id) = (Screen::Settings, "einstellungen");
    app.go(settings);
    let tab = app.origin(id) + app.at(id, "tabs", 0.95);
    app.press(tab);
    app.click(id, "mail_add");
    app.type_into(settings, "mail_server", &format!("localhost:{port}"));
    app.type_into(settings, "mail_user", "rechnung@muster.example");
    app.type_into(settings, "mail_password", "falsch");
    app.click(id, "mail_save.submit");
    let problem = app.data(settings, "/extension/problem");
    assert!(problem.as_str().unwrap().contains("abgelehnt"), "{problem}");
    // The password and the folder put right.
    app.click(id, "mail_change");
    app.shell.update(app.cx, |s, cx| {
        s.put(id, "/form/mail/folder", "Büro".into(), cx)
    });
    app.type_into(settings, "mail_password", "app \"pässwort\\ 1");
    app.click(id, "mail_save.submit");
    assert_eq!(app.data(settings, "/extension/problem"), "");
    // Four attachments, two of them the same files as the others.
    assert_eq!(app.notice().as_deref(), Some("2 neue Rechnungen"));
    app.go(Screen::Invoices);
    assert_ne!(app.data(Screen::Invoices, "/rows/1"), Value::Null);
    assert_eq!(app.data(Screen::Invoices, "/rows/2"), Value::Null);

    // Closed and opened again: the account is kept, nothing comes twice.
    app.close();
    let mut demo = demo.reopened();
    open(&mut demo);
    let mut app = start(cx, &demo);
    app.go(settings);
    app.shell.update(app.cx, |s, cx| {
        s.put(id, "/tab", "erweiterungen".into(), cx)
    });
    app.settle();
    assert_eq!(app.data(settings, "/extension/state"), "bereit");
    app.click(id, "mail_fetch");
    assert_eq!(app.data(settings, "/extension/problem"), "");
    assert_eq!(app.notice().as_deref(), Some("Keine neuen Rechnungen"));
    assert_eq!(demo.app.invoices(&Filter::default()).unwrap().len(), 2);
}

#[gpui::test]
fn the_app_fetches_on_its_own(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let id = demo.app.extensions().unwrap()[0].id.clone();
    demo.app.add_extension(&id).unwrap();
    let account = MailAccount {
        server: "imap.example.org".into(),
        folder: "INBOX".into(),
        username: "laden@example.org".into(),
    };
    demo.app
        .set_mail_account(&id, &account, demo::PASSWORD)
        .unwrap();
    let mut app = start(cx, &demo);
    assert_eq!(app.data(Screen::Invoices, "/state"), "leer");
    app.cx.executor().advance_clock(Duration::from_secs(60));
    app.settle();
    assert_eq!(app.notice().as_deref(), Some("2 neue Rechnungen"));
    assert_eq!(app.data(Screen::Invoices, "/state"), "liste");
}

#[gpui::test]
fn dark_mode_follows_the_system(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let mut app = start(cx, &demo);
    let mode = |app: &mut Window| app.shell.read_with(app.cx, |s, _| s.mode());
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

#[gpui::test]
fn tab_reaches_every_field_and_button(cx: &mut TestAppContext) {
    let demo = Demo::fresh();
    let mut app = start(cx, &demo);
    let setup = Screen::Setup.id();
    // Without a click before.
    let order = [
        "language",
        "name.field",
        "street.field",
        "post_code.field",
        "city.field",
        "vat_id.field",
        "iban.field",
        "create.submit",
        "from_folder",
        "from_backup",
    ];
    for id in order {
        app.key("tab");
        assert!(app.has_focus(setup, id), "{id}");
    }
    app.key("tab");
    assert!(app.has_focus(setup, "language"));
    app.key("shift-tab");
    assert!(app.has_focus(setup, "from_backup"));
    // A button is pressed by key.
    app.key("shift-tab");
    app.key("shift-tab");
    app.key("space");
    assert_eq!(
        app.data(Screen::Setup, "/problems/name"),
        "Bitte den Firmennamen eingeben."
    );
    // Its form goes, and Tab finds the next one.
    for text in ["Blumen", "Musterweg 1", "10115", "Berlin", "DE123456789"] {
        // The first field already has the keys: it is the one to fill.
        if text != "Blumen" {
            app.key("tab");
        }
        app.cx.simulate_input(text);
    }
    app.key("tab tab enter");
    assert_eq!(app.data(Screen::Setup, "/state"), "schluessel");
    app.key("tab");
    assert!(app.has_focus(setup, "language"));
    app.key("tab");
    assert!(app.has_focus(setup, "key_later"));
}

#[gpui::test]
fn tab_goes_from_the_screen_to_the_bar_and_back(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let mut app = start(cx, &demo);
    app.key("shift-tab");
    assert!(app.has_focus("leiste", "settings.links.link.0"));
    app.key("enter");
    assert_eq!(app.screen(), Screen::Settings);
    app.key("shift-tab");
    app.key("tab");
    assert!(!app.has_focus("leiste", "settings.links.link.0"));
    app.key("shift-tab");
    assert!(app.has_focus("leiste", "settings.links.link.0"));

    // A notice stands between the two.
    let broken = demo.folder.path().join("kaputt.xml");
    std::fs::write(&broken, "nichts").unwrap();
    app.go(Screen::Invoices);
    app.drop_files(&[broken]);
    assert!(app.notice().is_some());
    let links = Screen::TABS.len();
    for _ in 0..=links {
        app.key("shift-tab");
    }
    assert!(app.has_focus("hinweis", "close"));
    app.key("enter");
    assert_eq!(app.notice(), None);
}

#[gpui::test]
fn a_field_reached_by_tab_is_scrolled_into_view(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let mut app = start(cx, &demo);
    app.go(Screen::NewInvoice);
    app.cx.simulate_resize(size(px(960.0), px(600.0)));
    app.settle();
    let screen = Screen::NewInvoice.id();
    let mut lowest = px(0.0);
    for _ in 0..40 {
        app.key("tab");
        let (origin, frame) = app.shell.read_with(app.cx, |shell, cx| {
            let view = shell.surface(screen, cx).unwrap().read(cx);
            (view.origin(), view.focused().and_then(|i| view.frame(i)))
        });
        let Some(frame) = frame else { continue };
        let (top, bottom) = (origin.y + px(frame.y), origin.y + px(frame.y + frame.h));
        assert!(top >= px(0.0) && bottom <= px(600.0), "{top} to {bottom}");
        lowest = lowest.max(px(frame.y + frame.h));
    }
    // It was more than a window's worth.
    assert!(lowest > px(600.0), "{lowest}");
}

#[gpui::test]
fn a_known_customer_is_picked_by_key_while_typing(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    app.go(Screen::NewInvoice);
    let screen = Screen::NewInvoice.id();
    let known = demo.app.customers().unwrap().remove(0);
    app.key("tab tab");
    for (n, letter) in known.name.chars().take(4).enumerate() {
        app.cx.simulate_input(&letter.to_string());
        app.settle();
        assert!(app.has_focus(screen, "customer.field"), "after {n}");
    }
    app.key("tab enter");
    assert_eq!(
        app.data(Screen::NewInvoice, "/form/customer/name"),
        known.name.as_str()
    );
}

#[gpui::test]
fn a_known_customer_is_picked_by_mouse_while_typing(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    app.go(Screen::NewInvoice);
    let screen = Screen::NewInvoice.id();
    let known = demo.app.customers().unwrap().remove(0);
    let start: String = known.name.chars().take(4).collect();
    app.type_into(Screen::NewInvoice, "customer", &start);
    app.click(screen, "suggestion.0");
    let shown = app.shell.read_with(app.cx, |shell, cx| {
        let view = shell.surface(screen, cx).unwrap().read(cx);
        view.field_text("customer.field", cx)
    });
    assert_eq!(shown.as_deref(), Some(known.name.as_str()));
}

#[gpui::test]
fn tab_leaves_the_field_of_several_lines(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    app.go(Screen::NewInvoice);
    let screen = Screen::NewInvoice.id();
    app.type_into(Screen::NewInvoice, "note", "Danke");
    app.key("tab");
    assert!(!app.has_focus(screen, "note.field"));
    app.key("shift-tab");
    assert!(app.has_focus(screen, "note.field"));
    app.key("shift-tab");
    assert!(!app.has_focus(screen, "note.field"));
    assert_eq!(app.data(Screen::NewInvoice, "/form/note"), "Danke");
}

#[gpui::test]
fn what_is_there_on_demand_is_reached_by_key(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    let mut app = start(cx, &demo);
    let (form, id) = (Screen::NewInvoice, "neue-rechnung");
    app.go(form);
    let key = app.data(form, "/form/lines/0/key");
    let key = key.as_str().unwrap();
    let description = format!("description.{key}.field");
    app.tab_to(id, &format!("line_more.{key}"));
    // Opens the menu, and picks its only entry.
    app.key("enter");
    app.key("enter");
    app.tab_to(id, &description);
    app.cx.simulate_input("Tanne");
    app.key("tab");
    assert!(!app.has_focus(id, &description));
    assert_eq!(app.data(form, "/form/lines/0/description"), "Tanne");

    app.tab_to(id, "period_switch");
    app.key("space");
    assert!(app.shows(id, "period") && !app.shows(id, "delivery"));
    app.tab_to(id, "period.trigger");
    app.tab_to(id, "order_add");
    app.key("enter");
    app.tab_to(id, "order.field");
    app.cx.simulate_input("B-4711");
    app.settle();
    assert_eq!(app.data(form, "/form/order_reference"), "B-4711");
}

impl Window<'_> {
    /// Presses something whose control has no plain button to click.
    fn submit(&mut self, screen: Screen, event: &str, values: Value) {
        let mut request = Request::new(screen, event);
        request.values = values.as_object().unwrap().clone();
        self.shell
            .update(self.cx, |shell, cx| shell.submit(request, cx));
        self.settle();
    }

    fn put(&mut self, screen: Screen, path: &str, value: Value) {
        self.shell
            .update(self.cx, |s, cx| s.put(screen.id(), path, value, cx));
        self.settle();
    }

    /// Chooses a rate in the way the list of rates does.
    fn choose_rate(&mut self, line: usize, rate: &str) {
        let form = Screen::NewInvoice;
        self.put(form, &format!("/form/lines/{line}/rate"), rate.into());
        let key = self.data(form, &format!("/form/lines/{line}/key"));
        self.submit(form, "steuersatz", json!({"key": key, "rate": rate}));
    }

    fn rates(&mut self) -> Vec<Value> {
        let lines = self.data(Screen::NewInvoice, "/form/lines");
        let lines = lines.as_array().unwrap();
        lines.iter().map(|l| l["rate"].clone()).collect()
    }

    fn open_draft(&mut self, demo: &Demo) {
        let id = demo.app.drafts().unwrap()[0].id;
        let id = format!("entwurf:{id}");
        self.submit(Screen::Invoices, "zeigen", json!({"id": id}));
        assert_eq!(self.screen(), Screen::NewInvoice);
    }
}

#[gpui::test]
fn no_vat_is_for_the_whole_invoice_and_every_line_gets_its_rate_back(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    let (form, id) = (Screen::NewInvoice, "neue-rechnung");
    app.open_draft(&demo);
    assert_eq!(app.rates(), ["7", "19"]);
    assert_eq!(app.data(form, "/sums/gross"), "236,13\u{a0}€");

    // One line, but it would change the other: nothing happens unasked.
    app.choose_rate(0, "0");
    assert_eq!(app.rates(), ["7", "19"]);
    assert_eq!(app.data(form, "/zeroing"), true);
    assert_eq!(app.data(form, "/zero/rows/1/from"), "19\u{a0}%");
    assert_eq!(app.data(form, "/zero/from"), "236,13\u{a0}€");
    assert_eq!(app.data(form, "/zero/to"), "219,00\u{a0}€");
    app.click_dialog(id, "zero_no");
    assert_eq!(app.data(form, "/zeroing"), false);
    assert_eq!(app.rates(), ["7", "19"]);
    assert_eq!(demo.app.drafts().unwrap()[0].lines[0].vat_rate, 7.into());

    app.choose_rate(0, "0");
    app.click_dialog(id, "zero_yes");
    assert_eq!(app.rates(), ["0", "0"]);
    assert_eq!(app.data(form, "/without_vat"), true);
    assert_eq!(app.data(form, "/sums/gross"), "219,00\u{a0}€");

    // Back, also after the draft was closed: each line has its own rate.
    app.go(Screen::Invoices);
    app.open_draft(&demo);
    assert_eq!(app.rates(), ["0", "0"]);
    app.choose_rate(0, "7");
    assert_eq!(app.rates(), ["7", "19"]);
    assert_eq!(app.data(form, "/sums/gross"), "236,13\u{a0}€");
    assert_eq!(app.data(form, "/zeroing"), false);
}

#[gpui::test]
fn another_customer_does_not_get_the_address_of_the_one_before(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    let (form, id) = (Screen::NewInvoice, "neue-rechnung");
    app.open_draft(&demo);
    assert_eq!(app.data(form, "/form/customer/street"), "Hauptstraße 8");
    app.put(form, "/form/customer/name", "Hotel am Park GmbH".into());
    app.click(id, "issue");
    // Not issued with the café's address: first the question whose it is.
    assert_eq!(app.data(form, "/asking"), false);
    assert_eq!(app.data(form, "/addressing"), true);
    assert_eq!(app.data(form, "/address"), "");
    app.click_dialog(id, "address_yes");
    assert_eq!(app.data(form, "/addressing"), true, "nothing is chosen yet");
    // By key as well.
    app.tab_to(id, "address_option.0");
    app.tab_to(id, "address_option.1");
    app.key("enter");
    assert_eq!(app.data(form, "/address"), "zuletzt");
    app.click_dialog(id, "address_yes");
    assert_eq!(app.data(form, "/form/customer/street"), "Parkallee 3");
    assert_eq!(app.data(form, "/form/customer/city"), "Potsdam");
    assert_eq!(app.data(form, "/addressing"), false);
    assert_eq!(app.data(form, "/asking"), true);
    app.click_dialog(id, "ask_yes");
    let number = app.data(Screen::Invoice, "/invoice/title");
    assert_eq!(number, "Hotel am Park GmbH", "{:?}", app.notice());
    let buyer = app.data(Screen::Invoice, "/invoice/parties/1/lines");
    assert_eq!(buyer, "Parkallee 3\n14467 Potsdam");
}

#[gpui::test]
fn a_new_address_is_kept_and_asked_about_once(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    let (form, id) = (Screen::NewInvoice, "neue-rechnung");
    app.open_draft(&demo);
    app.put(form, "/form/customer/street", "Neue Straße 1".into());
    app.click(id, "issue");
    app.put(form, "/address", "entwurf".into());
    app.click_dialog(id, "address_yes");
    assert_eq!(app.data(form, "/form/customer/street"), "Neue Straße 1");
    assert_eq!(app.data(form, "/asking"), true);
    app.click_dialog(id, "ask_no");
    app.click(id, "issue");
    assert_eq!(app.data(form, "/addressing"), false);
    assert_eq!(app.data(form, "/asking"), true);
    app.click_dialog(id, "ask_no");

    // A name nobody knows over the address of a known customer.
    app.put(form, "/form/customer/name", "Bistro Neu".into());
    app.put(form, "/form/customer/street", "Hauptstraße 8".into());
    app.click(id, "issue");
    let question = app.data(form, "/question");
    let question = question.as_str().unwrap();
    assert!(
        question.contains("bisher die von Café Sonnenschein"),
        "{question}"
    );
}

#[gpui::test]
fn a_cancelled_invoice_leads_to_its_cancellation(cx: &mut TestAppContext) {
    let demo = Demo::new();
    demo.add_smtp();
    let (original, storno) = (demo.find("RE-2026-0002"), demo.find("RE-2026-0003"));
    let mut app = start(cx, &demo);
    let invoice = Screen::Invoice;
    app.show(original);
    // The old request for money does not go out again.
    assert!(!app.shows("rechnung", "send"));
    let labels = app.data(invoice, "/invoice/facts");
    let labels: Vec<&Value> = labels
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["label"])
        .collect();
    assert_eq!(labels, ["Ursprünglicher Betrag", "Lieferdatum"]);
    app.click("rechnung", "void_show");
    assert_eq!(app.data(invoice, "/id"), storno.to_string());
    app.click("rechnung", "send");
    assert_eq!(
        app.data(invoice, "/form/subject"),
        "Storno zu Rechnung RE-2026-0002 · Blumen Beispiel"
    );
    assert_eq!(app.data(invoice, "/invoice/file"), "RE-2026-0003.pdf");
    app.put(invoice, "/form/to", "buero@example.org".into());
    app.click_dialog("rechnung", "send_yes");
    let sent = demo.app.last_sent(storno).unwrap();
    assert_eq!(sent.map(|s| s.to).as_deref(), Some("buero@example.org"));
    assert!(demo.app.last_sent(original).unwrap().is_none());
}

/// Cents of `1.234,56 €`.
fn cents(shown: &Value) -> i64 {
    let shown = shown.as_str().unwrap();
    let digits: String = shown.chars().filter(char::is_ascii_digit).collect();
    let cents: i64 = digits.parse().unwrap();
    if shown.starts_with(['-', '−']) {
        -cents
    } else {
        cents
    }
}

#[gpui::test]
fn who_owes_whom_adds_up_without_credit_notes(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let credit = demo.take_in_credit();
    let credit = demo.find(credit);
    let mut app = start(cx, &demo);
    let (list, one) = (Screen::Invoices, Screen::Invoice);
    app.put(list, "/shown", "offen".into());
    app.submit(list, "change", json!({}));
    for side in ["/to_pay", "/to_get"] {
        let side = app.data(list, side);
        let rows = side["rows"].as_array().unwrap();
        assert!(!rows.is_empty());
        let sum: i64 = rows.iter().map(|r| cents(&r["total"])).sum();
        assert_eq!(cents(&side["sum"]), sum);
        assert!(rows.iter().all(|r| r["id"] != credit.to_string()));
    }

    // The supplier owes the shop: nothing to transfer, no due date.
    app.show(credit);
    assert_eq!(app.data(one, "/invoice/title"), "Gutschrift erhalten");
    assert_eq!(
        app.data(one, "/invoice/favour"),
        "53,50\u{a0}€ zu Ihren Gunsten"
    );
    assert!(app.shows(one.id(), "favour_text"));
    assert!(!app.shows(one.id(), "pay"));
    assert_eq!(app.data(one, "/invoice/facts"), json!([]));
    let payment = app.data(one, "/invoice/payment").to_string();
    assert!(payment.contains("Vom Lieferanten genanntes Datum: 16.12.2026"));
    assert!(!payment.contains("DE75"), "{payment}");
}

#[gpui::test]
fn a_bill_is_paid_with_its_own_words(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let id = demo.find("2026-004812");
    let mut app = start(cx, &demo);
    let one = Screen::Invoice;
    app.show(id);
    app.click(one.id(), "pay");
    assert_eq!(app.data(one, "/invoice/to_pay/title"), "Rechnung bezahlt?");
    assert_eq!(app.data(one, "/invoice/to_pay/amount"), "269,18\u{a0}€");
    assert!(app.shows(one.id(), "paid_by_us"));
    assert!(!app.shows(one.id(), "paid"));
}

#[gpui::test]
fn the_form_shows_how_the_total_comes_about(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    let form = Screen::NewInvoice;
    app.open_draft(&demo);
    let shown = app.data(form, "/sums/breakdown");
    let shown = shown.as_str().unwrap().replace('\u{a0}', " ");
    assert_eq!(shown, "219,00 € + 2,85 € (19 %) + 14,28 € (7 %)");
    assert_eq!(app.data(form, "/sums/gross"), "236,13\u{a0}€");
    assert!(app.shows(form.id(), "pays"));

    // No number, no sum: never the one from before.
    let change = |app: &mut Window, price: &str| {
        app.put(form, "/form/lines/0/price", price.into());
        app.submit(form, "change", json!({}));
    };
    change(&mut app, "abc");
    assert_eq!(app.data(form, "/sums/gross"), "–");
    assert_eq!(app.data(form, "/form/lines/0/total"), "–");
    assert_eq!(app.data(form, "/form/lines/1/total"), "15,00\u{a0}€");
    assert!(!app.shows(form.id(), "pays"));
    change(&mut app, "34,00");
    assert_eq!(app.data(form, "/sums/gross"), "236,13\u{a0}€");
}

#[gpui::test]
fn a_wrong_address_keeps_the_message(cx: &mut TestAppContext) {
    let demo = Demo::new();
    demo.add_smtp();
    let id = demo.find("RE-2026-0004");
    let mut app = start(cx, &demo);
    let one = Screen::Invoice;
    app.show(id);
    app.click(one.id(), "send");
    app.put(one, "/form/text", "Guten Tag, mein eigener Text.".into());
    app.put(one, "/form/to", "buero@".into());
    app.click_dialog(one.id(), "send_yes");
    assert_eq!(
        app.data(one, "/problems/to"),
        "Bitte E-Mail-Adresse prüfen."
    );
    assert_eq!(app.data(one, "/form/text"), "Guten Tag, mein eigener Text.");
    assert!(app.has_focus(one.id(), "send_to.field"));
    assert!(demo.app.last_sent(id).unwrap().is_none());
    app.put(one, "/form/to", "buero@example.org".into());
    app.click_dialog(one.id(), "send_yes");
    assert!(demo.app.last_sent(id).unwrap().is_some());
}

#[gpui::test]
fn a_search_without_a_hit_leads_to_all_invoices(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    let list = Screen::Invoices;
    app.put(list, "/shown", "offen".into());
    app.put(list, "/search", "RE-88123".into());
    app.submit(list, "change", json!({}));
    assert_eq!(app.data(list, "/view"), "nichts");
    assert_eq!(
        app.data(list, "/nothing"),
        "Keine offenen Rechnungen für „RE-88123“"
    );
    app.click(list.id(), "nothing_all");
    assert_eq!(app.data(list, "/shown"), "alle");
    assert_eq!(app.data(list, "/search"), "RE-88123");
    assert_eq!(app.data(list, "/rows").as_array().unwrap().len(), 1);
    assert!(app.has_focus(list.id(), "search.field"));

    app.click(list.id(), "search_clear");
    assert_eq!(app.data(list, "/search"), "");
    assert!(app.data(list, "/rows").as_array().unwrap().len() > 1);
    assert!(app.has_focus(list.id(), "search.field"));
    assert!(!app.shows(list.id(), "search_clear"));
}

#[gpui::test]
fn many_waiting_items_are_told_apart_and_done_one_after_the_other(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    // Of three suppliers, or booking one would settle them all.
    let sellers = [
        "Gärtnerei Grün GmbH",
        "Baumschule Beispiel",
        "Topf und Erde KG",
    ];
    let files: Vec<PathBuf> = sellers
        .iter()
        .enumerate()
        .map(|(i, seller)| {
            let number = format!("2026/NIEDERLASSUNG-SUED/ABTEILUNG-7/KORREKTUR-{i}");
            let received = Received {
                seller,
                number: &number,
                ..ROSES
            };
            demo.file(&format!("{i}.xml"), received.xml())
        })
        .collect();
    demo.app.import(&files).unwrap();
    let mut app = start(cx, &demo);
    let books = Screen::Bookkeeping;
    app.go(books);
    let open = app.data(books, "/open");
    let open = open.as_array().unwrap().clone();
    assert_eq!(open.len(), 3);
    let ids: Vec<&str> = open.iter().map(|r| r["id"].as_str().unwrap()).collect();
    for row in &open {
        let (line, full) = (row["line"].as_str().unwrap(), row["full"].as_str().unwrap());
        assert!(line.starts_with("02.11.2026  ·  2026/NIEDER"), "{line}");
        let end = &full[full.len() - 11..];
        assert!(line.contains(end), "{line}");
    }
    // The middle one is done: on with the one after it, then the first.
    app.click(books.id(), &format!("open_press.{}", ids[1]));
    app.click_dialog(books.id(), "book");
    assert!(app.has_focus(books.id(), &format!("open_press.{}", ids[2])));
    app.click(books.id(), &format!("open_press.{}", ids[2]));
    app.click_dialog(books.id(), "skip");
    assert_eq!(app.data(books, "/open").as_array().unwrap().len(), 1);
    assert!(app.has_focus(books.id(), &format!("open_press.{}", ids[0])));
}

/// The document the review shows, by the name of its file.
const FILE: &str = "/doc/file";

impl Window<'_> {
    /// Agrees to what is uncertain, one after the other, as Enter and
    /// "Stimmt" lead a person through it.
    fn agree_to_all(&mut self) -> usize {
        let marks = self.data(Screen::Review, "/marks");
        let marks = marks.as_object().unwrap().clone();
        let mut agreed = 0;
        for (field, _) in marks.iter().filter(|(_, m)| *m == "unsicher") {
            self.click(Screen::Review.id(), &format!("{field}_agree"));
            assert_eq!(self.data(Screen::Review, &format!("/marks/{field}")), "");
            agreed += 1;
        }
        agreed
    }

    fn resize(&mut self, width: f32, height: f32) {
        self.cx.simulate_resize(size(px(width), px(height)));
        self.settle();
    }
}

#[gpui::test]
fn read_pdfs_count_only_once_a_person_has_confirmed_them(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    demo.take_in_pdfs(&["b_gemischt", "a_normal"]);
    let mut app = start(cx, &demo);
    let (list, review) = (Screen::Invoices, Screen::Review);
    let id = review.id();
    // A suggestion only: not booked, no sum counts it.
    let status = |id: InvoiceId| demo.app.invoice(id).unwrap().row;
    let queue = demo.app.queue().unwrap();
    assert_eq!(queue.review.len(), 2);
    for waits in &queue.review {
        assert_eq!(status(*waits).status, Status::Review);
        assert_eq!(status(*waits).gross, None);
    }
    app.submit(list, "pruefen", json!({}));
    assert_eq!(app.screen(), review);
    assert_eq!(app.data(review, FILE), "a_normal.pdf");
    assert_eq!(app.data(review, "/doc/count"), "1 von 2");

    // What is missing or wrong stands in the way.
    let gross = app.data(review, "/form/gross");
    app.agree_to_all();
    app.put(review, "/form/gross", "1,00".into());
    app.click(id, "confirm");
    assert_eq!(app.data(review, FILE), "a_normal.pdf");
    let said = app.data(review, "/problems/gross");
    assert!(said.as_str().unwrap().starts_with("Netto und MwSt."));
    app.put(review, "/form/gross", gross);
    app.put(review, "/form/number", "".into());
    app.click(id, "confirm");
    assert_eq!(app.data(review, "/marks/number"), "fehlt");
    assert!(app.has_focus(id, "number.field"));
    assert_eq!(status(queue.review[1]).gross, None);
    app.cx.simulate_input("R-77");
    app.settle();

    // Confirmed with what the person typed; the next one is there.
    app.click(id, "confirm");
    assert_eq!(app.data(review, FILE), "b_gemischt.pdf");
    assert_eq!(app.data(review, "/doc/count"), "2 von 2");
    let row = status(queue.review[1]);
    assert_eq!(row.number.as_deref(), Some("R-77"));
    assert!(row.gross.is_some());
    // Skipped, it stays as it was.
    app.click(id, "skip");
    assert_eq!(app.screen(), list);
    assert_eq!(status(queue.review[0]).gross, None);
    assert_eq!(demo.app.queue().unwrap().review.len(), 1);
}

#[gpui::test]
fn what_is_uncertain_is_compared_first(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    demo.take_in_pdfs(&["s_a_unlesbar"]);
    let mut app = start(cx, &demo);
    let review = Screen::Review;
    app.submit(Screen::Invoices, "pruefen", json!({}));
    assert_eq!(app.data(review, "/doc/hard"), true);
    app.put(review, "/form/kind", "rechnung".into());
    for (field, text) in [
        ("partner", "Nordpapier GmbH"),
        ("number", "R-1"),
        ("date", "28.12.2026"),
        ("net", "100,00"),
        ("vat", "19,00"),
        ("gross", "119,00"),
    ] {
        app.put(review, &format!("/form/{field}"), text.into());
    }
    // One value is only a guess of the reader.
    app.put(review, "/unsure", json!({"number": "R-1"}));
    app.click(review.id(), "confirm");
    assert_eq!(app.screen(), review);
    assert_eq!(app.data(review, "/marks/number"), "unsicher");
    assert_ne!(app.data(review, "/problems/number"), Value::Null);
    assert_eq!(app.agree_to_all(), 1);
    assert_eq!(app.data(review, "/problems/number"), Value::Null);
    app.click(review.id(), "confirm");
    assert_eq!(app.screen(), Screen::Invoices);
    assert!(demo.app.queue().unwrap().review.is_empty());
}

#[gpui::test]
fn enter_goes_through_the_fields_and_confirms_nothing(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    demo.take_in_pdfs(&["a_normal"]);
    let mut app = start(cx, &demo);
    let id = Screen::Review.id();
    app.submit(Screen::Invoices, "pruefen", json!({}));
    app.click(id, "partner.field");
    let after = [
        "vat_id",
        "number",
        "date",
        "due_date",
        "net",
        "vat",
        "gross",
        "due",
        "iban",
        "reference",
    ];
    for field in after {
        app.key("enter");
        assert!(app.has_focus(id, &format!("{field}.field")), "{field}");
        assert_eq!(app.data(Screen::Review, "/field"), field);
    }
    app.key("enter");
    assert!(app.has_focus(id, "confirm"));
    assert_eq!(app.screen(), Screen::Review);
    assert_eq!(demo.app.queue().unwrap().review.len(), 1);
}

#[gpui::test]
fn a_document_that_is_no_invoice_is_put_aside_and_taken_back(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    demo.take_in_pdfs(&["b_gemischt", "a_normal"]);
    let mut app = start(cx, &demo);
    let review = Screen::Review;
    app.submit(Screen::Invoices, "pruefen", json!({}));
    app.put(review, "/form/number", "von Hand".into());
    let first = demo.app.queue().unwrap().review[1];
    app.click(review.id(), "aside");
    assert_eq!(app.data(review, FILE), "b_gemischt.pdf");
    let status = || demo.app.invoice(first).unwrap().row.status;
    assert_eq!(status(), Status::SetAside);
    assert_eq!(
        app.notice().as_deref(),
        Some("Beiseitegelegt, wird nicht gebucht")
    );
    app.click("hinweis", "action");
    assert_eq!(status(), Status::Review);
    assert_eq!(app.data(review, FILE), "a_normal.pdf");
}

#[gpui::test]
fn what_is_no_invoice_is_sorted_out_in_one_go(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    demo.take_in_pdfs(&["n_agb", "n_werbung", "n_lieferschein", "a_normal"]);
    let mut app = start(cx, &demo);
    let (list, sort) = (Screen::Invoices, Screen::SortOut);
    app.submit(list, "aussortieren", json!({}));
    let id = sort.id();
    assert_eq!(app.screen(), sort);
    assert_eq!(app.data(sort, "/rows").as_array().unwrap().len(), 3);
    // Looking at one keeps the choice.
    let chosen = app.data(sort, "/chosen");
    let first = app.data(sort, "/rows/0/id");
    app.submit(sort, "ansehen", json!({"id": first}));
    assert_eq!(app.screen(), Screen::Document);
    app.key("escape");
    assert_eq!(app.screen(), sort);
    assert_eq!(app.data(sort, "/chosen"), chosen);
    // All, then none, then all again.
    if app.data(sort, "/all") != true {
        app.submit(sort, "alle", json!({}));
    }
    assert_eq!(app.data(sort, "/chosen"), 3);
    app.submit(sort, "alle", json!({}));
    assert_eq!(app.data(sort, "/chosen"), 0);
    app.submit(sort, "alle", json!({}));

    app.click(id, "aside");
    assert_eq!(app.screen(), list);
    assert_eq!(app.notice().as_deref(), Some("3 Dateien beiseitegelegt"));
    assert!(demo.app.queue().unwrap().sort_out.is_empty());
    // Nothing is gone, and it comes back.
    let first: InvoiceId = first.as_str().unwrap().parse().unwrap();
    let kept = demo.app.invoice(first).unwrap();
    assert_eq!(kept.row.status, Status::SetAside);
    app.click("hinweis", "action");
    assert_eq!(demo.app.queue().unwrap().sort_out.len(), 3);
}

#[gpui::test]
fn a_pdf_opens_inside_the_app(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    demo.take_in_pdfs(&["a_normal", "g_zwei"]);
    demo.take(demo.file("kaputt.pdf", b"%PDF-1.7\nnichts"));
    let mut app = start(cx, &demo);
    let (list, one, viewer) = (Screen::Invoices, Screen::Invoice, Screen::Document);
    let of = |name: &str| {
        let rows = demo.app.invoices(&Filter::default()).unwrap();
        let named = |id: &InvoiceId| demo.app.invoice(*id).unwrap().file.name == name;
        rows.iter().map(|r| r.id).find(named).unwrap()
    };
    app.show(of("g_zwei.pdf"));
    app.submit(one, "oeffnen", json!({}));
    assert_eq!(app.screen(), viewer);
    assert_eq!(app.data(viewer, "/file"), "g_zwei.pdf");
    assert_eq!(app.data(viewer, "/pages"), 2);
    assert_eq!(app.data(viewer, "/unshown"), false);
    app.click(viewer.id(), "page_next");
    assert_eq!(app.data(viewer, "/page"), 1);
    app.key("pageup");
    assert_eq!(app.data(viewer, "/page"), 0);
    // It fits: there is no use for the button yet.
    assert_eq!(app.data(viewer, "/zoom/fit"), false);
    app.click(viewer.id(), "zoom_in");
    assert_eq!(app.data(viewer, "/zoom/fit"), true);
    app.key("escape");
    assert_eq!(app.screen(), one);

    // A broken file is said, and the app goes on.
    app.go(list);
    app.show(of("kaputt.pdf"));
    app.submit(one, "oeffnen", json!({}));
    assert_eq!(app.screen(), viewer);
    assert_eq!(app.data(viewer, "/file"), "kaputt.pdf");
    assert_eq!(app.data(viewer, "/unshown"), true);
    app.key("escape");
    assert_eq!(app.screen(), one);
    app.submit(one, "oeffnen", json!({}));
    assert_eq!(app.data(viewer, "/unshown"), true);
}

#[gpui::test]
fn a_small_window_shows_the_document_or_the_form(cx: &mut TestAppContext) {
    let demo = Demo::empty();
    demo.take_in_pdfs(&["a_normal"]);
    let mut app = start(cx, &demo);
    let review = Screen::Review;
    app.submit(Screen::Invoices, "pruefen", json!({}));
    assert_eq!(app.data(review, "/narrow"), false);
    assert!(app.shows(review.id(), "paper") && app.shows(review.id(), "form"));
    app.resize(960.0, 900.0);
    assert_eq!(app.data(review, "/narrow"), true);
    assert!(!app.shows(review.id(), "paper") && app.shows(review.id(), "form"));
    app.key("f6");
    assert!(app.shows(review.id(), "paper") && !app.shows(review.id(), "form"));
    // What stands in the way is shown, whatever side was there.
    app.put(review, "/form/number", "".into());
    app.click(review.id(), "confirm");
    assert!(app.has_focus(review.id(), "number.field"));
}

/// With the statement of December dropped on the settings.
fn start_with_bank<'a>(cx: &'a mut TestAppContext, demo: &Demo) -> Window<'a> {
    let mut app = start(cx, demo);
    app.go(Screen::Settings);
    let shell = app.shell.clone();
    app.cx.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.put("einstellungen", "/tab", "erweiterungen".into(), cx)
        })
    });
    app.settle();
    app.drop_files(&[demo.december()]);
    app
}

#[gpui::test]
fn clear_payments_are_confirmed_together_and_taken_back(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start_with_bank(cx, &demo);
    // Whose account it is comes first; nothing is taken in before.
    assert_eq!(app.screen(), Screen::Settings);
    assert_eq!(
        app.data(Screen::Settings, "/newcomer/name"),
        "Blumen Beispiel"
    );
    assert_eq!(app.data(Screen::Settings, "/asking"), true);
    assert!(demo.app.payments().unwrap().is_empty());
    app.click_dialog("einstellungen", "new_yes");
    let bank = Screen::Payments;
    assert_eq!(app.screen(), bank);
    assert_eq!(app.notice().as_deref(), Some("6 neue Zahlungen."));
    assert_eq!(app.data(bank, "/counts/suggested"), 3);

    // Once more: all of it is known.
    app.drop_files(&[demo.december()]);
    let known = "Keine neuen Zahlungen. Alle waren schon da.";
    assert_eq!(app.notice().as_deref(), Some(known));

    app.click("zahlungen", "all");
    assert_eq!(app.data(bank, "/clear/1/number"), "2026-004812");
    app.click_dialog("zahlungen", "all_yes");
    assert_eq!(app.data(bank, "/confirming"), false);
    assert_eq!(app.notice().as_deref(), Some("2 Zahlungen zugeordnet"));
    assert_eq!(app.data(bank, "/counts/done"), 2);
    let power = demo.find("2026-004812");
    let row = |demo: &Demo| demo.app.invoice(power).unwrap().row;
    assert_eq!(row(&demo).paid, "2026-12-11".parse().ok());

    app.click("hinweis", "action");
    assert_eq!(app.data(bank, "/counts/done"), 0);
    assert_eq!(row(&demo).paid, None);

    // It has a place in the bar now.
    app.click("leiste", "bank_bar.links.link.0");
    assert_eq!(app.screen(), Screen::Invoices);
    app.click("leiste", "bank_bar.links.link.3");
    assert_eq!(app.screen(), bank);
}

#[gpui::test]
fn closings_of_the_till_are_taken_in_and_asked_about(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let mut app = start(cx, &demo);
    // Dropped anywhere, an export of the till is known as one.
    app.drop_files(&[demo.till_export()]);
    let (books, closing) = (Screen::Bookkeeping, Screen::Closing);
    assert_eq!(app.screen(), books);
    let told = app.notice();
    assert_eq!(told.as_deref(), Some("16 neue Tagesabschlüsse."));
    assert_eq!(app.data(books, "/till/waiting"), 3);
    assert_eq!(app.data(books, "/till/count"), 16);
    let states = |app: &mut Window, n: usize| app.data(books, &format!("/closings/{n}/state"));
    assert_eq!(states(&mut app, 0), "5,00\u{a0}€ Unterschied");
    assert_eq!(states(&mut app, 1), "Auszahlung prüfen");
    assert_eq!(states(&mut app, 2), "Konto fehlt");
    // Its entries are not among the invoices.
    let rows = app.data(books, "/rows");
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .all(|r| r["number"] != "412")
    );

    // Nothing is chosen for the owner, and nothing booked without it.
    let taken_out = demo.closing("427");
    app.click("buchhaltung", &format!("till_number.{taken_out}"));
    assert_eq!(app.screen(), closing);
    app.click("tagesabschluss", "book");
    assert_eq!(app.screen(), closing);
    let missing = app.data(closing, "/form/questions/0/problems/account");
    assert_eq!(missing, "Bitte ein Konto wählen.");
    app.put(closing, "/form/questions/0/way", "0".into());
    app.click("tagesabschluss", "book");
    assert_eq!(app.screen(), books);
    assert_eq!(app.notice().as_deref(), Some("Tagesabschluss gebucht"));
    assert_eq!(app.data(books, "/till/waiting"), 2);
    assert_eq!(app.data(books, "/till_shown"), "offen");

    // And back, set aside and taken up again.
    app.click("buchhaltung", "till_toggle");
    app.click("buchhaltung", "till_toggle");
    app.click("buchhaltung", &format!("till_number.{taken_out}"));
    assert_eq!(app.data(closing, "/closing/state"), "gebucht");
    app.click("tagesabschluss", "undo");
    assert_eq!(app.data(closing, "/closing/state"), "offen");
    app.click("tagesabschluss", "aside");
    assert_eq!(app.data(books, "/till/waiting"), 2);
    let state = |demo: &Demo| demo.app.closing(taken_out).unwrap().state;
    assert_eq!(state(&demo), ClosingState::SetAside);

    // Once more: all of it is known.
    app.drop_files(&[demo.till_export()]);
    let known = "Keine neuen Tagesabschlüsse. Alle waren schon da.";
    assert_eq!(app.notice().as_deref(), Some(known));
    assert_eq!(
        app.data(Screen::Settings, "/till/registers/0/name"),
        "Kasse 1"
    );
}

#[gpui::test]
fn a_folder_of_the_till_is_read_and_forgotten(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let folder = demo.folder.path().join("Kasse");
    std::fs::create_dir(&folder).unwrap();
    std::fs::copy(demo.till_export(), folder.join("dezember.zip")).unwrap();
    demo.app
        .set_till_folder(Some(&folder), "2026-12-15".parse().ok())
        .unwrap();
    demo.app.fetch(TILL).unwrap();
    // Only from that day on.
    assert_eq!(demo.app.closings(None).unwrap().len(), 4);
    let mut app = start(cx, &demo);
    app.go(Screen::Settings);
    let settings = Screen::Settings;
    assert_eq!(app.data(settings, "/till/from"), "2026-12-15");
    let send = |app: &mut Window, event: &str| {
        let shell = app.shell.clone();
        app.cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.submit(Request::new(Screen::Settings, event), cx)
            })
        });
        app.settle();
    };
    // An earlier day brings in what lies before.
    app.put(settings, "/till/from", "2026-12-01".into());
    send(&mut app, "kasse-ab");
    assert_eq!(app.notice().as_deref(), Some("12 neue Tagesabschlüsse."));
    app.go(settings);
    send(&mut app, "kasse-vergessen");
    assert_eq!(app.data(settings, "/till/folder"), "");
    assert_eq!(demo.app.closings(None).unwrap().len(), 16);
}

/// Einstellungen > Erweiterungen, signing in at the bank.
fn sign_in(app: &mut Window, pin: &str) {
    app.put(Screen::Settings, "/form/bank/code", BANK.into());
    app.put(Screen::Settings, "/form/bank/user", "testuser1".into());
    app.put(Screen::Settings, "/form/bank/pin", pin.into());
    app.click_dialog("einstellungen", "talk_yes");
}

#[gpui::test]
fn an_account_is_read_straight_from_the_bank(cx: &mut TestAppContext) {
    let demo = Demo::new();
    demo.bank.becomes(DemoBank::model(Some(TanMethod::decoupled(
        923, "pushTAN", 1,
    ))));
    let mut app = start(cx, &demo);
    let settings = Screen::Settings;
    app.go(settings);
    app.put(settings, "/tab", "erweiterungen".into());
    app.click("einstellungen", "bank_online");
    assert_eq!(app.data(settings, "/talk/step"), "zugang");
    app.click_dialog("einstellungen", "talk_yes");
    let missing = app.data(settings, "/problems/bank.pin");
    assert_eq!(missing, "Die PIN fehlt.");

    // Refused: said in the dialog, the PIN is gone from it, nothing is kept.
    sign_in(&mut app, "falsch");
    assert_eq!(app.data(settings, "/talk/step"), "zugang");
    let problem = app.data(settings, "/talk/problem");
    assert!(
        problem
            .as_str()
            .unwrap()
            .starts_with("Die Bank hat Anmeldename oder PIN")
    );
    assert_eq!(app.data(settings, "/form/bank/pin"), "");
    assert_eq!(app.data(settings, "/form/bank/user"), "testuser1");
    assert!(demo.app.bank_logins().unwrap().is_empty());

    // Approved in the app of the bank, then the accounts are chosen.
    sign_in(&mut app, PIN);
    assert_eq!(app.data(settings, "/talk/step"), "konten");
    app.click_dialog("einstellungen", "talk_yes");
    let problem = app.data(settings, "/talk/problem");
    assert_eq!(problem, "Bitte wählen Sie mindestens ein Konto.");
    app.put(settings, "/talk/accounts/0/chosen", true.into());
    app.click_dialog("einstellungen", "talk_yes");
    assert_eq!(app.screen(), Screen::Payments);
    assert_eq!(app.notice().as_deref(), Some("3 neue Zahlungen."));
    assert_eq!(app.data(Screen::Payments, "/counts/suggested"), 2);

    // Another PIN at the bank: it says so once and then waits for the owner.
    let mut model = DemoBank::model(None);
    model.customer.pin = "neu-1".into();
    demo.bank.becomes(model);
    let id = demo.app.bank_logins().unwrap()[0].id;
    app.go(settings);
    app.click("einstellungen", "login_read.0");
    assert_eq!(app.data(settings, "/talk/step"), "pin");
    app.click_dialog("einstellungen", "talk_no");
    assert_eq!(app.data(settings, "/talk/open"), false);
    assert_eq!(
        app.data(settings, "/online/logins/0/action"),
        "PIN eingeben"
    );
    assert!(demo.app.read_bank(id, None).is_err());

    // Zahlungen leads there as well.
    app.go(Screen::Payments);
    app.click("zahlungen", "waiting_go");
    assert_eq!(app.screen(), settings);
    assert_eq!(app.data(settings, "/talk/step"), "pin");
    app.put(settings, "/form/bank/pin", "neu-1".into());
    app.click_dialog("einstellungen", "talk_yes");
    assert_eq!(app.data(settings, "/talk/open"), false);
    let told = app.notice();
    assert_eq!(told.as_deref(), Some("Abgerufen. Keine neuen Zahlungen."));
    assert_eq!(demo.app.bank_logins().unwrap()[0].problem, None);
}

#[gpui::test]
fn a_tan_is_typed_and_can_be_wrong(cx: &mut TestAppContext) {
    let demo = Demo::new();
    demo.bank.becomes(DemoBank::model(Some(TanMethod::typed(
        921, "chipTAN", "123456",
    ))));
    let mut app = start(cx, &demo);
    let settings = Screen::Settings;
    app.go(settings);
    app.put(settings, "/tab", "erweiterungen".into());
    app.click("einstellungen", "bank_online");
    sign_in(&mut app, PIN);
    assert_eq!(app.data(settings, "/talk/step"), "tan");
    app.put(settings, "/form/bank/tan", "000000".into());
    app.click_dialog("einstellungen", "talk_yes");
    let problem = app.data(settings, "/talk/problem");
    assert_eq!(problem, "TAN nicht angenommen. Bitte eine neue eingeben.");
    assert_eq!(app.data(settings, "/form/bank/tan"), "");
    app.put(settings, "/form/bank/tan", "123456".into());
    app.click_dialog("einstellungen", "talk_yes");
    assert_eq!(app.data(settings, "/talk/step"), "konten");
    // Given up: nothing is left of it.
    app.click_dialog("einstellungen", "talk_no");
    assert!(demo.app.bank_logins().unwrap().is_empty());
}

#[gpui::test]
fn a_payment_is_put_to_an_invoice_by_hand(cx: &mut TestAppContext) {
    let demo = Demo::new();
    demo.add_bank();
    let mut app = start(cx, &demo);
    let (bank, assign) = (Screen::Payments, Screen::Assign);
    app.click("leiste", "bank_bar.links.link.3");
    let paid = demo.payment("Skonto").id;
    app.click("zahlungen", &format!("look.{paid}"));
    assert_eq!(app.screen(), assign);
    assert!(app.has_focus("zuordnen", "search.field"));
    assert_eq!(app.data(assign, "/form/reason"), "skonto");
    assert_eq!(app.data(assign, "/sum/rate"), "Skonto (2\u{a0}%)");
    assert_eq!(app.data(assign, "/can"), true);

    // The search leaves what is chosen; a press on the row takes it off.
    app.cx.simulate_input("Stadtwerke");
    app.settle();
    let rows = app.data(assign, "/rows");
    let numbers: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["number"])
        .collect();
    assert_eq!(numbers, ["R-2026-017", "2026-004812"]);
    let painter = demo.find("R-2026-017");
    app.click("zuordnen", &format!("number.{painter}"));
    assert_eq!(app.data(assign, "/can"), false);
    // The payment is higher than this one.
    let power = demo.find("2026-004812");
    app.click("zuordnen", &format!("number.{power}"));
    assert_eq!(
        app.data(assign, "/sum/note"),
        "Die Zahlung ist höher. Fehlt noch eine Rechnung?"
    );

    // A look at the invoice, and back to the same choice.
    app.click("zuordnen", &format!("look.{power}"));
    assert_eq!(app.screen(), Screen::Invoice);
    app.click("rechnung", "back");
    assert_eq!(app.screen(), assign);
    assert_eq!(app.data(assign, "/rows/0/number"), "2026-004812");
    assert_eq!(app.data(assign, "/search"), "Stadtwerke");
    app.click("zuordnen", "confirm");
    assert_eq!(app.screen(), bank);
    assert!(!demo.app.invoice(power).unwrap().row.open);

    // The invoice shows it and takes it back.
    app.click("leiste", "bank_bar.links.link.0");
    app.show(power);
    assert_eq!(
        app.data(Screen::Invoice, "/payments/rows/0/id"),
        paid.to_string()
    );
    app.click("rechnung", "came_undo.0");
    app.click_dialog("rechnung", "undo_yes");
    assert_eq!(app.notice().as_deref(), Some("Zuordnung aufgehoben"));
    assert!(demo.app.invoice(power).unwrap().row.open);
}

#[gpui::test]
fn rent_belongs_to_no_invoice(cx: &mut TestAppContext) {
    let demo = Demo::new();
    demo.add_bank();
    let mut app = start(cx, &demo);
    app.click("leiste", "bank_bar.links.link.3");
    app.click("zahlungen", &format!("look.{}", demo.payment("Skonto").id));
    app.click("zuordnen", "back");
    let rent = demo.payment("Miete").id;
    let shell = app.shell.clone();
    app.cx.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            let mut request = Request::new(Screen::Payments, "oeffnen");
            request.values.insert("id".into(), rent.to_string().into());
            shell.submit(request, cx);
        })
    });
    app.settle();
    // Another payment: nothing of the last one is left.
    assert_eq!(app.data(Screen::Assign, "/payment/name"), "Hofhaus KG");
    assert_eq!(app.data(Screen::Assign, "/can"), false);
    app.click("zuordnen", "foot_none");
    app.click("zuordnen", "none_always");
    app.click("zuordnen", "mark");
    assert_eq!(app.screen(), Screen::Payments);
    assert_eq!(app.notice().as_deref(), Some("Als erledigt markiert"));
    let january = [("2026-12-30", "-950.00", "Hofhaus KG", "", "Miete Januar")];
    app.drop_files(&[demo.statement("Januar.xml", &january)]);
    assert_eq!(app.data(Screen::Payments, "/counts/done"), 2);
}

#[gpui::test]
fn a_folder_with_statements_is_read_at_the_start(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let folder = demo.folder.path().join("Kontoauszüge");
    std::fs::create_dir(&folder).unwrap();
    demo.app.set_statement_folder(Some(&folder)).unwrap();
    std::fs::copy(demo.december(), folder.join("dezember.xml")).unwrap();
    let mut app = start(cx, &demo);
    let ask = "Im Ordner liegt ein Kontoauszug von einem neuen Konto.";
    assert_eq!(app.notice().as_deref(), Some(ask));
    app.click("hinweis", "action");
    assert_eq!(app.screen(), Screen::Settings);
    app.click_dialog("einstellungen", "new_no");
    assert_eq!(app.data(Screen::Settings, "/asking"), false);
    assert!(!demo.app.has_bank().unwrap());
    app.close();

    // The answer is remembered.
    let demo = demo.reopened();
    let mut app = start(cx, &demo);
    assert_eq!(app.notice(), None);
    app.close();

    // A known account needs no question.
    demo.add_bank();
    let more = demo.statement(
        "mehr.xml",
        &[("2026-12-29", "-12.00", "Kiosk", "", "Zeitung")],
    );
    std::fs::copy(more, folder.join("mehr.xml")).unwrap();
    let demo = demo.reopened();
    let mut app = start(cx, &demo);
    assert_eq!(app.notice().as_deref(), Some("1 neue Zahlung."));
}

/// What the made-up program was asked to do.
#[cfg(unix)]
fn helped(demo: &Demo) -> String {
    let log = demo
        .folder
        .path()
        .join("updates/other/easy-bizz.AppImage.log");
    for _ in 0..100 {
        if let Ok(said) = std::fs::read_to_string(&log) {
            return said.trim().into();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    String::new()
}

#[cfg(unix)]
#[gpui::test]
fn a_new_version_is_said_once_and_installed_on_request(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let new = easy_bizz_desktop::backend::Version(0, 1, 7);
    releases::release(demo.folder.path(), new);
    let mut app = start(cx, &demo);
    app.cx.executor().advance_clock(Duration::from_secs(10));
    app.settle();
    assert_eq!(app.notice().as_deref(), Some("Version 0.1.7 ist bereit."));
    // It goes by itself, and does not come back with every look.
    app.cx.executor().advance_clock(Duration::from_secs(21));
    app.settle();
    assert_eq!(app.notice(), None);
    app.cx
        .executor()
        .advance_clock(Duration::from_secs(7 * 60 * 60));
    app.settle();
    assert_eq!(app.notice(), None);

    // What is typed comes first.
    let (settings, id) = (Screen::Settings, "einstellungen");
    app.go(settings);
    app.type_into(settings, "name", "Neu ");
    let tab = app.origin(id) + app.at(id, "tabs", 0.6);
    app.press(tab);
    assert_eq!(app.data(settings, "/tab"), "sicherung");
    assert_eq!(
        app.data(settings, "/updates/line"),
        "Version 0.1.7 ist bereit."
    );
    app.click(id, "updates_now");
    let unsaved = "Sie haben noch nicht gespeicherte Eingaben.";
    assert_eq!(app.notice().as_deref(), Some(unsaved));
    assert!(
        !demo
            .folder
            .path()
            .join("updates/other/easy-bizz.AppImage.log")
            .exists()
    );

    app.submit(settings, "speichern", json!({}));
    app.click(id, "updates_now");
    assert_eq!(helped(&demo), "update show");
}

#[cfg(unix)]
#[gpui::test]
fn closing_installs_the_new_version_unless_switched_off(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let new = easy_bizz_desktop::backend::Version(0, 1, 7);
    let mut app = start(cx, &demo);
    let (settings, id) = (Screen::Settings, "einstellungen");
    app.go(settings);
    let tab = app.origin(id) + app.at(id, "tabs", 0.6);
    app.press(tab);
    app.click(id, "updates_look");
    let line = app.data(settings, "/updates/line");
    let line = line.as_str().unwrap();
    assert!(
        line.starts_with("Version 0.1.6 · Aktuell · Geprüft heute um "),
        "{line}"
    );
    releases::release(demo.folder.path(), new);
    app.click(id, "updates_look");
    assert_eq!(
        app.data(settings, "/updates/line"),
        "Version 0.1.7 ist bereit."
    );

    app.click(id, "updates_on");
    assert_eq!(app.data(settings, "/updates/on"), false);
    app.close();
    demo.app.ends();
    let log = demo
        .folder
        .path()
        .join("updates/other/easy-bizz.AppImage.log");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!log.exists());

    let demo = demo.reopened();
    demo.app.set_updates(true).unwrap();
    demo.app.ends();
    assert_eq!(helped(&demo), "update quiet");
}

#[test]
fn the_program_says_whether_it_works_here() {
    let demo = Demo::empty();
    let run = |words: &[&str]| {
        let mut program = std::process::Command::new(env!("CARGO_BIN_EXE_easy-bizz"));
        // A home without any data: this one is nobody's.
        program
            .arg("update-probe")
            .args(words)
            .env("HOME", demo.folder.path());
        for name in ["XDG_DATA_HOME", "XDG_CONFIG_HOME"] {
            program.env_remove(name);
        }
        program.output().unwrap().status.code()
    };
    assert_eq!(run(&["version", env!("CARGO_PKG_VERSION")]), Some(0));
    assert_eq!(run(&["version", "9.9.9"]), Some(20));
    assert_eq!(run(&["data"]), Some(21));
}
