//! Screenshots of the app's screens, drawn off screen: no window opens, no
//! display is needed, nobody's desktop is touched.
//!
//! ```text
//! cargo run -p easy-bizz-desktop --example screenshot -- \
//!     [--view <name>]              (default: all; `--view liste` prints them)
//!     [--theme light|dark]         (default: both)
//!     [--language de|en]          (default: de)
//!     [--size 1200x800]
//!     [--out <folder or file.png>] (default: target/screenshots)
//! ```
//!
//! Needs Vulkan on Linux; Mesa's software driver will do.

mod demo;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use easy_bizz_desktop::backend::{
    Backend, BankTalk, News, Part, PaymentState, TILL, UpdateProblem, Version,
};
use easy_bizz_desktop::lang::{self, Language};
use easy_bizz_desktop::router::{Go, OPEN, Request};
use easy_bizz_desktop::screens::{IMPORT, STATEMENTS, Screen, update_news};
use easy_bizz_desktop::shell::Shell;
use easy_bizz_desktop::theme::Appearance;
use easy_bizz_desktop::update::Progress;
use easy_bizz_desktop::{icons, init, root};
use gpui::{AppContext as _, Context, HeadlessAppContext, Size, px, size};
use serde_json::{Value, json};

use demo::{BANK, Demo, DemoBank, PIN, TanMethod, releases};

/// What a picture starts from.
#[derive(Clone, Copy, PartialEq)]
enum Data {
    Fresh,
    Empty,
    Filled,
}

/// What happens on the screen before the picture is taken.
type Steps = fn(&Demo, &mut Shell, &mut Context<Shell>);

struct View {
    name: &'static str,
    data: Data,
    screen: Screen,
    steps: &'static [Steps],
}

const fn view(name: &'static str, data: Data, screen: Screen, steps: &'static [Steps]) -> View {
    View {
        name,
        data,
        screen,
        steps,
    }
}

fn press(shell: &mut Shell, event: &str, values: Value, cx: &mut Context<Shell>) {
    let mut request = Request::new(shell.screen(), event);
    if let Value::Object(values) = values {
        request.values = values;
    }
    shell.submit(request, cx);
}

fn open_draft(demo: &Demo, shell: &mut Shell, cx: &mut Context<Shell>) {
    let id = demo.app.drafts().expect("the drafts")[0].id;
    press(shell, "zeigen", json!({"id": format!("entwurf:{id}")}), cx);
}

fn look_at(demo: &Demo, shell: &mut Shell, number: &str, cx: &mut Context<Shell>) {
    let id = demo.find(number).to_string();
    press(shell, "zeigen", json!({"id": id}), cx);
}

/// The reader's test files: invoices, and what is none.
const PDFS: &[&str] = &[
    "n_agb",
    "n_angebot",
    "n_auftrag",
    "n_datenschutz",
    "n_lieferschein",
    "n_mahnung",
    "n_preise",
    "n_versand",
    "n_werbung",
    "c_gutschrift",
    "s_a_unlesbar",
    "g_zwei",
    "s_b_schief",
    "a_normal",
];

/// Takes them in and opens one of them beside its form.
fn review(demo: &Demo, shell: &mut Shell, name: &str, cx: &mut Context<Shell>) {
    demo.take_in_pdfs(PDFS);
    let all = demo
        .app
        .invoices(&Default::default())
        .expect("the invoices");
    let file = format!("{name}.pdf");
    let row = all.iter().find(|r| r.file_name.as_ref() == Some(&file));
    let id = row.expect("it was taken in").id;
    press(
        shell,
        "zeigen",
        json!({"id": format!("vorschlag:{id}")}),
        cx,
    );
}

/// With a bank account, on the payment with this reference.
fn assign(demo: &Demo, shell: &mut Shell, reference: &str, cx: &mut Context<Shell>) {
    let id = demo.payment(reference).id;
    press(shell, "oeffnen", json!({"id": id}), cx);
}

/// Opens Zahlungen once there is an account.
fn bank(demo: &Demo, shell: &mut Shell, cx: &mut Context<Shell>) {
    demo.add_bank();
    shell.open(Screen::Payments, cx);
}

/// Buchhaltung with the till's December.
fn till(demo: &Demo, shell: &mut Shell, cx: &mut Context<Shell>) {
    demo.add_till();
    shell.open(Screen::Bookkeeping, cx);
}

fn closing(demo: &Demo, shell: &mut Shell, number: &str, cx: &mut Context<Shell>) {
    let id = demo.closing(number).to_string();
    press(shell, "abschluss", json!({ "id": id }), cx);
}

