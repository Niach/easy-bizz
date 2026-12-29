//! One invoice: who, what, how much, until when, and whether it is in order.

use chrono::{Local, NaiveDate};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::extensions::moment;
use super::{Screen, date, money, number, percent, unit, unit_price};
use crate::backend::view::{Content, PartyView};
use crate::backend::{
    Backend, CheckResult, Direction, FindingLevel, InvoiceDetail, InvoiceId, InvoiceKind,
    InvoiceRow, Letter, Result, Status, UserError, Verdict,
};
use crate::router::{Ask, Go, OPEN, Request, Route, Tone, Update, problems};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new("zurueck", back),
    Route::new("oeffnen", show_original),
    Route::asking("speichern", Ask::Save, save_copy),
    Route::new("senden", write_letter),
    Route::new("absenden", send),
    Route::new("bezahlt", ask_paid),
    Route::new("bezahlt-am", set_paid),
    Route::new("unbezahlt", set_unpaid),
    Route::new("stornieren", cancel),
    Route::new("gegenstueck", counterpart),
    Route::new("buchen", book),
    Route::new("ablegen", set_aside),
];

/// The way to an invoice, and back to the screen it came from.
pub(super) fn at(id: &str, from: Screen) -> Go {
    Go::to(Screen::Invoice)
        .with("/id", id)
        .with("/back", from.id())
        .with("/state", "")
}

fn id(request: &Request) -> Result<InvoiceId> {
    let id = request.at("/id").as_str().unwrap_or("");
    id.parse()
        .map_err(|_| UserError::new("Die Rechnung wurde nicht gefunden."))
}

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let detail = backend.invoice(id(request)?)?;
    let row = &detail.row;
    let related = row.cancelled_by.or(row.cancels);
    let related = match related {
        Some(id) => backend.invoice(id)?.row.number.unwrap_or_default(),
        None => String::new(),
    };
    Ok(Update::new()
        .set("/invoice", shown(&detail, &related))
        .set("/sent", sent(backend, row.id)?)
        .set("/state", "da"))
}

/// `Gesendet am 28.01.2027 um 14:05 an laden@example.org`
fn sent(backend: &dyn Backend, id: InvoiceId) -> Result<String> {
    let today = Local::now().date_naive();
    Ok(backend.last_sent(id)?.map_or(String::new(), |s| {
        format!("Gesendet {} an {}", moment(s.at, today), s.to)
    }))
}

fn kind(row: &InvoiceRow) -> &'static str {
    match row.kind {
        _ if row.cancels.is_some() => "Stornorechnung",
        InvoiceKind::Invoice => "Rechnung",
        InvoiceKind::CreditNote => "Gutschrift",
    }
}

