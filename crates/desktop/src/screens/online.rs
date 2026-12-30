//! Einstellungen: the accounts read straight from the bank. One dialog goes
//! with the conversation: sign in, approve, choose the accounts.

use chrono::Local;
use serde_json::{Map, Value, json};

use super::extensions::moment;
use super::invoice::iban;
use super::{Screen, bank};
use crate::backend::{
    Backend, BankProblem, BankTalk, Challenge, Login, LoginId, Picture, Proof, Result, UserError,
    all_banks, search_banks,
};
use crate::lang::t;
use crate::router::{Action, Go, Request, Update};
use crate::tr;

/// The event that reads the accounts of an access; the shell and Zahlungen
/// lead to it.
pub(crate) const READ: &str = "bank-abrufen";
/// Follows on itself.
pub(super) const WAIT: &str = "bank-warten";

/// What the card shows of the accesses.
pub(super) fn show(backend: &dyn Backend, update: Update) -> Result<Update> {
    let logins = backend.bank_logins()?;
    let logins: Vec<Value> = logins.iter().map(login).collect();
    Ok(update
        .set(
            "/online",
            json!({"offered": backend.has_online_banking(), "logins": logins}),
        )
        .set("/form/bank", blank("", "")))
}

fn blank(code: &str, user: &str) -> Value {
    json!({"code": code, "user": user, "pin": "", "device": "", "tan": ""})
}

fn login(login: &Login) -> Value {
    let today = Local::now().date_naive();
    let problem = login.problem.as_ref();
    json!({
        "id": login.id,
        "name": login.bank,
        "when": login.fetched.map_or(String::new(), |at| {
            tr!("Zuletzt abgerufen {}", moment(at, today))
        }),
        "problem": problem.map_or(String::new(), waits),
        "daily": login.daily,
        "action": match problem {
            Some(BankProblem::Pin | BankProblem::Locked) => t("PIN eingeben"),
            Some(BankProblem::Approval | BankProblem::Declined | BankProblem::Expired) => {
                t("Jetzt freigeben")
            }
            _ => t("Jetzt abrufen"),
        },
    })
}

/// Why nothing comes by itself any more, in the card and in a notice.
pub(crate) fn waits(problem: &BankProblem) -> String {
    match problem {
        BankProblem::Approval | BankProblem::Declined | BankProblem::Expired => {
            t("Die Bank braucht Ihre Freigabe. Der Abruf wartet.").into()
        }
        BankProblem::Unreachable => {
            t("Bank nicht erreichbar. easy-bizz versucht es später noch einmal.").into()
        }
        other => failed(other),
    }
}

fn failed(problem: &BankProblem) -> String {
    match problem {
        BankProblem::Pin => t("Die Bank hat Anmeldename oder PIN abgelehnt. easy-bizz versucht es nie von selbst erneut. Prüfen Sie beides, bevor Sie sich wieder anmelden."),
        BankProblem::Locked => t("Die Bank hat den Zugang gesperrt. Bitte wenden Sie sich an Ihre Bank."),
        BankProblem::Declined => t("Die Bank hat die Freigabe nicht angenommen. Die bisherigen Zahlungen bleiben erhalten."),
        BankProblem::Approval | BankProblem::Expired => t("Die Freigabe ist abgelaufen. Es wurden keine neuen Zahlungen geladen."),
        BankProblem::Unreachable => t("Bank nicht erreichbar. Bitte später erneut versuchen."),
        BankProblem::Untrusted => t("Die Verbindung zur Bank ist nicht sicher. Es wurde nichts gesendet."),
        BankProblem::Unregistered => t("Die Bank nimmt diese Version von easy-bizz nicht an. Bitte installieren Sie die neueste Version."),
        BankProblem::NotOffered => t("Diese Bank bietet den Abruf für Ihren Zugang nicht an. Kontoauszüge können Sie weiterhin als Datei laden."),
        BankProblem::Refused(words) => return tr!("Die Bank hat abgelehnt: {}", words),
        BankProblem::Unreadable => t("Die Antwort der Bank ist nicht lesbar. Bitte später erneut versuchen."),
    }
    .into()
}