/// The dialog with the bank, up to where it asks for an approval.
fn at_bank(demo: &Demo, shell: &mut Shell, approve: Option<TanMethod>, cx: &mut Context<Shell>) {
    demo.bank.becomes(DemoBank::model(approve));
    let put = |shell: &mut Shell, path: &str, value: &str, cx: &mut Context<Shell>| {
        shell.put("einstellungen", path, value.into(), cx)
    };
    put(shell, "/tab", "erweiterungen", cx);
    put(shell, "/talk/step", "zugang", cx);
    put(shell, "/form/bank/code", BANK, cx);
    put(shell, "/form/bank/user", "testuser1", cx);
    put(shell, "/form/bank/pin", PIN, cx);
    press(shell, "bank-weiter", json!({}), cx);
}

/// An access that was read once; the bank wants `approve` from then on.
fn bank_access(demo: &Demo, approve: Option<TanMethod>, pin: &str) {
    let app = &demo.app;
    let talk = app.sign_in_at_bank(BANK, "testuser1", PIN);
    let Ok(BankTalk::Choose(accounts)) = talk else {
        panic!("{talk:?}");
    };
    app.choose_accounts(vec![accounts[0].iban.clone()])
        .expect("read it");
    let mut model = DemoBank::model(approve);
    model.customer.pin = pin.into();
    demo.bank.becomes(model);
}

/// Everything is said about the payments.
fn bank_done(demo: &Demo, shell: &mut Shell, cx: &mut Context<Shell>) {
    demo.add_bank();
    let all = demo.app.payments().expect("the payments");
    for p in all {
        let done = match p.state {
            PaymentState::Open(Some(m)) => demo.app.settle(p.id, m.parts),
            _ => demo.app.settle_as_other(p.id, false).map(|_| ()),
        };
        done.expect("settle it");
    }
    shell.open(Screen::Payments, cx);
}

/// Pays a part of the power bill.
fn bank_part(demo: &Demo, shell: &mut Shell, cx: &mut Context<Shell>) {
    demo.add_bank();
    let part = [(
        "2026-12-20",
        "-100.00",
        "Stadtwerke Musterstadt",
        "",
        "2026-004812 Rate 1",
    )];
    let file = demo.statement("Teil.xml", &part);
    demo.app
        .import_statements(&[file], &[])
        .expect("the statement");
    let payment = demo.payment("Rate 1");
    let part = Part {
        id: demo.find("2026-004812"),
        amount: payment.transaction.amount,
        discount: Default::default(),
    };
    demo.app.settle(payment.id, vec![part]).expect("settle it");
    look_at(demo, shell, "2026-004812", cx);
}

/// The settings about new versions, after a look for one.
fn updates(demo: &Demo, shell: &mut Shell, cx: &mut Context<Shell>) {
    demo.app.look_for_update().expect("look");
    shell.go(Go::to(Screen::Settings).with("/tab", "sicherung"), cx);
}