/// Everything the surface shows, as text.
fn shown(detail: &InvoiceDetail, related: &str) -> Value {
    let row = &detail.row;
    let currency = row.currency.as_deref().unwrap_or("EUR");
    let content = detail.content.as_ref();
    let cancelled = row.cancelled_by.is_some();
    let mut line = vec![kind(row).to_string()];
    line.extend(row.number.clone());
    line.push(match row.direction {
        _ if cancelled => row.date.map(date).unwrap_or_default(),
        Direction::Incoming => "erhalten".into(),
        Direction::Outgoing => "gestellt".into(),
    });
    if row.overdue(Local::now().date_naive()) {
        line.push("überfällig".into());
    }
    let mut facts = Vec::new();
    let mut fact = |label: &str, value: Option<String>, strong: bool| {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            facts.push(json!({"label": label, "value": value, "strong": strong}));
        }
    };
    let gross = row.gross.map(|g| money(g, currency));
    match content.filter(|c| !cancelled && row.gross.is_some_and(|g| g != c.amount_due)) {
        // Only one amount may look like the one to pay.
        Some(c) => {
            fact(to_pay(row), Some(money(c.amount_due, currency)), true);
            fact("Rechnungsbetrag", gross, false);
        }
        None if cancelled => fact("Ursprünglicher Betrag", gross, true),
        None => fact("Betrag", gross, true),
    }
    fact("Bezahlt am", row.paid.map(date), true);
    // Nothing is due any more, and the date is in the line above.
    if !cancelled {
        fact("Fällig am", row.due_date.map(date), row.paid.is_none());
        fact("Rechnungsdatum", row.date.map(date), false);
    }
    if let Some(c) = content {
        fact("Lieferdatum", c.delivery_date.map(date), false);
        fact("Leistungszeitraum", c.period.and_then(period), false);
        fact("Bestellnummer", c.order_reference.clone(), false);
    }
    let (to_cancel, relation) = match (row.cancelled_by, row.cancels) {
        (Some(_), _) => (
            false,
            format!("Stornorechnung {related} hebt diese Rechnung auf."),
        ),
        (_, Some(_)) => (false, format!("Storniert die Rechnung {related}")),
        _ => (
            row.direction == Direction::Outgoing && row.kind == InvoiceKind::Invoice,
            String::new(),
        ),
    };
    // Not an e-invoice: the check says that already, so say what to do.
    let plain = content.is_none() && row.gross.is_none();
    let reasons: Vec<Value> = if row.status == Status::SetAside {
        vec![json!({"text": "Beiseitegelegt. Die Rechnung wird nicht gebucht."})]
    } else if plain && row.duplicate_of.is_none() {
        vec![json!({"text": "Bitte tragen Sie die Rechnungsdaten von Hand ein."})]
    } else {
        // Of a copy, only that it is one.
        let most = if row.duplicate_of.is_some() {
            1
        } else {
            usize::MAX
        };
        detail
            .reasons
            .iter()
            .take(most)
            // Individual rule findings are already listed beside the action.
            .filter(|r| {
                detail.check.verdict != Verdict::RuleErrors
                    || detail.check.rule_findings.is_empty()
                    || !is_rule_summary(&r.text)
            })
            .map(|r| json!({"text": super::bookkeeping::review_text(super::invoices::name(row), &r.text)}))
            .collect()
    };
    json!({
        "title": super::invoices::name(row),
        "line": line.join(" · "),
        "issued": row.direction == Direction::Outgoing,
        "to_cancel": to_cancel,
        "cancelled": cancelled,
        "cancels": row.cancels.is_some(),
        "unpaid": row.open,
        "paid": row.paid.is_some(),
        "relation": relation,
        "file": detail.file.name,
        "facts": facts,
        "check": check(&detail.check),
        "manual": plain,
        "open": matches!(row.status, Status::Review | Status::SetAside),
        "copy": row.status == Status::Review && row.duplicate_of.is_some(),
        "aside": row.status == Status::SetAside,
        "reasons": reasons,
        "content": content.is_some(),
        "parties": content.map(parties),
        "lines": content.map(|c| lines(c, currency)),
        "sums": content.map(|c| sums(c, row, currency)),
        "payment": content.map(|c| payment(c, row.cancels.is_none(), currency)),
        "notes": content.map(|c| c.notes.iter().map(|n| json!({"text": n})).collect::<Vec<_>>()),
    })
}

fn to_pay(row: &InvoiceRow) -> &'static str {
    if row.paid.is_some() || row.cancelled_by.is_some() {
        "Zu zahlen"
    } else {
        "Noch zu zahlen"
    }
}

/// `01.11.2026 bis 30.11.2026`, or the half that is given.
fn period((from, to): (Option<NaiveDate>, Option<NaiveDate>)) -> Option<String> {
    Some(match (from, to) {
        (Some(from), Some(to)) if from == to => date(from),
        (Some(from), Some(to)) => format!("{} bis {}", date(from), date(to)),
        (Some(from), None) => format!("ab {}", date(from)),
        (None, Some(to)) => format!("bis {}", date(to)),
        (None, None) => return None,
    })
}

fn is_rule_summary(text: &str) -> bool {
    text == "Eine Angabe in der Rechnung verstößt gegen die Regeln."
        || text
            .strip_suffix(" Angaben in der Rechnung verstoßen gegen die Regeln.")
            .is_some_and(|count| count.parse::<usize>().is_ok())
}