/// What an access that waits offers in a notice.
pub(crate) fn offer(login: &Login) -> Action {
    let mut values = Map::new();
    values.insert("id".into(), login.id.to_string().into());
    Action {
        label: match login.problem {
            Some(BankProblem::Pin | BankProblem::Locked) => t("PIN eingeben"),
            _ => t("Jetzt freigeben"),
        },
        screen: Screen::Settings,
        event: READ,
        values,
    }
}

/// From another screen to the conversation with this bank.
pub(super) fn at(login: LoginId) -> Go {
    Go::to(Screen::Settings)
        .with("/tab", "erweiterungen")
        .with("/wanted", login.to_string())
}

// ---- the dialog ----------------------------------------------------------------

/// A step of the dialog, all of it.
#[derive(Default)]
struct Page<'a> {
    step: &'a str,
    title: &'a str,
    text: String,
    /// What went wrong the last time.
    problem: String,
    /// The button that goes on; empty for none.
    go: &'a str,
    picture: String,
    accounts: Vec<Value>,
}

impl Page<'_> {
    fn on(self, update: Update) -> Update {
        update
            .set("/talk/step", self.step)
            .set("/talk/title", self.title)
            .set("/talk/text", self.text)
            .set("/talk/problem", self.problem)
            .set("/talk/go", self.go)
            .set("/talk/picture", self.picture)
            .set("/talk/accounts", self.accounts)
            .set("/problems/bank.code", "")
            .set("/problems/bank.user", "")
            .set("/problems/bank.pin", "")
            .set("/problems/bank.device", "")
            .set("/problems/bank.tan", "")
            // Secrets do not stay on the screen.
            .set("/form/bank/pin", "")
            .set("/form/bank/tan", "")
            .set("/talk/open", true)
    }
}

fn sign_in_page(problem: String) -> Page<'static> {
    Page {
        step: "zugang",
        title: t("Bankzugang einrichten"),
        problem,
        go: t("Anmelden"),
        ..Page::default()
    }
}

fn pin_page(problem: String) -> Page<'static> {
    Page {
        step: "pin",
        title: t("PIN eingeben"),
        problem,
        go: t("Anmelden"),
        ..Page::default()
    }
}

/// Another access: which bank, and who.
pub(super) fn set_up(_: &dyn Backend, _: &Request) -> Result<Update> {
    let bank = |b: &crate::backend::OnlineBank| json!({"value": b.code, "label": format!("{} · {}", b.name, b.code)});
    let banks: Vec<Value> = all_banks().iter().map(bank).collect();
    let update = Update::new()
        .set("/banks", banks)
        .set("/form/bank", blank("", ""))
        .set("/talk/login", "")
        .set("/talk/bank", "");
    Ok(sign_in_page(String::new()).on(update))
}

/// Reads an access again; the person is here to approve.
pub(super) fn read(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let wanted = match request.text("id") {
        "" => request.at("/wanted").as_str().unwrap_or(""),
        id => id,
    };
    let logins = backend.bank_logins()?;
    let login = logins.iter().find(|l| l.id.to_string() == wanted);
    let login = login.ok_or_else(|| UserError::new("Diesen Bankzugang gibt es nicht mehr."))?;
    let update = Update::new()
        .set("/wanted", "")
        .set("/talk/login", login.id.to_string())
        .set("/talk/bank", login.bank.clone());
    if let Some(problem @ (BankProblem::Pin | BankProblem::Locked)) = &login.problem {
        return Ok(pin_page(failed(problem)).on(update));
    }
    let talk = backend.read_bank(login.id, None)?;
    said(backend, request, talk, update, true)
}