const VIEWS: &[View] = &[
    view(PROGRESS, Data::Fresh, Screen::Setup, &[]),
    view("update-karte", Data::Filled, Screen::Settings, &[updates]),
    view(
        "update-bereit",
        Data::Filled,
        Screen::Settings,
        &[|d, s, cx| {
            releases::release(d.folder.path(), Version(0, 1, 7));
            updates(d, s, cx);
        }],
    ),
    view(
        "update-hinweis",
        Data::Filled,
        Screen::Invoices,
        &[|_, s, cx| s.tell_version(Version(0, 1, 7), true, cx)],
    ),
    view(
        "update-fertig",
        Data::Filled,
        Screen::Invoices,
        &[|_, s, cx| {
            s.say(
                update_news(News::Updated(Version(0, 1, 7)), Version(0, 1, 7)),
                cx,
            )
        }],
    ),
    view(
        "update-zurueck",
        Data::Filled,
        Screen::Invoices,
        &[|_, s, cx| {
            let news = News::Failed(Version(0, 1, 7), UpdateProblem::Start);
            s.say(update_news(news, Version(0, 1, 6)), cx);
        }],
    ),
    view(
        "bank-karte",
        Data::Filled,
        Screen::Settings,
        &[|_, s, cx| s.put("einstellungen", "/tab", "erweiterungen".into(), cx)],
    ),
    view(
        "bank-zugang",
        Data::Filled,
        Screen::Settings,
        &[
            |_, s, cx| s.put("einstellungen", "/tab", "erweiterungen".into(), cx),
            |_, s, cx| press(s, "bank-einrichten", json!({}), cx),
        ],
    ),
    view(
        "bank-konten",
        Data::Filled,
        Screen::Settings,
        &[|d, s, cx| at_bank(d, s, None, cx)],
    ),
    view(
        "bank-handy",
        Data::Filled,
        Screen::Settings,
        // A picture cannot wait for a phone: only what the dialog says.
        &[
            |d, s, cx| at_bank(d, s, None, cx),
            |_, s, cx| {
                for (path, value) in [
                    ("/talk/step", "handy"),
                    ("/talk/title", "Auf dem Handy freigeben"),
                    (
                        "/talk/text",
                        "Öffnen Sie die App Ihrer Bank, prüfen Sie die Anfrage und geben Sie sie frei.",
                    ),
                    ("/talk/go", ""),
                ] {
                    s.put("einstellungen", path, value.into(), cx);
                }
            },
        ],
    ),
    view(
        "bank-tan",
        Data::Filled,
        Screen::Settings,
        &[|d, s, cx| at_bank(d, s, Some(TanMethod::typed(921, "chipTAN", "123456")), cx)],
    ),
    view(
        "bank-bereit",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            bank_access(d, None, PIN);
            s.go(Go::to(Screen::Settings).with("/tab", "erweiterungen"), cx)
        }],
    ),
    view(
        "bank-pin",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            bank_access(d, None, "neu");
            let id = d.app.bank_logins().expect("the access")[0].id;
            d.app.read_bank(id, None).expect("it is refused");
            let go = Go::to(Screen::Settings).with("/tab", "erweiterungen");
            s.go(go.with("/wanted", id.to_string()), cx)
        }],
    ),
    view(
        "bank-wartet",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            bank_access(d, Some(TanMethod::typed(921, "chipTAN", "123456")), PIN);
            let id = d.app.bank_logins().expect("the access")[0].id;
            d.app.read_bank(id, None).expect("it asks");
            d.app.leave_bank().expect("left");
            s.open(Screen::Payments, cx)
        }],
    ),
    view("kasse", Data::Filled, Screen::Invoices, &[till]),
    view(
        "kasse-tage",
        Data::Filled,
        Screen::Invoices,
        &[till, |_, s, cx| press(s, "kasse-tage", json!({}), cx)],
    ),
    view(
        "kasse-offen",
        Data::Filled,
        Screen::Invoices,
        &[till, |_, s, cx| press(s, "kasse-offen", json!({}), cx)],
    ),
    view(
        "kasse-abschluss",
        Data::Filled,
        Screen::Invoices,
        &[till, |d, s, cx| closing(d, s, "420", cx)],
    ),
    view(
        "kasse-konto",
        Data::Filled,
        Screen::Invoices,
        &[till, |d, s, cx| closing(d, s, "426", cx)],
    ),
    view(
        "kasse-entnahme",
        Data::Filled,
        Screen::Invoices,
        &[
            till,
            |d, s, cx| closing(d, s, "427", cx),
            |_, s, cx| s.put("tagesabschluss", "/form/questions/0/way", "0".into(), cx),
        ],
    ),
    view(
        "kasse-unterschied",
        Data::Filled,
        Screen::Invoices,
        &[
            till,
            |d, s, cx| closing(d, s, "428", cx),
            |_, s, cx| press(s, "buchen", json!({}), cx),
        ],
    ),
    view(
        "kasse-datev",
        Data::Filled,
        Screen::Invoices,
        &[till, |_, s, cx| press(s, "export-pruefen", json!({}), cx)],
    ),
    view(
        "kasse-geladen",
        Data::Filled,
        Screen::Settings,
        &[|d, s, cx| {
            let mut request = Request::new(Screen::Settings, "kasse-laden");
            request.paths = vec![d.till_export()];
            s.submit(request, cx)
        }],
    ),
    view(
        "kasse-falsch",
        Data::Filled,
        Screen::Settings,
        &[
            |_, s, cx| s.put("einstellungen", "/tab", "erweiterungen".into(), cx),
            |d, s, cx| {
                let mut request = Request::new(Screen::Settings, "kasse-laden");
                request.paths = vec![d.file("Bilder.zip", "kein Export")];
                s.submit(request, cx)
            },
        ],
    ),
    view(
        "kasse-ordner",
        Data::Filled,
        Screen::Settings,
        &[|d, s, cx| {
            let file = d.till_export();
            let from = chrono::NaiveDate::from_ymd_opt(2026, 12, 1);
            d.app
                .set_till_folder(file.parent(), from)
                .expect("the folder");
            d.app.fetch(TILL).expect("read");
            let go = Go::to(Screen::Settings);
            s.go(go.with("/tab", "erweiterungen"), cx)
        }],
    ),
    view("zahlungen", Data::Filled, Screen::Invoices, &[bank]),
    view(
        "zahlungen-ohne",
        Data::Filled,
        Screen::Invoices,
        &[bank, |_, s, cx| {
            s.put("zahlungen", "/shown", "ohne".into(), cx);
            s.open(Screen::Payments, cx)
        }],
    ),
    view(
        "zahlungen-erledigt",
        Data::Filled,
        Screen::Invoices,
        &[bank_done, |_, s, cx| press(s, "erledigte", json!({}), cx)],
    ),
    view(
        "zahlungen-fertig",
        Data::Filled,
        Screen::Invoices,
        &[bank_done],
    ),
    view(
        "zahlungen-alle",
        Data::Filled,
        Screen::Invoices,
        &[bank, |_, s, cx| {
            s.put("zahlungen", "/confirming", true.into(), cx)
        }],
    ),
    view(
        "zahlungen-konto",
        Data::Filled,
        Screen::Payments,
        &[|d, s, cx| {
            let mut request = Request::new(Screen::Payments, STATEMENTS);
            request.paths = vec![d.december()];
            s.submit(request, cx)
        }],
    ),
    view("zahlungen-leer", Data::Filled, Screen::Payments, &[]),
    view(
        "zuordnen",
        Data::Filled,
        Screen::Invoices,
        &[bank, |d, s, cx| assign(d, s, "Skonto", cx)],
    ),
    view(
        "zuordnen-offen",
        Data::Filled,
        Screen::Invoices,
        &[bank, |d, s, cx| assign(d, s, "Terminal", cx)],
    ),
    view(
        "zuordnen-keine",
        Data::Filled,
        Screen::Invoices,
        &[
            bank,
            |d, s, cx| assign(d, s, "Miete", cx),
            |_, s, cx| s.put("zuordnen", "/none", true.into(), cx),
        ],
    ),
    view(
        "rechnung-teilbezahlt",
        Data::Filled,
        Screen::Invoices,
        &[bank_part],
    ),
    view(
        "rechnung-zuordnung",
        Data::Filled,
        Screen::Invoices,
        &[bank_part, |d, s, cx| {
            let id = d.payment("Rate 1").id;
            press(s, "zuordnung-fragen", json!({"id": id}), cx)
        }],
    ),
    view(
        "erweiterung-bank",
        Data::Filled,
        Screen::Settings,
        &[
            |d, s, cx| {
                d.add_bank();
                let folder = d.folder.path().join("Kontoauszüge");
                std::fs::create_dir_all(&folder).expect("the folder");
                d.app.set_statement_folder(Some(&folder)).expect("use it");
                s.open(Screen::Settings, cx)
            },
            |_, s, cx| s.put("einstellungen", "/tab", "erweiterungen".into(), cx),
        ],
    ),
    view(
        "belege",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, _, _| d.take_in_pdfs(PDFS),
            |_, s, cx| s.open(Screen::Invoices, cx),
        ],
    ),
    view(
        "belege-lesen",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, _, _| d.take_in_pdfs(PDFS),
            |_, s, cx| s.open(Screen::Invoices, cx),
            |_, s, cx| {
                let reading = json!({"shown": true, "busy": true, "percent": 49,
                    "text": easy_bizz_desktop::tr!("{} von {} gelesen", 74, 150),
                    "sort_out": 8, "review": 66});
                s.put("rechnungen", "/reading", reading, cx)
            },
        ],
    ),
    view(
        "beleg-pruefen",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| review(d, s, "g_zwei", cx)],
    ),
    view(
        "beleg-pruefen-scan",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| review(d, s, "s_b_schief", cx)],
    ),
    view(
        "beleg-pruefen-unlesbar",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| review(d, s, "s_a_unlesbar", cx),
            |_, s, cx| press(s, "bestaetigen", json!({}), cx),
        ],
    ),
    view(
        "beleg-pruefen-gutschrift",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| review(d, s, "c_gutschrift", cx)],
    ),
    view(
        "beleg-pruefen-seite",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| review(d, s, "a_normal", cx),
            |_, s, cx| press(s, "weiter", json!({"field": "vat"}), cx),
            |_, s, cx| s.put("pruefen", "/side", "beleg".into(), cx),
        ],
    ),
    view(
        "aussortieren",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            d.take_in_pdfs(PDFS);
            press(s, "aussortieren", json!({}), cx)
        }],
    ),
    view(
        "dokument",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| look_at(d, s, "RE-2026-0004", cx),
            |_, s, cx| press(s, "oeffnen", json!({}), cx),
        ],
    ),
    view(
        "dokument-fehler",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| look_at(d, s, "RE-2026-0004", cx),
            |_, s, cx| press(s, "oeffnen", json!({}), cx),
            |_, s, cx| s.put("dokument", "/unshown", true.into(), cx),
        ],
    ),
    view("einrichten", Data::Fresh, Screen::Setup, &[]),
    view(
        "einrichten-fehler",
        Data::Fresh,
        Screen::Setup,
        &[|_, s, cx| press(s, "anlegen", json!({}), cx)],
    ),
    view(
        "einrichten-postleitzahl",
        Data::Fresh,
        Screen::Setup,
        &[
            |_, s, cx| {
                let form = json!({"name": "Atelier Birke", "street": "Birkenweg 4",
                "post_code": "", "city": "Bremen", "vat_id": "", "iban": "", "key": ""});
                s.put("einrichten", "/form", form, cx)
            },
            |_, s, cx| press(s, "anlegen", json!({}), cx),
        ],
    ),
    view(
        "schluessel",
        Data::Fresh,
        Screen::Setup,
        &[
            |_, s, cx| {
                let c = demo::company();
                let form = json!({"name": c.name, "street": c.street, "post_code": c.post_code,
                "city": c.city, "vat_id": c.vat_id, "iban": c.iban, "key": ""});
                s.put("einrichten", "/form", form, cx)
            },
            |_, s, cx| press(s, "anlegen", json!({}), cx),
        ],
    ),
    view("rechnungen-leer", Data::Empty, Screen::Invoices, &[]),
    view("rechnungen", Data::Filled, Screen::Invoices, &[]),
    view(
        "import",
        Data::Filled,
        Screen::Invoices,
        &[|demo, s, cx| {
            let new = demo::Received {
                seller: "Gärtnerei Grün GmbH",
                number: "G-5521",
                date: "2026-12-02",
                due: "2026-12-16",
                rate: 7,
                lines: &[("Schnittrosen, 60 cm", "200", "0.85")],
            };
            let known = demo.folder.path().join("strom-november.xml");
            let mut request = Request::new(Screen::Invoices, IMPORT);
            request.paths = vec![
                demo.file("G-5521.xml", new.xml()),
                known,
                demo.file("Urlaubsfoto.jpg", [0xff, 0xd8, 0xff]),
            ];
            s.submit(request, cx);
        }],
    ),
    view(
        "rechnung",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| look_at(d, s, "RE-88123", cx)],
    ),
    view(
        "rechnung-hinweise",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| look_at(d, s, "R-2026-017", cx)],
    ),
    view(
        "rechnung-unterpositionen",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            let number = d.take_in_nested();
            look_at(d, s, number, cx)
        }],
    ),
    view(
        "rechnung-keine",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| look_at(d, s, "Kassenbon Großmarkt.pdf", cx)],
    ),
    view(
        "rechnung-doppelt",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            let copy = d.take_in_twice().to_string();
            press(s, "zeigen", json!({"id": copy}), cx)
        }],
    ),
    view(
        "gutschrift",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            let number = d.take_in_credit();
            look_at(d, s, number, cx)
        }],
    ),
    view(
        "rechnungen-klaeren",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| {
                d.take_in_twice();
                s.put("rechnungen", "/shown", "klaeren".into(), cx)
            },
            |_, s, cx| s.open(Screen::Invoices, cx),
        ],
    ),
    view(
        "rechnungen-ungesichert",
        Data::Filled,
        Screen::Invoices,
        &[|_, s, cx| {
            let last = easy_bizz_desktop::tr!("Letzte Sicherung am {}", "03.12.2026");
            s.put("rechnungen", "/last_backup", last.into(), cx);
            s.put("rechnungen", "/unsaved", true.into(), cx)
        }],
    ),
    view(
        "rechnungen-offen",
        Data::Filled,
        Screen::Invoices,
        &[
            |_, s, cx| s.put("rechnungen", "/shown", "offen".into(), cx),
            |_, s, cx| s.open(Screen::Invoices, cx),
        ],
    ),
    view(
        "rechnungen-nichts",
        Data::Filled,
        Screen::Invoices,
        &[
            |_, s, cx| {
                s.put("rechnungen", "/shown", "offen".into(), cx);
                s.put("rechnungen", "/search", "Café".into(), cx)
            },
            |_, s, cx| s.open(Screen::Invoices, cx),
        ],
    ),
    view(
        "rechnung-bezahlen",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| look_at(d, s, "RE-2026-0004", cx),
            |_, s, cx| press(s, "bezahlt", json!({}), cx),
        ],
    ),
    view(
        "rechnung-gestellt",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| look_at(d, s, "RE-2026-0004", cx)],
    ),
    view(
        "rechnung-senden",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| {
                d.add_smtp();
                look_at(d, s, "RE-2026-0004", cx)
            },
            |_, s, cx| press(s, "senden", json!({}), cx),
        ],
    ),
    view(
        "storno-senden",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| {
                d.add_smtp();
                look_at(d, s, "RE-2026-0003", cx)
            },
            |_, s, cx| press(s, "senden", json!({}), cx),
        ],
    ),
    view(
        "storno",
        Data::Filled,
        Screen::Invoices,
        &[
            |d, s, cx| look_at(d, s, "RE-2026-0004", cx),
            |_, s, cx| s.put("rechnung", "/asking", true.into(), cx),
        ],
    ),
    view("neue-rechnung", Data::Filled, Screen::NewInvoice, &[]),
    view(
        "neue-rechnung-entwurf",
        Data::Filled,
        Screen::Invoices,
        &[open_draft],
    ),
    view(
        "neue-rechnung-ohne-steuer",
        Data::Filled,
        Screen::Invoices,
        &[open_draft, |_, s, cx| {
            let key =
                s.data("neue-rechnung", cx).expect("the form")["form"]["lines"][0]["key"].clone();
            press(s, "steuersatz", json!({"key": key, "rate": "0"}), cx)
        }],
    ),
    view(
        "neue-rechnung-adresse",
        Data::Filled,
        Screen::Invoices,
        &[
            open_draft,
            |_, s, cx| {
                let name = "Hotel am Park GmbH";
                s.put("neue-rechnung", "/form/customer/name", name.into(), cx)
            },
            |_, s, cx| press(s, "pruefen", json!({}), cx),
        ],
    ),
    view(
        "neue-rechnung-alles",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            let id = d.draft_with_everything();
            press(s, "zeigen", json!({"id": format!("entwurf:{id}")}), cx)
        }],
    ),
    view(
        "neue-rechnung-fehler",
        Data::Filled,
        Screen::NewInvoice,
        &[
            |_, s, cx| s.put("neue-rechnung", "/form/format", "xrechnung".into(), cx),
            |_, s, cx| {
                let key = s.data("neue-rechnung", cx).expect("the form")["form"]["lines"][0]["key"]
                    .clone();
                press(s, "steuersatz", json!({"key": key, "rate": "0"}), cx)
            },
            |_, s, cx| press(s, "pruefen", json!({}), cx),
        ],
    ),
    view(
        "rechnung-storniert",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| look_at(d, s, "RE-2026-0002", cx)],
    ),
    view("buchhaltung-leer", Data::Empty, Screen::Bookkeeping, &[]),
    view(
        "buchhaltung",
        Data::Filled,
        Screen::Bookkeeping,
        &[|_, s, cx| {
            s.put("buchhaltung", "/month", "2026-11".into(), cx);
            press(s, "monat", json!({}), cx)
        }],
    ),
    view(
        "buchung",
        Data::Filled,
        Screen::Bookkeeping,
        &[|d, s, cx| {
            let id = d.find("RE-88123").to_string();
            press(s, "klaeren", json!({"id": id}), cx)
        }],
    ),
    view(
        "buchung-angaben",
        Data::Filled,
        Screen::Bookkeeping,
        &[|d, s, cx| {
            let id = d.find("Kassenbon Großmarkt.pdf").to_string();
            press(s, "klaeren", json!({"id": id}), cx)
        }],
    ),
    view(
        "datev-export",
        Data::Filled,
        Screen::Bookkeeping,
        &[
            |_, s, cx| {
                s.put("buchhaltung", "/month", "2026-10".into(), cx);
                press(s, "monat", json!({}), cx)
            },
            |_, s, cx| press(s, "export-pruefen", json!({}), cx),
        ],
    ),
    view(
        "datev-export-bestaetigen",
        Data::Filled,
        Screen::Bookkeeping,
        &[
            |d, s, cx| {
                d.book_proposed("2026-003977");
                s.put("buchhaltung", "/month", "2026-10".into(), cx);
                press(s, "monat", json!({}), cx)
            },
            |_, s, cx| {
                // Where the person's own system would ask for the folder.
                let home = dirs::home_dir().expect("a home folder");
                let mut request = Request::new(Screen::Bookkeeping, "ordner");
                request.paths = vec![home.join("Dokumente/Buchhaltung/Oktober 2026")];
                s.submit(request, cx)
            },
        ],
    ),
    view(
        "viele",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            d.take_in_many();
            s.open(Screen::Invoices, cx)
        }],
    ),
    view(
        "viele-rechnung",
        Data::Filled,
        Screen::Invoices,
        &[|d, s, cx| {
            d.take_in_many();
            look_at(d, s, demo::LONG_NUMBER, cx)
        }],
    ),
    view(
        "viele-buchhaltung",
        Data::Filled,
        Screen::Bookkeeping,
        &[|d, s, cx| {
            d.take_in_many();
            s.put("buchhaltung", "/month", "2026-11".into(), cx);
            press(s, "monat", json!({}), cx)
        }],
    ),
    view("einstellungen", Data::Filled, Screen::Settings, &[]),
    view(
        "einstellungen-logo",
        Data::Filled,
        Screen::Settings,
        &[|d, s, cx| {
            let mut request = Request::new(Screen::Settings, "logo-waehlen");
            request.paths = vec![d.logo()];
            s.submit(request, cx)
        }],
    ),
    view(
        "einstellungen-steuerberatung",
        Data::Filled,
        Screen::Settings,
        &[|_, s, cx| s.put("einstellungen", "/tab", "steuerberatung".into(), cx)],
    ),
    view(
        "einstellungen-kontenrahmen-fest",
        Data::Filled,
        Screen::Settings,
        &[|d, s, cx| {
            d.hand_over();
            s.put("einstellungen", "/tab", "steuerberatung".into(), cx);
            press(s, OPEN, json!({}), cx)
        }],
    ),
    view(
        "buchhaltung-skr04",
        Data::Filled,
        Screen::Bookkeeping,
        &[|d, s, cx| {
            d.use_skr04();
            s.put("buchhaltung", "/month", "2026-11".into(), cx);
            press(s, "monat", json!({}), cx)
        }],
    ),
    view(
        "einstellungen-sicherung",
        Data::Filled,
        Screen::Settings,
        &[|_, s, cx| s.put("einstellungen", "/tab", "sicherung".into(), cx)],
    ),
    view(
        "erweiterung",
        Data::Empty,
        Screen::Settings,
        &[|_, s, cx| s.put("einstellungen", "/tab", "erweiterungen".into(), cx)],
    ),
    view(
        "erweiterung-zugang",
        Data::Empty,
        Screen::Settings,
        &[
            |_, s, cx| s.put("einstellungen", "/tab", "erweiterungen".into(), cx),
            |_, s, cx| press(s, "erweiterung-hinzufuegen", json!({}), cx),
        ],
    ),
    view(
        "versand-zugang",
        Data::Empty,
        Screen::Settings,
        &[|_, s, cx| {
            s.put("einstellungen", "/tab", "erweiterungen".into(), cx);
            s.put("einstellungen", "/smtp_editing", true.into(), cx)
        }],
    ),
    view(
        "erweiterung-bereit",
        Data::Empty,
        Screen::Settings,
        &[
            |d, s, cx| {
                d.add_mailbox(demo::PASSWORD);
                d.add_smtp();
                s.open(Screen::Settings, cx)
            },
            |_, s, cx| s.put("einstellungen", "/tab", "erweiterungen".into(), cx),
        ],
    ),
    view(
        "erweiterung-fehler",
        Data::Empty,
        Screen::Settings,
        &[
            |d, s, cx| {
                d.add_mailbox("falsch");
                s.open(Screen::Settings, cx)
            },
            |_, s, cx| s.put("einstellungen", "/tab", "erweiterungen".into(), cx),
        ],
    ),
];

