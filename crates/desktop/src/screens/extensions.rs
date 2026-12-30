//! Einstellungen, tab „Erweiterungen“: the mailbox that invoices are fetched
//! from, and the account invoices are sent from. Both are off until the owner
//! adds them.

use chrono::{DateTime, Local, NaiveDate, Utc};
use serde_json::{Value, json};

use super::date;
use crate::backend::{
    Backend, Extension, Fetched, MAILBOX, MailAccount, Result, Settings, SmtpAccount, UserError,
};
use crate::lang::{said, t};
use crate::router::{Request, Tone, Update};
use crate::tr;

/// The mailbox; the till has a card of its own ([`super::till`]).
fn offered(backend: &dyn Backend) -> Result<Extension> {
    let mut all = backend.extensions()?.into_iter();
    all.find(|e| e.id == MAILBOX)
        .ok_or_else(|| UserError::new("Es gibt keine Erweiterungen."))
}

/// `heute um 14:05`, `am 28.01.2027 um 14:05`
pub(super) fn moment(at: DateTime<Utc>, today: NaiveDate) -> String {
    let at = at.with_timezone(&Local);
    let time = at.format("%H:%M");
    match at.date_naive() {
        day if day == today => tr!("heute um {}", time),
        day => tr!("am {} um {}", date(day), time),
    }
}

/// `3 neue Rechnungen`
pub(crate) fn summary(fetched: &Fetched) -> String {
    match fetched.new {
        0 => t("Keine neuen Rechnungen").into(),
        1 => t("1 neue Rechnung").into(),
        n => tr!("{} neue Rechnungen", n),
    }
}

/// What the tab shows.
fn view(e: &Extension) -> Value {
    let text = |t: &String| json!({"text": said(t)});
    let today = Local::now().date_naive();
    let account = e.account.as_ref();
    let last = e.last.as_ref();
    let stopped = last
        .and_then(|l| l.problem.as_ref())
        .is_some_and(|p| p.permanent);
    json!({
        "id": e.id,
        "name": said(&e.name),
        "description": said(&e.description),
        "access": e.access.iter().map(text).collect::<Vec<_>>(),
        "state": match (e.added, account) {
            (false, _) => "neu",
            (true, None) => "zugang",
            (true, Some(_)) => "bereit",
        },
        "username": account.map_or("", |a| &a.username),
        "place": account.map_or(String::new(), |a| tr!("{} · Ordner {}", a.server, a.folder)),
        "when": last.map_or(t("Noch nicht abgerufen").into(), |l| {
            tr!("Zuletzt abgerufen {}", moment(l.at, today))
        }),
        "result": last.filter(|l| l.problem.is_none() || l.new > 0).map_or(String::new(), summary),
        "problem": last.and_then(|l| l.problem.as_ref()).map_or(String::new(), |p| said(&p.text)),
        "original": last.and_then(|l| l.problem.as_ref()).map_or("", |p| &p.original),
        "remarks": last.map_or(Vec::new(), |l| l.remarks.iter().map(text).collect()),
        "rhythm": e.every_minutes.filter(|_| !stopped).map_or(String::new(), |m| {
            tr!("Solange easy-bizz offen ist, wird alle {} Minuten abgerufen.", m)
        }),
    })
}

fn form(e: &Extension) -> Value {
    let account = e.account.clone().unwrap_or(MailAccount {
        folder: "INBOX".into(),
        ..MailAccount::default()
    });
    json!({
        "server": account.server, "folder": account.folder,
        "username": account.username, "password": "",
    })
}

pub(super) fn show(backend: &dyn Backend, update: Update) -> Result<Update> {
    let e = offered(backend)?;
    Ok(show_smtp(backend, update)?
        .set("/extension", view(&e))
        .set("/form/mail", form(&e))
        .set("/editing", false)
        .set("/removing", false))
}

pub(super) fn add(backend: &dyn Backend, _: &Request) -> Result<Update> {
    backend.add_extension(&offered(backend)?.id)?;
    show(backend, Update::new())
}

pub(super) fn remove(backend: &dyn Backend, _: &Request) -> Result<Update> {
    let e = offered(backend)?;
    backend.remove_extension(&e.id)?;
    Ok(show(backend, Update::new())?.done(tr!("{} entfernt", said(&e.name))))
}

/// Back to the account as it is stored.
pub(super) fn discard(backend: &dyn Backend, _: &Request) -> Result<Update> {
    show(backend, Update::new())
}

/// Keeps the account and tries it at once.
pub(super) fn connect(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let typed = |name: &str| {
        let text = request.at(&format!("/form/mail/{name}")).as_str();
        text.unwrap_or("").to_string()
    };
    let account = MailAccount {
        server: typed("server"),
        folder: typed("folder"),
        username: typed("username"),
    };
    let id = offered(backend)?.id;
    backend
        .set_mail_account(&id, &account, &typed("password"))
        .map_err(|mut e| {
            for p in &mut e.fields {
                p.field = format!("mail.{}", p.field);
            }
            e
        })?;
    fetch(backend, request)
}

pub(super) fn fetch(backend: &dyn Backend, _: &Request) -> Result<Update> {
    let fetched = backend.fetch(&offered(backend)?.id)?;
    let update = show(backend, Update::new())?;
    Ok(match &fetched.problem {
        // The tab says what is wrong, next to what helps.
        Some(_) => update,
        None => update.say(Tone::Done, summary(&fetched), ""),
    })
}

/// The account invoices are sent from.
fn show_smtp(backend: &dyn Backend, update: Update) -> Result<Update> {
    let account = backend.smtp_account()?;
    let state = if account.is_some() { "bereit" } else { "neu" };
    let form = match account {
        Some(account) => account,
        None => suggested(&backend.settings()?),
    };
    Ok(update
        .set(
            "/smtp",
            json!({"state": state, "server": form.server, "username": form.username, "problem": "", "original": ""}),
        )
        .set(
            "/form/smtp",
            json!({"server": form.server, "username": form.username, "password": ""}),
        )
        .set("/smtp_editing", false)
        .set("/smtp_removing", false))
}

fn suggested(settings: &Settings) -> SmtpAccount {
    SmtpAccount {
        server: String::new(),
        username: settings.company.email.clone(),
    }
}

pub(super) fn smtp_discard(backend: &dyn Backend, _: &Request) -> Result<Update> {
    show_smtp(backend, Update::new())
}

/// Signs in once and keeps the account if that works. If not, the form says
/// why and stays as it is.
pub(super) fn smtp_connect(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let typed = |name: &str| {
        let text = request.at(&format!("/form/smtp/{name}")).as_str();
        text.unwrap_or("").to_string()
    };
    let account = SmtpAccount {
        server: typed("server"),
        username: typed("username"),
    };
    match backend.set_smtp_account(&account, &typed("password")) {
        Ok(()) => Ok(show_smtp(backend, Update::new())?.done(t("E-Mail-Versand eingerichtet"))),
        Err(mut e) if !e.fields.is_empty() => {
            for p in &mut e.fields {
                p.field = format!("smtp.{}", p.field);
            }
            Err(e)
        }
        Err(e) => Ok(Update::new()
            .set("/smtp/problem", said(&e.title))
            .set("/smtp/original", e.detail)),
    }
}

pub(super) fn smtp_remove(backend: &dyn Backend, _: &Request) -> Result<Update> {
    backend.remove_smtp_account()?;
    Ok(show_smtp(backend, Update::new())?.done(t("E-Mail-Versand entfernt")))
}
