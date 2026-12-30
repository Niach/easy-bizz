//! The app in English: every screen, and the way there and back. A file of
//! its own, because the language is one for the whole process.

#[path = "../examples/screenshot/demo.rs"]
mod demo;

use std::collections::HashMap;
use std::time::Duration;

use easy_bizz_desktop::backend::{Backend, InvoiceId};
use easy_bizz_desktop::init;
use easy_bizz_desktop::lang::{self, Language};
use easy_bizz_desktop::router::Request;
use easy_bizz_desktop::screens::Screen;
use easy_bizz_desktop::shell::Shell;
use easy_bizz_desktop::theme::Appearance;
use gpui::{Entity, TestAppContext, VisualTestContext, prelude::*, px, size};
use serde_json::{Value, json};

use demo::{Demo, DemoBank, TanMethod};

struct Window<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
}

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

    fn open(&mut self, screen: Screen) {
        self.shell.update(self.cx, |s, cx| s.open(screen, cx));
        self.settle();
    }

    fn submit(&mut self, screen: Screen, event: &str, values: Value) {
        let mut request = Request::new(screen, event);
        request.values = values.as_object().unwrap().clone();
        if let Some(paths) = request.values.remove("paths") {
            request.paths = serde_json::from_value(paths).unwrap();
        }
        self.shell.update(self.cx, |s, cx| s.submit(request, cx));
        self.settle();
    }

    fn put(&mut self, screen: Screen, path: &str, value: Value) {
        self.shell
            .update(self.cx, |s, cx| s.put(screen.id(), path, value, cx));
        self.settle();
    }

    fn show(&mut self, id: InvoiceId) {
        self.open(Screen::Invoices);
        self.submit(Screen::Invoices, "zeigen", json!({"id": id}));
    }

    fn data(&mut self, screen: Screen) -> Value {
        self.shell
            .read_with(self.cx, |s, cx| s.data(screen.id(), cx).unwrap())
    }
}