struct Args {
    views: Vec<&'static View>,
    themes: Vec<Appearance>,
    size: (u16, u16),
    out: PathBuf,
}

fn args() -> Result<Args, String> {
    let mut args = Args {
        views: VIEWS.iter().collect(),
        themes: vec![Appearance::Light, Appearance::Dark],
        size: (1200, 800),
        out: "target/screenshots".into(),
    };
    let mut given = std::env::args().skip(1);
    while let Some(flag) = given.next() {
        let value = given.next().ok_or(format!("{flag} needs a value"))?;
        let unknown = || format!("{flag}: unknown value {value}");
        match flag.as_str() {
            "--view" => {
                args.views.retain(|v| v.name == value);
                if args.views.is_empty() {
                    let names: Vec<_> = VIEWS.iter().map(|v| v.name).collect();
                    return Err(format!("the views: {}", names.join(", ")));
                }
            }
            "--theme" => {
                args.themes = match value.as_str() {
                    "light" => vec![Appearance::Light],
                    "dark" => vec![Appearance::Dark],
                    _ => return Err(unknown()),
                }
            }
            "--language" => {
                let language = Language::from_code(&value).ok_or_else(unknown)?;
                lang::set(language);
            }
            "--size" => {
                let parts = value.split_once('x').ok_or_else(unknown)?;
                let side = |s: &str| s.parse::<u16>().map_err(|_| unknown());
                args.size = (side(parts.0)?, side(parts.1)?);
            }
            "--out" => args.out = value.into(),
            _ => return Err(format!("unknown option {flag} {value}")),
        }
    }
    let single = args.views.len() * args.themes.len() == 1;
    if args.out.extension().is_some() && !single {
        return Err("--out names one file: give --view and --theme too".into());
    }
    Ok(args)
}

