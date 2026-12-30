//! Taking in statements of the bank account: from files or from a folder.
//! Einstellungen and Zahlungen both do it, so the dialog about a new account
//! is in both surfaces.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json, to_value};

use super::invoice::iban;
use super::{Screen, date, money, online};
use crate::backend::{Backend, BankAccount, Result, StatementImport, UserError};
use crate::lang::{said, t};
use crate::router::{Action, Go, Request, Tone, Update};
use crate::tr;

/// The event that takes statement files in, also when they are dropped.
pub const STATEMENTS: &str = "auszug-laden";
/// The event that reads the folder again; the shell offers it when there is
/// an account to ask about.
pub(crate) const READ_FOLDER: &str = "ordner-lesen";

/// An import that waits for an answer about an account.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Pending {
    files: Vec<PathBuf>,
    /// The folder, not files.
    folder: bool,
    /// It was only chosen now.
    chosen: bool,
    accept: Vec<String>,
    refuse: Vec<String>,
    /// So far.
    new: usize,
    problems: Vec<(String, String)>,
}

/// `Blumen Beispiel · 2051`
pub(super) fn label(account: &BankAccount) -> String {
    let owner = account.owner.as_deref().unwrap_or(t("Konto"));
    format!("{owner} · {}", last_digits(&account.iban))
}

/// The end of an account number is enough to tell one's own apart.
pub(super) fn last_digits(iban: &str) -> &str {
    let from = iban.len().saturating_sub(4);
    iban.get(from..).unwrap_or(iban)
}

/// What the settings show of the bank.
pub(super) fn show(backend: &dyn Backend, update: Update) -> Result<Update> {
    let accounts: Vec<Value> = backend.bank_accounts()?.iter().map(account).collect();
    let folder = backend.statement_folder()?;
    Ok(online::show(backend, update)?
        .set("/accounts", accounts)
        .set(
            "/statements",
            json!({
                "folder": folder.as_ref().map_or(String::new(), |f| f.display().to_string()),
                "gone": folder.is_some_and(|f| !f.is_dir()),
            }),
        )
        .set("/asking", false)
        .set("/leaving", false))
}

fn account(account: &BankAccount) -> Value {
    let balance = account.balance;
    json!({
        "id": account.iban,
        "name": account.owner.as_deref().unwrap_or(t("Konto")),
        "iban": iban(&account.iban),
        "balance": balance.map_or(String::new(), |(_, b)| money(b, &account.currency)),
        "day": balance.map_or(String::new(), |(day, _)| {
            tr!("Letzter Auszug vom {}", date(day))
        }),
    })
}

pub(super) fn load(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let pending = Pending {
        files: request.paths.clone(),
        ..Pending::default()
    };
    go_on(backend, request, pending)
}

/// The folder counts from now on, and what is in it is read at once.
pub(super) fn choose_folder(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(folder) = request.paths.first() else {
        return Err(UserError::new("Es wurde kein Ordner ausgewählt."));
    };
    backend.set_statement_folder(Some(folder))?;
    let pending = Pending {
        folder: true,
        chosen: true,
        ..Pending::default()
    };
    go_on(backend, request, pending)
}

pub(super) fn read_folder(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let pending = Pending {
        folder: true,
        ..Pending::default()
    };
    go_on(backend, request, pending)
}

pub(super) fn forget_folder(backend: &dyn Backend, _: &Request) -> Result<Update> {
    backend.set_statement_folder(None)?;
    Ok(show(backend, Update::new())?.done(t("Der Ordner wird nicht mehr gelesen.")))
}

fn asked(request: &Request) -> Result<(Pending, String)> {
    let pending = Pending::deserialize(request.at("/pending"));
    let iban = request.at("/newcomer/id").as_str().unwrap_or("");
    match pending {
        Ok(pending) if !iban.is_empty() => Ok((pending, iban.into())),
        _ => Err(UserError::new("Bitte den Kontoauszug noch einmal laden.")),
    }
}

pub(super) fn accept(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let (mut pending, iban) = asked(request)?;
    pending.accept.push(iban);
    go_on(backend, request, pending)
}

pub(super) fn refuse(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let (mut pending, iban) = asked(request)?;
    backend.decline_account(&iban)?;
    pending.refuse.push(iban);
    go_on(backend, request, pending)
}