/// The dialog's button.
pub(super) fn go_on(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let typed = |name: &str| {
        let text = request.at(&format!("/form/bank/{name}")).as_str();
        text.unwrap_or("").to_string()
    };
    let at_field = |mut e: UserError| {
        for p in &mut e.fields {
            p.field = match p.field.as_str() {
                "bank" => "bank.code".into(),
                field => format!("bank.{field}"),
            };
        }
        e
    };
    let login: Option<LoginId> = request
        .at("/talk/login")
        .as_str()
        .and_then(|l| l.parse().ok());
    let missing = |field: &str, text: &str| {
        Ok(Update::new().set(format!("/problems/bank.{field}"), said_of(text)))
    };
    let step = request.at("/talk/step").as_str().unwrap_or("");
    let mut update = Update::new();
    let talk = match (step, login) {
        ("pin", Some(login)) => backend
            .read_bank(login, Some(&typed("pin")))
            .map_err(at_field)?,
        ("fehler", Some(login)) => backend.read_bank(login, None)?,
        ("zugang", _) => {
            let code = bank_code(&typed("code"));
            update = update.set("/form/bank/code", code.clone());
            backend
                .sign_in_at_bank(&code, &typed("user"), &typed("pin"))
                .map_err(at_field)?
        }
        ("geraet", _) => match typed("device").trim() {
            "" => return missing("device", "Der Name fehlt."),
            name => backend.name_tan_device(name)?,
        },
        ("tan", _) => match typed("tan").trim() {
            "" => return missing("tan", "Die TAN fehlt."),
            tan => backend.send_tan(tan)?,
        },
        ("handy", _) => backend.await_approval()?,
        ("konten", _) => {
            let accounts = request.at("/talk/accounts").as_array();
            let chosen = accounts.into_iter().flatten();
            let chosen = chosen.filter(|a| a["chosen"] == true);
            let ibans: Vec<String> = chosen
                .filter_map(|a| Some(a["id"].as_str()?.to_string()))
                .collect();
            if ibans.is_empty() {
                let text = t("Bitte wählen Sie mindestens ein Konto.");
                return Ok(update.set("/talk/problem", text));
            }
            backend.choose_accounts(ibans)?
        }
        _ => return Ok(update),
    };
    said(backend, request, talk, update, login.is_some())
}

fn said_of(text: &str) -> String {
    crate::lang::said(text)
}

/// Enter in the search leaves what was typed: the first bank it finds.
fn bank_code(typed: &str) -> String {
    let typed = typed.trim();
    let is_code = typed.len() == 8 && typed.bytes().all(|b| b.is_ascii_digit());
    match search_banks(typed, 1).into_iter().next() {
        Some(bank) if !is_code => bank.code,
        _ => typed.into(),
    }
}

/// Asks again and again whether the person has approved, until they have or
/// give up.
pub(super) fn wait(backend: &dyn Backend, request: &Request) -> Result<Update> {
    if request.at("/talk/open") != true || request.at("/talk/step") != "handy" {
        return Ok(Update::new());
    }
    let known = request.at("/talk/login") != "";
    let talk = backend.await_approval()?;
    said(backend, request, talk, Update::new(), known)
}

pub(super) fn leave(backend: &dyn Backend, _: &Request) -> Result<Update> {
    backend.leave_bank()?;
    let update = Update::new()
        .set("/talk/open", false)
        .set("/talk/step", "")
        .set("/form/bank/pin", "")
        .set("/form/bank/tan", "");
    bank::show(backend, update)
}

pub(super) fn set_daily(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id: LoginId = request.value("id")?;
    let logins = backend.bank_logins()?;
    let daily = logins.iter().any(|l| l.id == id && l.daily);
    backend.set_bank_daily(id, !daily)?;
    show(backend, Update::new())
}