/// The check in plain words. Two things must never look alike: a file that
/// is no e-invoice, and an e-invoice with something to look at.
fn check(check: &CheckResult) -> Value {
    let findings: Vec<Value> = check
        .rule_findings
        .iter()
        .filter(|f| f.level != FindingLevel::Info)
        .map(|f| {
            let rule = f.rule_id.clone().unwrap_or_default();
            let place = f.position.map(|p| format!("Position {p}"));
            let small: Vec<String> = place.into_iter().chain([rule]).collect();
            json!({"text": f.text, "small": small.join(" · ").trim_end_matches(" · ")})
        })
        .collect();
    let format = check.format.clone().unwrap_or_default();
    let (kind, title, text, items) = match check.verdict {
        Verdict::NotEInvoice if matches!(check.format_errors.as_slice(), [p] if p.original == "no embedded invoice XML") =>
            ("keine", "PDF ohne E-Rechnung", String::new(), Vec::new()),
        Verdict::NotEInvoice => (
            "keine",
            "Keine E-Rechnung",
            String::new(),
            check
                .format_errors
                .iter()
                .map(|p| json!({"text": p.text, "small": p.line.map_or(String::new(), |l| format!("Zeile {l}"))}))
                .collect(),
        ),
        Verdict::Ok if findings.is_empty() => ("gut", "Gültige E-Rechnung", format, Vec::new()),
        Verdict::Ok | Verdict::RuleErrors => {
            ("hinweise", "Gültig mit Hinweisen", format, findings)
        }
        Verdict::RulesNotChecked => (
            "offen",
            "E-Rechnung, Inhalt nicht geprüft",
            check.summary.clone(),
            findings,
        ),
    };
    json!({"kind": kind, "title": title, "text": text, "items": items})
}

fn parties(content: &Content) -> Value {
    let party = |role: &str, p: &PartyView| {
        let mut lines = p.address.clone();
        lines.extend(p.country.clone().filter(|c| c != "DE"));
        lines.extend(p.vat_id.as_ref().map(|v| format!("USt-IdNr. {v}")));
        if p.vat_id.is_none() {
            lines.extend(p.tax_number.as_ref().map(|t| format!("Steuernr. {t}")));
        }
        lines.extend(p.email.clone());
        json!({"role": role, "name": p.name, "lines": lines.join("\n")})
    };
    json!([party("Von", &content.seller), party("An", &content.buyer)])
}

fn lines(content: &Content, currency: &str) -> Vec<Value> {
    content
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let per = l
                .price_base
                .map_or(String::new(), |b| format!(" je {}", number(b)));
            json!({
                "id": i.to_string(),
                "depth": l.depth,
                "parent": content.lines.get(i + 1).is_some_and(|next| next.depth > l.depth),
                "name": l.name,
                "more": l.description.clone().filter(|d| *d != l.name),
                "quantity": l.quantity.map(|q| format!("{} {}", number(q), unit(&l.unit))),
                "price": l.price.map(|p| format!("{}{per}", unit_price(p, currency))),
                "vat": l.vat_rate.map(percent),
                "net": l.net.map(|n| money(n, currency)),
            })
        })
        .collect()
}

fn sums(content: &Content, row: &InvoiceRow, currency: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut sum = |label: String, value: Decimal, strong: bool| {
        out.push(json!({"label": label, "value": money(value, currency), "strong": strong}));
    };
    for a in &content.adjustments {
        let word = if a.amount.is_sign_negative() {
            "Nachlass"
        } else {
            "Zuschlag"
        };
        sum(a.reason.clone().unwrap_or(word.into()), a.amount, false);
    }
    if let Some(net) = row.net {
        sum("Netto".into(), net, false);
    }
    for v in &content.vat {
        let label = match (&v.exemption, v.rate) {
            (Some(reason), _) => reason.clone(),
            (None, rate) => format!("Umsatzsteuer {}", percent(rate.unwrap_or_default())),
        };
        sum(label, v.vat, false);
    }
    if let Some(gross) = row.gross {
        sum("Gesamt".into(), gross, gross == content.amount_due);
    }
    if let Some(paid) = content.prepaid.filter(|p| !p.is_zero()) {
        sum("Bereits bezahlt".into(), -paid, false);
    }
    for p in &content.third_party {
        let label = match &p.reason {
            Some(reason) => format!("Für Dritte: {reason}"),
            None => "Für Dritte".into(),
        };
        sum(label, p.amount, false);
    }
    if let Some(rounding) = content.rounding.filter(|r| !r.is_zero()) {
        sum("Rundung".into(), rounding, false);
    }
    if row.gross != Some(content.amount_due) {
        sum(to_pay(row).into(), content.amount_due, true);
    }
    out
}

/// The terms, and where to pay to if there is anything to pay.
fn payment(content: &Content, account: bool, currency: &str) -> Value {
    let p = &content.payment;
    let mut lines = Vec::new();
    lines.extend(
        p.iban
            .as_ref()
            .filter(|_| account)
            .map(|i| format!("IBAN {}", iban(i))),
    );
    lines.extend(
        p.reference
            .as_ref()
            .filter(|_| account)
            .map(|r| format!("Verwendungszweck {r}")),
    );
    lines.extend(
        p.terms
            .as_ref()
            .map(|t| zugferd::payment_terms(t.trim(), currency)),
    );
    lines.join("\n").into()
}