/// The small window of the program that replaces itself.
const PROGRESS: &str = "update-fenster";

fn progress(theme: Appearance, args: &Args) -> Result<PathBuf, String> {
    let text = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
        "Inter",
    ));
    let mut cx = HeadlessAppContext::with_platform(
        text,
        Arc::new(icons::Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(init);
    let mode = theme.mode(gpui::WindowAppearance::Light);
    let window = cx
        .open_window(size(px(460.0), px(132.0)), |_, cx| {
            cx.new(|_| Progress { mode })
        })
        .map_err(|e| format!("{e:#}"))?;
    cx.run_until_parked();
    let image = cx
        .capture_screenshot(window.into())
        .map_err(|e| format!("{e:#}"))?;
    let name = if theme == Appearance::Dark {
        "dark"
    } else {
        "light"
    };
    std::fs::create_dir_all(&args.out).map_err(|e| e.to_string())?;
    let file = args.out.join(format!("{PROGRESS}-{name}.png"));
    image.save(&file).map_err(|e| e.to_string())?;
    Ok(file)
}

fn capture(view: &View, theme: Appearance, args: &Args) -> Result<PathBuf, String> {
    // Only the bundled fonts, so a picture is the same on every machine.
    let text = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
        "Inter",
    ));
    let mut cx = HeadlessAppContext::with_platform(
        text,
        Arc::new(icons::Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(init);
    let demo = match view.data {
        Data::Fresh => Demo::fresh(),
        Data::Empty => Demo::empty(),
        Data::Filled => Demo::new(),
    };
    let window_size: Size<_> = size(px(args.size.0.into()), px(args.size.1.into()));
    let mut shell = None;
    let window = cx
        .open_window(window_size, |window, cx| {
            let (root, built) = root(demo.app.clone(), view.screen, theme, window, cx);
            shell = Some(built);
            root
        })
        .map_err(|e| format!("{e:#}"))?;
    let shell = shell.expect("the window was built");
    // Layout settles over a few frames (measured texts, entrance motion).
    let settle = |cx: &mut HeadlessAppContext| {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(300));
            cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
                .map_err(|e| format!("{e:#}"))?;
        }
        Ok::<_, String>(())
    };
    settle(&mut cx)?;
    for step in view.steps {
        cx.update(|cx| shell.update(cx, |shell, cx| step(&demo, shell, cx)));
        settle(&mut cx)?;
    }
    let image = cx
        .capture_screenshot(window.into())
        .map_err(|e| format!("{e:#}"))?;

    let file = if args.out.extension().is_some() {
        args.out.clone()
    } else {
        let theme = if theme == Appearance::Dark {
            "dark"
        } else {
            "light"
        };
        args.out.join(format!("{}-{theme}.png", view.name))
    };
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    image.save(&file).map_err(|e| e.to_string())?;
    Ok(file)
}

fn main() -> ExitCode {
    let shots = args().and_then(|args| {
        for view in &args.views {
            for &theme in &args.themes {
                let file = match view.name {
                    PROGRESS => progress(theme, &args)?,
                    _ => capture(view, theme, &args)?,
                };
                println!("{}", file.display());
            }
        }
        Ok(())
    });
    match shots {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
