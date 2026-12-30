//! One daily closing: what the till says, and what only the owner knows.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, to_value};

use super::{Screen, date, money, till};
use crate::backend::{
    Ask, Backend, ClosingRow, ClosingState, InvoiceId, Movement, Question, Result, UserError,
};
use crate::lang::{said, t};
use crate::router::{Go, OPEN, Request, Route, Update};
use crate::tr;

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new("zurueck", back),
    Route::new("buchen", book),
    Route::new("ablegen", set_aside),
    Route::new("zuruecknehmen", take_back),
    Route::new("aufnehmen", take_up),
];

/// Where a screen goes to show it.
pub(super) fn at(id: InvoiceId) -> Go {
    Go::to(Screen::Closing).with("/id", id.to_string())
}

/// The answers as they are given.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Form {
    questions: Vec<Asked>,
    remember: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Asked {
    ask: Option<Ask>,
    title: String,
    hint: String,
    /// `0` and `1` are the usual answers, `x` another account.
    way: String,
    first: String,
    second: String,
    /// The accounts behind `0` and `1`.
    usual: Vec<u32>,
    account: String,
    problems: Value,
}

fn wanted(request: &Request) -> Result<InvoiceId> {
    let id = request.at("/id").as_str().unwrap_or("");
    id.parse()
        .map_err(|_| UserError::new("Diesen Tagesabschluss gibt es nicht."))
}

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let c = backend.closing(wanted(request)?)?;
    let row =
        |label: String, amount: Decimal| json!({"label": label, "amount": money(amount, "EUR")});
    let sales = c.by_rate.iter().map(|s| row(said(&s.label), s.gross));
    let others = c.others.iter().map(|o| row(said(&o.label), o.amount));
    let payments = c.payments.iter().map(|p| row(paid(p), p.amount));
    let moved: Decimal = c.others.iter().map(|o| o.amount).sum();
    let paid: Decimal = c.payments.iter().map(|p| p.amount).sum();
    let (word, text) = state(&c);
    let accounts: Vec<Value> = match c.state {
        ClosingState::Waiting => backend
            .closing_accounts()?
            .iter()
            .map(|a| json!({"value": a.number.to_string(), "label": format!("{} {}", a.number, a.name)}))
            .collect(),
        _ => Vec::new(),
    };
    // What the money was for can be another thing tomorrow.
    let same_again = |q: &Question| matches!(q.ask, Ask::Payment(_) | Ask::Sales(_));
    let form = Form {
        questions: c.questions.iter().map(|q| asked(q, &c)).collect(),
        remember: !c.questions.is_empty() && c.questions.iter().all(same_again),
    };
    let only_difference = c.questions.iter().all(|q| q.ask == Ask::Difference);
    Ok(Update::new()
        .set("/id", c.id.to_string())
        .set("/accounts", accounts)
        .set("/form", to_value(form).expect("plain values"))
        .set("/refused", "")
        .set(
            "/closing",
            json!({
                "title": tr!("Tagesabschluss {}", c.number),
                "line": format!("{} · {}", date(c.date), till::register(&c.register)),
                "sales": sales.collect::<Vec<_>>(),
                "takings": money(c.takings, "EUR"),
                "others": others.collect::<Vec<_>>(),
                "together": money(c.takings + moved, "EUR"),
                "payments": payments.collect::<Vec<_>>(),
                "paid": money(paid, "EUR"),
                "state": match c.state {
                    ClosingState::Waiting => "offen",
                    ClosingState::Booked | ClosingState::Locked => "gebucht",
                    ClosingState::SetAside => "beiseite",
                    ClosingState::Empty => "leer",
                },
                "word": word,
                "text": text,
                "can_remember": !only_difference,
            }),
        )
        .set("/state", "da"))
}

/// What the till calls a payment says more than its kind.
fn paid(p: &Movement) -> String {
    let name = p.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    said(name.unwrap_or(&p.label))
}

fn state(c: &ClosingRow) -> (&'static str, String) {
    match c.state {
        ClosingState::Waiting => (
            "",
            c.booked_on.map_or(String::new(), |day| {
                tr!(
                    "Der Monat ist schon abgeschlossen. Gebucht wird am {}.",
                    date(day)
                )
            }),
        ),
        ClosingState::Booked => (t("Gebucht"), String::new()),
        ClosingState::Locked => (
            t("Gebucht"),
            t("Der Monat ist abgeschlossen. Eine Rücknahme wird im nächsten offenen Monat gebucht.")
                .into(),
        ),
        ClosingState::SetAside => (t("Beiseitegelegt, wird nicht gebucht"), String::new()),
        ClosingState::Empty => (
            t("Nichts zu buchen"),
            t("An diesem Tag gab es keinen Umsatz und keine Zahlungen.").into(),
        ),
    }
}