/// In groups of four.
fn iban(text: &str) -> String {
    let plain: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let groups: Vec<String> = plain.chunks(4).map(|g| g.iter().collect()).collect();
    groups.join(" ")
}

fn back(_: &dyn Backend, request: &Request) -> Result<Update> {
    let from = request.at("/back").as_str().and_then(Screen::from_id);
    Ok(Update::new().go(Go::to(from.unwrap_or_default())))
}

fn show_original(backend: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(Update::new().show(backend.view_copy(id(request)?)?))
}

fn save_copy(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(file) = request.paths.first() else {
        return Err(UserError::new("Es wurde keine Datei ausgewählt."));
    };
    backend.save_copy(id(request)?, file)?;
    Ok(Update::new().done(format!("Gespeichert: {}", file.display())))
}

/// Opens the mail with everything filled in; without an account, the place
/// to set one up.
fn write_letter(backend: &dyn Backend, request: &Request) -> Result<Update> {
    if backend.smtp_account()?.is_none() {
        return Ok(Update::new()
            .say(
                Tone::Warning,
                "Richten Sie zuerst den E-Mail-Versand ein.",
                "",
            )
            .go(Go::to(Screen::Settings).with("/tab", "erweiterungen")));
    }
    let id = id(request)?;
    let company = backend.settings()?.company.name;
    let row = backend.invoice(id)?.row;
    let cancels = match row.cancels {
        Some(original) => Some(backend.invoice(original)?.row),
        None => None,
    };
    let letter = letter(&row, cancels.as_ref(), &company);
    let to = backend.customer_email(id)?.unwrap_or_default();
    Ok(Update::new()
        .set(
            "/form",
            json!({"to": to, "subject": letter.subject, "text": letter.text}),
        )
        .set("/refused", "")
        .set("/sending", true))
}

/// `RE-2027-0012 vom 28.01.2027 über 63,93 €`
fn named(row: &InvoiceRow) -> String {
    let number = row.number.as_deref().unwrap_or_default();
    let day = row.date.map(|d| format!(" vom {}", date(d)));
    let currency = row.currency.as_deref().unwrap_or("EUR");
    let over = row.gross.map(|g| format!(" über {}", money(g, currency)));
    let (day, over) = (day.unwrap_or_default(), over.unwrap_or_default());
    format!("{number}{day}{over}")
}

fn letter(row: &InvoiceRow, cancels: Option<&InvoiceRow>, company: &str) -> Letter {
    if let Some(original) = cancels {
        return cancellation_letter(row, original, company);
    }
    let what = kind(row);
    let number = row.number.as_deref().unwrap_or_default();
    let named = named(row);
    Letter {
        to: String::new(),
        subject: format!("{what} {number} von {company}"),
        text: format!(
            "Guten Tag,\n\nim Anhang finden Sie die {what} {named}.\n\nMit freundlichen Grüßen\n{company}"
        ),
    }
}

/// The customer may still have the original on the desk: it says which one is
/// void and what to do. It never says that money was paid back.
fn cancellation_letter(row: &InvoiceRow, original: &InvoiceRow, company: &str) -> Letter {
    let of = |r: &InvoiceRow| r.number.clone().unwrap_or_default();
    // Below zero the money went to the customer: nobody was asked to pay.
    let asked = original.gross.is_some_and(|g| g > Decimal::ZERO);
    let to_do = match (asked, original.paid) {
        (true, None) => " Bitte überweisen Sie nichts.",
        (true, Some(_)) => {
            " Den bereits gezahlten Betrag verrechnen oder erstatten wir. Bitte überweisen Sie nichts mehr."
        }
        (false, _) => "",
    };
    Letter {
        to: String::new(),
        subject: format!("Storno zu Rechnung {} · {company}", of(original)),
        text: format!(
            "Guten Tag,\n\nwir haben die Rechnung {} storniert.{to_do}\nDie Stornorechnung {} finden Sie im Anhang.\n\nMit freundlichen Grüßen\n{company}",
            named(original),
            of(row),
        ),
    }
}