/// Takes in what it can, and asks about the next account that is new.
fn go_on(backend: &dyn Backend, request: &Request, mut pending: Pending) -> Result<Update> {
    let mut done = if pending.folder {
        backend.read_statement_folder(&pending.accept)?
    } else {
        backend.import_statements(&pending.files, &pending.accept)?
    };
    // Files are read again after each answer.
    done.known = done.known.saturating_sub(pending.new);
    pending.new += done.new;
    if pending.folder {
        pending.problems.append(&mut done.problems);
    } else {
        pending.problems = std::mem::take(&mut done.problems);
    }
    let shown = match request.screen {
        Screen::Payments => super::payments::open(backend, request)?,
        _ => show(backend, Update::new())?,
    };
    let refused = |a: &BankAccount| pending.refuse.contains(&a.iban);
    if let Some(new) = done.accounts.iter().find(|a| !refused(a)) {
        let pending = to_value(&pending)
            .map_err(|_| UserError::new("Der Name dieser Datei lässt sich nicht verarbeiten."))?;
        return Ok(shown
            .set("/pending", pending)
            .set("/newcomer", account(new))
            .set("/asking", true));
    }
    let update = tell(request.screen, &pending, &done, shown)
        .set("/asking", false)
        .set("/pending", json!({}));
    // From the settings to what came of it.
    let go = request.screen != Screen::Payments && pending.new > 0;
    Ok(if go {
        update.go(Go::to(Screen::Payments).with("/shown", "vorschlaege"))
    } else {
        update
    })
}

fn tell(screen: Screen, pending: &Pending, done: &StatementImport, update: Update) -> Update {
    let counted = match (pending.new, done.known) {
        (0, 0) => String::new(),
        (0, _) => t("Keine neuen Zahlungen. Alle waren schon da.").into(),
        (new, known) => summary(new, if pending.folder { 0 } else { known }),
    };
    let reasons: Vec<String> = pending
        .problems
        .iter()
        .map(|(file, why)| format!("{file}: {}", said(why)))
        .collect();
    if !reasons.is_empty() {
        let title = match (counted.is_empty(), reasons.len()) {
            (false, _) => counted.clone(),
            (true, 1) => t("Der Kontoauszug konnte nicht gelesen werden.").into(),
            (true, _) => t("Die Kontoauszüge konnten nicht gelesen werden.").into(),
        };
        let tone = match counted.is_empty() {
            true => Tone::Error,
            false => Tone::Warning,
        };
        const MOST: usize = 4;
        let mut detail = reasons[..reasons.len().min(MOST)].join("\n");
        if reasons.len() > MOST {
            detail.push_str(&tr!("\nund {} weitere", reasons.len() - MOST));
        }
        let update = update.say(tone, title, detail);
        if pending.folder {
            return update;
        }
        return update.offer(Action {
            label: t("Andere Datei wählen"),
            screen,
            event: STATEMENTS,
            values: serde_json::Map::new(),
        });
    }
    if !counted.is_empty() {
        update.done(counted)
    } else if pending.chosen {
        let hint = t("Neue Auszüge in diesem Ordner liest easy-bizz von selbst.");
        update.say(Tone::Done, t("Ordner gespeichert"), hint)
    } else {
        update
    }
}

/// `12 neue Zahlungen. 8 waren schon da.`
pub(crate) fn summary(new: usize, known: usize) -> String {
    let new = match new {
        1 => t("1 neue Zahlung.").to_string(),
        n => tr!("{} neue Zahlungen.", n),
    };
    match known {
        0 => new,
        1 => format!("{new} {}", t("1 war schon da.")),
        n => format!("{new} {}", tr!("{} waren schon da.", n)),
    }
}

/// Names the account before it goes.
pub(super) fn ask_to_remove(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let wanted = request.text("id");
    let accounts = backend.bank_accounts()?;
    let found = accounts.iter().find(|a| a.iban == wanted);
    let found = found.ok_or_else(|| UserError::new("Dieses Konto gibt es nicht mehr."))?;
    Ok(Update::new()
        .set("/leaver", account(found))
        .set("/leaving", true))
}

pub(super) fn remove(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.remove_account(request.at("/leaver/id").as_str().unwrap_or(""))?;
    Ok(show(backend, Update::new())?.done(t("Konto entfernt")))
}
