//! The till: its card in the settings, taking in its exports, and its part
//! of a month in Buchhaltung.

use std::collections::BTreeMap;

use chrono::{Datelike, Days, Local, NaiveDate};
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use super::{Screen, bookkeeping, date, money};
use crate::backend::{
    Ask, Backend, ClosingRow, ClosingState, Extension, Fetched, Period, Result, TILL, UserError,
};
use crate::lang::{said, t};
use crate::router::{Action, Go, Request, Tone, Update};
use crate::tr;

/// The event that takes exports in.
pub(crate) const EXPORTS: &str = "kasse-laden";

/// `Kasse 1`, but `KASSE-02` as it is.
pub(super) fn register(id: &str) -> String {
    match id.to_lowercase().starts_with("kasse") {
        true => id.into(),
        false => tr!("Kasse {}", id),
    }
}

// ---- the settings ------------------------------------------------------------

fn extension(backend: &dyn Backend) -> Result<Extension> {
    let mut all = backend.extensions()?.into_iter();
    all.find(|e| e.id == TILL)
        .ok_or_else(|| UserError::new("Es gibt keine Erweiterungen."))
}

/// What the card shows.
pub(super) fn show(backend: &dyn Backend, update: Update) -> Result<Update> {
    let e = extension(backend)?;
    // Newest first, so the first of each is its last.
    let mut registers: BTreeMap<String, String> = BTreeMap::new();
    for c in backend.closings(None)? {
        let last = || {
            tr!(
                "Letzter Tagesabschluss am {} · Nr. {}",
                date(c.date),
                c.number
            )
        };
        registers.entry(c.register.clone()).or_insert_with(last);
    }
    let registers = registers.iter().map(|(id, last)| {
        let name = register(id);
        json!({"id": id, "name": name, "last": last})
    });
    let last = e.last.as_ref();
    let gone = e.folder.as_ref().is_some_and(|f| !f.is_dir());
    let mut remarks = last.map_or(Vec::new(), |l| remarks(l, 3));
    // Only that the folder is gone is said by the folder itself.
    if let Some(problem) = last.and_then(|l| l.problem.as_ref()).filter(|_| !gone) {
        remarks.insert(0, said(&problem.text));
    }
    Ok(update.set(
        "/till",
        json!({
            "registers": registers.collect::<Vec<_>>(),
            "folder": e.folder.as_ref().map_or(String::new(), |f| f.display().to_string()),
            "gone": gone,
            "from": e.from.map_or(String::new(), |d| d.to_string()),
            "remarks": remarks.join("\n"),
        }),
    ))
}

/// From this folder on, beginning with this month: what lies further back is
/// mostly with the tax adviser already. The owner can change the day.
pub(super) fn choose_folder(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(folder) = request.paths.first() else {
        return Err(UserError::new("Es wurde kein Ordner ausgewählt."));
    };
    let today = Local::now().date_naive();
    let from = extension(backend)?.from.or(today.with_day(1));
    backend.set_till_folder(Some(folder), from)?;
    fetch(backend, true)
}

/// Another first day: the folder is read again.
pub(super) fn choose_day(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let day = request.at("/till/from").as_str().unwrap_or("");
    let e = extension(backend)?;
    let from: Option<NaiveDate> = day.parse().ok();
    let Some(folder) = e.folder.filter(|_| from != e.from) else {
        return Ok(Update::new());
    };
    backend.set_till_folder(Some(&folder), from)?;
    fetch(backend, false)
}

pub(super) fn forget_folder(backend: &dyn Backend, _: &Request) -> Result<Update> {
    backend.set_till_folder(None, None)?;
    Ok(show(backend, Update::new())?.done(t("Der Ordner wird nicht mehr gelesen.")))
}

fn fetch(backend: &dyn Backend, chosen: bool) -> Result<Update> {
    let mut fetched = backend.fetch(TILL)?;
    // The same files are there every time.
    fetched.known = 0;
    let update = show(backend, Update::new())?;
    if fetched.new > 0 {
        return taken(backend, &fetched, update);
    }
    Ok(match (&fetched.problem, chosen) {
        // The card says it.
        (Some(_), _) | (None, false) => update,
        (None, true) => {
            let hint = t("Neue Kassenexporte in diesem Ordner liest easy-bizz von selbst.");
            update.say(Tone::Done, t("Ordner gespeichert"), hint)
        }
    })
}

// ---- taking in exports ---------------------------------------------------------