/// Texts of `data` that are German in the list of translations.
fn german(data: &Value, texts: &HashMap<String, String>, at: &str, found: &mut Vec<String>) {
    match data {
        // What was typed, and what stands on the invoice.
        Value::Object(map) => {
            for (name, value) in map {
                if !matches!(name.as_str(), "form" | "accounts" | "payment") {
                    german(value, texts, &format!("{at}/{name}"), found);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| german(v, texts, at, found)),
        Value::String(text) if texts.get(text).is_some_and(|english| english != text) => {
            found.push(format!("{at}: {text}"));
        }
        _ => {}
    }
}

#[gpui::test]
fn every_screen_speaks_english_and_german_again(cx: &mut TestAppContext) {
    let texts: HashMap<String, String> =
        serde_json::from_str(include_str!("../assets/en.json")).unwrap();
    let demo = Demo::new();
    let copy = demo.take_in_twice();
    let credit = demo.take_in_credit();
    demo.take_in_pdfs(&[
        "s_a_unlesbar",
        "c_gutschrift",
        "a_normal",
        "n_agb",
        "n_angebot",
    ]);
    let backend = demo.app.clone();
    cx.update(init);
    let mut shell = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let built =
            cx.new(|cx| Shell::new(backend, Screen::default(), Appearance::System, window, cx));
        shell = Some(built.clone());
        gpui_component::Root::new(built, window, cx)
    });
    cx.simulate_resize(size(px(1200.0), px(1600.0)));
    let mut app = Window {
        shell: shell.unwrap(),
        cx,
    };
    app.settle();

    // Chosen in the settings; what was typed there stays.
    let settings = Screen::Settings;
    app.open(settings);
    app.put(settings, "/form/company/phone", "030 999".into());
    app.put(settings, "/language", "en".into());
    app.submit(settings, "sprache", json!({}));
    assert_eq!(lang::current(), Language::English);
    assert_eq!(app.data(settings)["form"]["company"]["phone"], "030 999");
    let backed_up = app.data(settings)["backed_up"].clone();
    assert_eq!(backed_up, "No backup yet");

    let mut left = Vec::new();
    for screen in Screen::TABS {
        app.open(screen);
        german(&app.data(screen), &texts, screen.id(), &mut left);
    }
    // Every kind of invoice.
    let numbers = ["RE-2026-0002", "RE-2026-0003", "RE-2026-0004", credit];
    let mut ids: Vec<_> = numbers.iter().map(|n| demo.find(n)).collect();
    ids.push(copy);
    ids.extend(
        demo.app
            .months()
            .unwrap()
            .iter()
            .flat_map(|m| m.open.iter().map(|r| r.id)),
    );
    for id in ids {
        app.show(id);
        german(&app.data(Screen::Invoice), &texts, "rechnung", &mut left);
    }
    // Plain PDFs: what is no invoice, and each one to confirm.
    let (list, review) = (Screen::Invoices, Screen::Review);
    app.open(list);
    app.submit(list, "aussortieren", json!({}));
    german(
        &app.data(Screen::SortOut),
        &texts,
        "aussortieren",
        &mut left,
    );
    app.open(list);
    app.submit(list, "pruefen", json!({}));
    for _ in 0..3 {
        // Asks for what is missing.
        app.put(review, "/form/number", "".into());
        app.submit(review, "bestaetigen", json!({}));
        assert_eq!(app.data(review)["marks"]["number"], "fehlt");
        german(&app.data(review), &texts, "pruefen", &mut left);
        app.submit(review, "ueberspringen", json!({}));
    }
    // The bank account: a new one, suggestions, one payment, its invoice.
    let bank = Screen::Payments;
    app.open(bank);
    let statement = demo.december();
    app.submit(bank, "auszug-laden", json!({"paths": [statement]}));
    assert_eq!(app.data(bank)["asking"], true);
    german(&app.data(bank), &texts, "zahlungen", &mut left);
    app.submit(bank, "konto-hinzufuegen", json!({}));
    for shown in ["vorschlaege", "ohne"] {
        app.put(bank, "/shown", shown.into());
        app.open(bank);
        german(&app.data(bank), &texts, "zahlungen", &mut left);
        let first = app.data(bank)["rows"].as_array().unwrap().last().unwrap()["id"].clone();
        app.submit(bank, "oeffnen", json!({"id": first}));
        german(&app.data(Screen::Assign), &texts, "zuordnen", &mut left);
        app.submit(Screen::Assign, "zurueck", json!({}));
    }
    app.put(bank, "/shown", "vorschlaege".into());
    app.open(bank);
    app.submit(bank, "alle-bestaetigen", json!({}));
    app.submit(bank, "erledigte", json!({}));
    german(&app.data(bank), &texts, "zahlungen", &mut left);
    app.show(demo.find("2026-004812"));
    german(&app.data(Screen::Invoice), &texts, "rechnung", &mut left);
    app.open(settings);
    german(&app.data(settings), &texts, "einstellungen", &mut left);
    // The talk with the bank: a refused PIN, a wrong TAN, the accounts.
    let chip = TanMethod::typed(921, "chipTAN", "123456");
    demo.bank.becomes(DemoBank::model(Some(chip)));
    app.submit(settings, "bank-einrichten", json!({}));
    for (pin, tan, step) in [
        ("falsch", "", "zugang"),
        (demo::PIN, "", "tan"),
        ("", "000000", "tan"),
        ("", "123456", "konten"),
        ("", "", "konten"),
    ] {
        app.put(settings, "/form/bank/code", demo::BANK.into());
        app.put(settings, "/form/bank/user", "testuser1".into());
        app.put(settings, "/form/bank/pin", pin.into());
        app.put(settings, "/form/bank/tan", tan.into());
        app.submit(settings, "bank-weiter", json!({}));
        assert_eq!(app.data(settings)["talk"]["step"], step);
        german(&app.data(settings), &texts, "bank", &mut left);
    }
    app.submit(settings, "bank-abbrechen", json!({}));
    assert_eq!(left, Vec::<String>::new());

    // The customer's mail stays German.
    demo.add_smtp();
    let id = demo.find("RE-2026-0004");
    app.show(id);
    app.submit(Screen::Invoice, "senden", json!({}));
    let form = app.data(Screen::Invoice)["form"].clone();
    assert!(form["text"].as_str().unwrap().starts_with("Guten Tag,"));
    assert_eq!(form["subject"], "Rechnung RE-2026-0004 von Blumen Beispiel");

    // And back; it is remembered for the next start.
    app.open(settings);
    app.put(settings, "/language", "de".into());
    app.submit(settings, "sprache", json!({}));
    assert_eq!(app.data(settings)["backed_up"], "Noch keine Sicherung");
    let places = easy_bizz_desktop::app::Places::inside(demo.folder.path());
    assert_eq!(places.language(), Some(Language::German));
}