/// What goes wrong is said in the dialog, which stays open.
fn send(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id = id(request)?;
    let sent_to = match backend.send(id, &request.form()?) {
        Ok(sent) => sent.to,
        Err(e) if !e.fields.is_empty() => {
            return Ok(Update::new()
                .set("/refused", "")
                .set("/problems", problems(&e.fields)));
        }
        Err(e) => return Ok(Update::new().set("/refused", e.title)),
    };
    Ok(Update::new()
        .set("/sending", false)
        .set("/sent", sent(backend, id)?)
        .done(format!("Gesendet an {sent_to}")))
}

/// Asks for the day; mostly it is today.
fn ask_paid(_: &dyn Backend, _: &Request) -> Result<Update> {
    let today = Local::now().date_naive().to_string();
    Ok(Update::new().set("/form/paid", today).set("/paying", true))
}

/// A wrong day is said in the dialog, which stays open.
fn set_paid(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let day = request.at("/form/paid").as_str().unwrap_or("");
    let Ok(day) = day.parse::<NaiveDate>() else {
        return Ok(Update::new().set("/problems", json!({"paid": "Der Tag fehlt."})));
    };
    match backend.set_paid(id(request)?, Some(day)) {
        Err(e) if !e.fields.is_empty() => Ok(Update::new().set("/problems", problems(&e.fields))),
        Err(e) => Err(e),
        Ok(()) => Ok(open(backend, request)?.set("/paying", false)),
    }
}

fn set_unpaid(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.set_paid(id(request)?, None)?;
    open(backend, request)
}

fn cancel(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let storno = backend.cancel(id(request)?)?;
    let back = request.at("/back").as_str().and_then(Screen::from_id);
    Ok(Update::new()
        .set("/asking", false)
        .done("Stornorechnung erstellt")
        .go(at(&storno.to_string(), back.unwrap_or_default())))
}

fn counterpart(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let row = backend.invoice(id(request)?)?.row;
    let back = request.at("/back").as_str().and_then(Screen::from_id);
    let other = row.cancelled_by.or(row.cancels).or(row.duplicate_of);
    Ok(match other {
        Some(other) => Update::new().go(at(&other.to_string(), back.unwrap_or_default())),
        None => Update::new(),
    })
}

/// Not to be booked, such as a copy: back to the list, which is shorter now.
fn set_aside(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.set_aside(id(request)?)?;
    Ok(back(backend, request)?.done("Beiseitegelegt, wird nicht gebucht"))
}

/// To the question accounting has about it.
fn book(_: &dyn Backend, request: &Request) -> Result<Update> {
    let id = id(request)?.to_string();
    Ok(Update::new().go(Go::to(Screen::Bookkeeping).with("/wanted", id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(number: &str, gross: i64) -> InvoiceRow {
        InvoiceRow {
            id: InvoiceId::new(),
            direction: Direction::Outgoing,
            kind: InvoiceKind::Invoice,
            number: Some(number.into()),
            date: "2026-11-06".parse().ok(),
            due_date: None,
            partner: None,
            net: None,
            vat: None,
            gross: Some(Decimal::new(gross, 2)),
            amount_due: None,
            currency: Some("EUR".into()),
            e_invoice: true,
            format: None,
            status: Status::Booked,
            cancelled_by: None,
            cancels: None,
            duplicate_of: None,
            paid: None,
            open: false,
            file_name: None,
            received_at: Default::default(),
        }
    }

    #[test]
    fn the_letter_of_a_cancellation_says_what_to_do() {
        let says = |original: &InvoiceRow| letter(&row("RE-3", 57120), Some(original), "Laden");
        let mut original = row("RE-2", 57120);
        let unpaid = says(&original);
        assert_eq!(unpaid.subject, "Storno zu Rechnung RE-2 · Laden");
        assert_eq!(
            unpaid.text,
            "Guten Tag,\n\nwir haben die Rechnung RE-2 vom 06.11.2026 über 571,20\u{a0}€ storniert. \
             Bitte überweisen Sie nichts.\nDie Stornorechnung RE-3 finden Sie im Anhang.\n\n\
             Mit freundlichen Grüßen\nLaden"
        );
        original.paid = "2026-11-20".parse().ok();
        let paid = says(&original).text;
        assert!(paid.contains("Den bereits gezahlten Betrag verrechnen oder erstatten wir."));
        assert!(paid.contains("Bitte überweisen Sie nichts mehr."));
        // The shop owed the customer: there was nothing to transfer.
        let refund = says(&row("RE-2", -2000)).text;
        assert!(!refund.contains("überweisen"), "{refund}");
        assert!(refund.contains("storniert.\nDie Stornorechnung RE-3"));
    }
}