pub(super) fn load(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let read = backend.read_closings(&request.paths)?;
    let update = match request.screen {
        Screen::Settings => show(backend, Update::new())?,
        _ => Update::new(),
    };
    if read.new > 0 {
        return taken(backend, &read, update);
    }
    if let Some(problem) = &read.problem {
        return Ok(update.say(Tone::Error, said(&problem.text), problem.original.clone()));
    }
    if read.known > 0 && read.remarks.is_empty() {
        return Ok(update.done(t("Keine neuen Tagesabschlüsse. Alle waren schon da.")));
    }
    let title = match (read.known, request.paths.len()) {
        (0, 1) => t("Der Kassenexport konnte nicht gelesen werden."),
        (0, _) => t("Die Kassenexporte konnten nicht gelesen werden."),
        _ => t("Keine neuen Tagesabschlüsse."),
    };
    let detail = match remarks(&read, 4) {
        none if none.is_empty() => t("Darin sind keine Tagesabschlüsse.").into(),
        some => some.join("\n"),
    };
    Ok(update.say(Tone::Error, title, detail).offer(Action {
        label: t("Andere Datei wählen"),
        screen: Screen::Settings,
        event: EXPORTS,
        values: Map::new(),
    }))
}

/// What was left out, as the owner reads it.
fn remarks(fetched: &Fetched, most: usize) -> Vec<String> {
    let mut all: Vec<String> = fetched.remarks.iter().take(most).map(|r| said(r)).collect();
    if fetched.remarks.len() > most {
        all.push(tr!("und {} weitere", fetched.remarks.len() - most));
    }
    all
}

/// `25 neue Tagesabschlüsse. 2 waren schon da.`
pub(crate) fn summary(new: usize, known: usize) -> String {
    let new = match new {
        0 => return t("Keine neuen Tagesabschlüsse.").into(),
        1 => t("1 neuer Tagesabschluss.").to_string(),
        n => tr!("{} neue Tagesabschlüsse.", n),
    };
    match known {
        0 => new,
        1 => format!("{new} {}", t("1 war schon da.")),
        n => format!("{new} {}", tr!("{} waren schon da.", n)),
    }
}

/// On to the first month with a question, or to the newest one.
fn taken(backend: &dyn Backend, fetched: &Fetched, update: Update) -> Result<Update> {
    let all = backend.closings(None)?;
    let waiting = all.iter().filter(|c| c.state == ClosingState::Waiting);
    let first = waiting.clone().map(|c| c.date).min();
    let mut detail = match waiting.count() {
        0 => Vec::new(),
        1 => vec![t("Einen müssen Sie noch prüfen.").to_string()],
        n => vec![tr!("{} müssen Sie noch prüfen.", n)],
    };
    detail.extend(remarks(fetched, 3));
    let tone = match fetched.remarks.is_empty() {
        true => Tone::Done,
        false => Tone::Warning,
    };
    let update = update.say(tone, summary(fetched.new, fetched.known), detail.join("\n"));
    let Some(day) = first.or(all.first().map(|c| c.date)) else {
        return Ok(update);
    };
    let shown = if first.is_some() { "offen" } else { "alle" };
    Ok(update.go(Go::to(Screen::Bookkeeping)
        .with("/month", bookkeeping::id(Period::of(day)))
        .with("/till_open", true)
        .with("/till_shown", shown)))
}

// ---- a month in Buchhaltung ------------------------------------------------------

/// Days without a closing, or numbers that are missing.
struct Gap {
    /// The closing after it.
    before: usize,
    days: Option<(NaiveDate, NaiveDate)>,
    text: String,
}

fn numbers(after: u64, next: u64) -> String {
    match next - after {
        2 => tr!("Abschluss Nr. {} fehlt", after + 1),
        _ => tr!("Abschlüsse Nr. {} bis {} fehlen", after + 1, next - 1),
    }
}

/// The gaps of a month, for `rows` with the newest first.
fn gaps(backend: &dyn Backend, rows: &[ClosingRow]) -> Result<Vec<Gap>> {
    let missing = backend.closing_gaps()?;
    let mut found = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let before = rows[i + 1..].iter().find(|r| r.register == row.register);
        let days = before.and_then(|b| {
            let first = b.date.checked_add_days(Days::new(1))?;
            let last = row.date.checked_sub_days(Days::new(1))?;
            (first <= last).then_some((first, last))
        });
        let number = missing.iter().find(|g| {
            g.register == row.register && row.number.parse() == Ok(g.next) && g.next > g.after + 1
        });
        let text = match (number, days) {
            (Some(gap), _) => numbers(gap.after, gap.next),
            (None, Some(_)) => t("Kein Tagesabschluss").into(),
            (None, None) => continue,
        };
        found.push(Gap {
            before: i,
            days,
            text,
        });
    }
    Ok(found)
}