/// The dialog after what the bank said. `known`: with an access there is.
fn said(
    backend: &dyn Backend,
    request: &Request,
    talk: BankTalk,
    update: Update,
    known: bool,
) -> Result<Update> {
    let page = match talk {
        BankTalk::Done(done) => {
            let update = bank::show(backend, update)?
                .set("/talk/open", false)
                .set("/talk/step", "");
            if done.new == 0 {
                return Ok(update.done(t("Abgerufen. Keine neuen Zahlungen.")));
            }
            return Ok(update
                .done(bank::summary(done.new, 0))
                .go(Go::to(Screen::Payments).with("/shown", "vorschlaege")));
        }
        BankTalk::Failed(problem) => {
            let text = failed(&problem);
            let update = bank::show(backend, update)?;
            let page = match (known, &problem) {
                (true, BankProblem::Pin) => pin_page(text),
                (false, _) => sign_in_page(text),
                (true, _) => Page {
                    step: "fehler",
                    title: t("Abruf nicht möglich"),
                    text,
                    go: match problem {
                        BankProblem::Declined | BankProblem::Expired | BankProblem::Approval => {
                            t("Neu anfordern")
                        }
                        BankProblem::Unreachable | BankProblem::Unreadable => {
                            t("Erneut versuchen")
                        }
                        _ => "",
                    },
                    ..Page::default()
                },
            };
            // The bank and the name were right, perhaps.
            let form = |name: &str| request.at(&format!("/form/bank/{name}")).clone();
            let update = match known {
                true => update,
                false => update
                    .set("/form/bank/code", form("code"))
                    .set("/form/bank/user", form("user")),
            };
            return Ok(page.on(update));
        }
        BankTalk::Device => Page {
            step: "geraet",
            title: t("Welches TAN-Gerät benutzen Sie?"),
            text: t("Die Bank möchte seinen Namen wissen. Er steht in Ihrem Online-Banking bei den TAN-Verfahren.").into(),
            go: t("Weiter"),
            ..Page::default()
        },
        BankTalk::Choose(accounts) => Page {
            step: "konten",
            title: t("Welche Konten möchten Sie sehen?"),
            text: t("Nehmen Sie nur Konten Ihres Betriebs auf, keine privaten.").into(),
            go: t("Konten hinzufügen"),
            accounts: accounts
                .iter()
                .map(|a| {
                    let name = a.name.as_deref().or(a.owner.as_deref());
                    let name = name.unwrap_or(t("Konto"));
                    json!({"id": a.iban, "name": name, "iban": iban(&a.iban), "chosen": false})
                })
                .collect(),
            ..Page::default()
        },
        BankTalk::Approve(challenge) => return Ok(approve(&challenge, request, update)),
    };
    Ok(page.on(update))
}

fn approve(challenge: &Challenge, request: &Request, update: Update) -> Update {
    let picture = |p: &Picture| {
        let bytes = eui_gpui::paint::natives::base64_encode(&p.bytes);
        format!("data:{};base64,{bytes}", p.mime)
    };
    match &challenge.proof {
        Proof::App { by_itself, .. } => {
            // Said once, not with every question.
            let update = match request.at("/talk/step") == "handy" {
                true => update,
                false => Page {
                    step: "handy",
                    title: t("Auf dem Handy freigeben"),
                    text: t("Öffnen Sie die App Ihrer Bank, prüfen Sie die Anfrage und geben Sie sie frei.").into(),
                    go: if *by_itself { "" } else { t("Ich habe freigegeben") },
                    ..Page::default()
                }
                .on(update),
            };
            match by_itself {
                true => update.then(WAIT),
                false => update,
            }
        }
        Proof::Tan { picture: image } => Page {
            step: "tan",
            title: t("TAN eingeben"),
            text: challenge.words.clone(),
            problem: match challenge.again {
                true => t("TAN nicht angenommen. Bitte eine neue eingeben.").into(),
                false => String::new(),
            },
            go: t("TAN senden"),
            picture: image.as_ref().map_or(String::new(), picture),
            ..Page::default()
        }
        .on(update),
    }
}

/// What Zahlungen says about accesses that wait.
pub(super) fn banner(backend: &dyn Backend) -> Result<Value> {
    let logins = backend.bank_logins()?;
    let waiting = logins.iter().find_map(|l| {
        let problem = l.problem.as_ref()?;
        (*problem != BankProblem::Unreachable).then_some((l, problem))
    });
    Ok(match waiting {
        Some((login, problem)) => json!({
            "id": login.id, "text": waits(problem), "action": offer(login).label,
        }),
        None => json!({"id": "", "text": "", "action": ""}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bank_is_found_by_what_was_typed() {
        assert_eq!(bank_code("10050000"), "10050000");
        assert_eq!(bank_code("Berliner Sparkasse"), "10050000");
        assert_eq!(bank_code("gibt es nicht"), "gibt es nicht");
    }
}