fn asked(q: &Question, c: &ClosingRow) -> Asked {
    let amount = money(q.amount.abs(), "EUR");
    let (title, hint) = match &q.ask {
        Ask::Difference => (
            match q.amount.is_sign_negative() {
                false => tr!("{} fehlen bei den Zahlungen", amount),
                true => tr!("{} zu viel bei den Zahlungen", amount),
            },
            t("Prüfen Sie den Kassenbericht. Stimmt er, wählen Sie ein Konto für den Unterschied."),
        ),
        Ask::Payment(_) => {
            let mut of = c.payments.iter().filter(|p| p.label == q.label);
            let name = match (of.next(), of.next()) {
                (Some(one), None) => paid(one),
                _ => said(&q.label),
            };
            (tr!("Wohin wird „{}“ gebucht?", name), "")
        }
        Ask::Case(kind) if kind == "Auszahlung" => (tr!("Wofür wurden {} entnommen?", amount), ""),
        Ask::Case(kind) if kind == "Einzahlung" => {
            (tr!("Woher kommen {} in der Kasse?", amount), "")
        }
        Ask::Case(_) | Ask::Sales(_) => {
            let label = said(&q.label);
            (tr!("Wohin gehört „{}“ über {}?", label, amount), "")
        }
    };
    let usual = |i: usize| q.usual.get(i).map_or(String::new(), |(l, _)| said(l));
    let known = q.usual.iter().position(|(_, n)| Some(*n) == q.suggested);
    Asked {
        ask: Some(q.ask.clone()),
        title,
        hint: hint.into(),
        way: match (known, q.suggested) {
            (Some(i), _) => i.to_string(),
            (None, Some(_)) => "x".into(),
            (None, None) => String::new(),
        },
        first: usual(0),
        second: usual(1),
        usual: q.usual.iter().map(|(_, n)| *n).collect(),
        account: q.suggested.map_or(String::new(), |n| n.to_string()),
        problems: json!({}),
    }
}

impl Asked {
    /// What was typed into the search and left with Enter is no number.
    fn answer(&self) -> Option<u32> {
        match self.way.parse::<usize>() {
            Ok(i) if !self.usual.is_empty() => self.usual.get(i).copied(),
            _ => self.account.trim().parse().ok(),
        }
    }
}

fn book(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id = wanted(request)?;
    let form: Form = request.form()?;
    let mut answers = Vec::new();
    let mut update = Update::new().set("/refused", "");
    let mut missing = false;
    for (i, asked) in form.questions.iter().enumerate() {
        let text = match (asked.answer(), &asked.ask) {
            (Some(account), Some(ask)) => {
                answers.push((ask.clone(), account));
                ""
            }
            _ => {
                missing = true;
                t("Bitte ein Konto wählen.")
            }
        };
        update = update.set(format!("/form/questions/{i}/problems/account"), text);
    }
    if missing {
        return Ok(update);
    }
    // Said next to the question, where the person is looking.
    let booked = match backend.confirm_closing(id, &answers, form.remember) {
        Ok(booked) => booked,
        Err(e) if !e.fields.is_empty() => {
            for problem in &e.fields {
                let i = problem.field.rsplit('.').next().unwrap_or("0");
                let path = format!("/form/questions/{i}/problems/account");
                update = update.set(path, said(&problem.message));
            }
            return Ok(update);
        }
        Err(e) => {
            let text = format!("{}\n{}", said(&e.title), said(&e.detail));
            return Ok(update.set("/refused", text.trim()));
        }
    };
    Ok(update
        .done(match booked {
            1 => t("Tagesabschluss gebucht").into(),
            n => tr!("{} Tagesabschlüsse gebucht", n),
        })
        .go(Go::to(Screen::Bookkeeping)))
}

fn back(_: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(Update::new().go(Go::to(Screen::Bookkeeping)))
}

fn set_aside(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.set_closing_aside(wanted(request)?)?;
    let text = t("Beiseitegelegt, wird nicht gebucht");
    Ok(back(backend, request)?.done(text))
}

fn take_up(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.take_back(&[wanted(request)?])?;
    open(backend, request)
}

fn take_back(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.reopen_closing(wanted(request)?)?;
    Ok(open(backend, request)?.done(t("Buchung zurückgenommen")))
}