/// What a closing waits for, or that it does not.
fn state(c: &ClosingRow) -> String {
    match c.state {
        ClosingState::Waiting => match c.questions.first().map(|q| (&q.ask, q)) {
            Some((Ask::Difference, q)) => tr!("{} Unterschied", money(q.amount.abs(), "EUR")),
            Some((Ask::Case(_), q)) => tr!("{} prüfen", said(&q.label)),
            _ => t("Konto fehlt").into(),
        },
        ClosingState::Booked => t("Gebucht").into(),
        ClosingState::Locked => t("Abgeschlossen").into(),
        ClosingState::SetAside => t("Beiseitegelegt").into(),
        ClosingState::Empty => t("Kein Umsatz").into(),
    }
}

fn short(day: NaiveDate) -> String {
    day.format("%d.%m.").to_string()
}

fn list(backend: &dyn Backend, all: &[ClosingRow], waiting_only: bool) -> Result<Vec<Value>> {
    let gaps = match waiting_only {
        true => Vec::new(),
        false => gaps(backend, all)?,
    };
    let several = all.iter().any(|c| c.register != all[0].register);
    let mut rows = Vec::new();
    for (i, c) in all.iter().enumerate() {
        let waits = c.state == ClosingState::Waiting;
        if waiting_only && !waits {
            continue;
        }
        rows.push(json!({
            "id": c.id,
            "day": short(c.date),
            "register": register(&c.register),
            "number": tr!("Nr. {}", c.number),
            "state": state(c),
            "waits": waits,
            "total": money(c.takings, "EUR"),
            "gap": "",
        }));
        for gap in gaps.iter().filter(|g| g.before == i) {
            let days = match gap.days {
                Some((first, last)) if first == last => short(first),
                Some((first, last)) => format!("{} – {}", short(first), short(last)),
                None => String::new(),
            };
            let text = match several {
                true => format!("{} · {}", register(&c.register), gap.text),
                false => gap.text.clone(),
            };
            rows.push(json!({
                "id": format!("gap-{}", c.id), "day": days, "gap": text,
                "register": "", "number": "", "state": "", "waits": false, "total": "",
            }));
        }
    }
    Ok(rows)
}

/// The till's part of a month.
pub(super) struct Part {
    pub closings: Vec<ClosingRow>,
    pub waiting: usize,
}

pub(super) fn of_month(backend: &dyn Backend, month: Period) -> Result<Part> {
    let closings = backend.closings(Some(month))?;
    let waits = |c: &&ClosingRow| c.state == ClosingState::Waiting;
    let waiting = closings.iter().filter(waits).count();
    Ok(Part { closings, waiting })
}

/// `open` shows the days, `shown` is `alle` or `offen`.
pub(super) fn show_month(
    backend: &dyn Backend,
    part: &Part,
    open: bool,
    shown: &str,
    update: Update,
) -> Result<Update> {
    let Part { closings, waiting } = part;
    let shown = if *waiting == 0 { "alle" } else { shown };
    let total: Decimal = closings.iter().map(|c| c.takings).sum();
    let rows = match open {
        true => list(backend, closings, shown == "offen")?,
        false => Vec::new(),
    };
    Ok(update
        .set("/till_open", open)
        .set("/till_shown", shown)
        .set("/closings", rows)
        .set(
            "/till",
            json!({
                "count": closings.len(),
                "waiting": waiting,
                "days": match closings.len() {
                    1 => t("1 Tagesabschluss").into(),
                    n => tr!("{} Tagesabschlüsse", n),
                },
                "total": money(total, "EUR"),
                "to_check": tr!("{} zu klären", waiting),
            }),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_name_their_numbers() {
        assert_eq!(numbers(420, 422), "Abschluss Nr. 421 fehlt");
        assert_eq!(numbers(420, 425), "Abschlüsse Nr. 421 bis 424 fehlen");
    }

    #[test]
    fn a_register_is_called_kasse_once() {
        assert_eq!(register("1"), "Kasse 1");
        assert_eq!(register("KASSE-02"), "KASSE-02");
    }
}
