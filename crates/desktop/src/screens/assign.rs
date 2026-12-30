//! Zahlung zuordnen: one payment beside the open invoices, on the whole
//! window. What differs is never spread silently: the owner says why.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, to_value};

use super::payments::{account_label, name, reference, signed};
use super::{Screen, date, money, percent};
use crate::backend::{
    Backend, InvoiceId, OpenInvoice, Part, PaymentId, PaymentRow, PaymentState, Result, UserError,
    usual_discount,
};
use crate::lang::t;
use crate::router::{CHANGE, Go, OPEN, Request, Route, Update};
use crate::tr;

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, changed),
    Route::new("waehlen", toggle),
    Route::new("ansehen", look),
    Route::new("bestaetigen", confirm),
    Route::new("keine", none),
    Route::new("aufheben", undo),
    Route::new("zurueck", back),
];

/// So many open invoices at once; the others are found by the search.
const MOST: usize = 50;

const PART: &str = "teilzahlung";
const DISCOUNT: &str = "skonto";

/// The way here.
pub(super) fn at(payment: &str) -> Go {
    Go::to(Screen::Assign)
        .with("/id", payment)
        .with("/state", "")
}

/// An open invoice as the list shows it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Row {
    id: InvoiceId,
    number: String,
    name: String,
    amount: String,
    chosen: bool,
}

/// What the owner chose.
#[derive(Debug, Clone, Default)]
struct Choice {
    chosen: Vec<InvoiceId>,
    /// Why the payment is lower.
    reason: String,
    /// Of several, the invoice that is not paid in full.
    short: Option<InvoiceId>,
}

/// What comes of it. All amounts as in the payment's own direction, so what
/// pays is positive.
#[derive(Debug, Clone, PartialEq, Default)]
struct Outcome {
    /// Invoices less credit notes.
    invoices: Decimal,
    /// Of the invoices over the payment.
    difference: Decimal,
    /// The payment is lower: a reason is needed.
    lower: bool,
    /// Several are chosen: which one is it?
    which: bool,
    discount: Decimal,
    /// The rate, where it is the same for all.
    rate: Option<Decimal>,
    rest: Decimal,
    /// What to keep, once nothing is missing.
    parts: Option<Vec<Part<InvoiceId>>>,
}

/// Turns amounts so that what goes the payment's way is positive.
fn way(payment: Decimal) -> Decimal {
    if payment.is_sign_negative() {
        -Decimal::ONE
    } else {
        Decimal::ONE
    }
}

fn work_out(payment: Decimal, open: &[OpenInvoice<InvoiceId>], choice: &Choice) -> Outcome {
    let sign = way(payment);
    let paid = payment * sign;
    let chosen: Vec<(InvoiceId, Decimal)> = open
        .iter()
        .filter(|i| choice.chosen.contains(&i.id))
        .map(|i| (i.id, i.amount * sign))
        .collect();
    let invoices: Decimal = chosen.iter().map(|(_, a)| *a).sum();
    let difference = invoices - paid;
    let mut out = Outcome {
        invoices,
        difference,
        ..Outcome::default()
    };
    // Credit notes alone, or more of them than there is to pay.
    if invoices <= Decimal::ZERO {
        return out;
    }
    let parts = |less: &dyn Fn(InvoiceId) -> (Decimal, Decimal)| {
        let part = |(id, amount): &(InvoiceId, Decimal)| {
            let (open, discount) = less(*id);
            Part {
                id: *id,
                amount: (amount - open - discount) * sign,
                discount: discount * sign,
            }
        };
        Some(chosen.iter().map(part).collect())
    };
    let nothing = (Decimal::ZERO, Decimal::ZERO);
    if difference <= Decimal::ZERO {
        out.parts = parts(&|_| nothing);
        return out;
    }
    out.lower = true;
    if choice.reason != PART && choice.reason != DISCOUNT {
        return out;
    }
    let paying: Vec<(InvoiceId, Decimal)> = chosen
        .iter()
        .filter(|(_, a)| *a > Decimal::ZERO)
        .copied()
        .collect();
    if choice.reason == DISCOUNT {
        let amounts: Vec<Decimal> = paying.iter().map(|(_, a)| *a).collect();
        let credit = amounts.iter().sum::<Decimal>() - invoices;
        if let Some((rate, off)) = usual_discount(paid + credit, &amounts) {
            out.discount = difference;
            out.rate = Some(rate);
            out.parts = parts(&|id| {
                let place = paying.iter().position(|(p, _)| *p == id);
                (Decimal::ZERO, place.map_or(Decimal::ZERO, |p| off[p]))
            });
            return out;
        }
    }
    let short = match paying[..] {
        [one] => Some(one),
        _ => {
            out.which = true;
            let short = choice.short;
            paying.iter().copied().find(|(id, _)| Some(*id) == short)
        }
    };
    // One that is smaller than what is missing cannot be the one.
    let Some((short, amount)) = short.filter(|(_, a)| *a > difference) else {
        return out;
    };
    let less = if choice.reason == DISCOUNT {
        out.discount = difference;
        out.rate = Some((difference / amount).round_dp(3));
        (Decimal::ZERO, difference)
    } else {
        out.rest = difference;
        (difference, Decimal::ZERO)
    };
    out.parts = parts(&|id| if id == short { less } else { nothing });
    out
}

fn payment(backend: &dyn Backend, request: &Request) -> Result<PaymentRow> {
    let gone = || UserError::new("Die Zahlung wurde nicht gefunden.");
    let id = request.at("/id").as_str().and_then(|id| id.parse().ok());
    let id: PaymentId = id.ok_or_else(gone)?;
    let found = backend.payments()?.into_iter().find(|p| p.id == id);
    found.ok_or_else(gone)
}

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let payment = payment(backend, request)?;
    let t = &payment.transaction;
    let settled = !matches!(payment.state, PaymentState::Open(_));
    // Back from a look at an invoice: the choice stays.
    let again = request.at("/state") == "da";
    let open = backend.to_settle_with(payment.id)?;
    let (choice, search) = match again {
        true => (choice(request), search(request)),
        false => (proposed(&payment, &open), String::new()),
    };
    let mut line = vec![date(t.date)];
    line.extend(Some(reference(t)).filter(|r| !r.is_empty()));
    let mut update = shown(&payment, &open, &choice, &search)
        .set(
            "/payment",
            json!({
                "name": name(t),
                "line": line.join(" · "),
                "account": account_label(backend, &payment.account)?,
                "amount": signed(t.amount, &t.currency),
                "known": t.name.is_some() || t.iban.is_some(),
                "always": tr!("Bei „{}“ immer so", name(t)),
            }),
        )
        .set("/settled", settled)
        .set("/state", "da");
    if !again {
        update = update
            .set("/search", "")
            .set("/none", payment.state == PaymentState::Other)
            .set("/always", false)
            .focus("search.field");
    }
    Ok(update)
}

/// What it was put to, or what seems to fit.
fn proposed(payment: &PaymentRow, open: &[OpenInvoice<InvoiceId>]) -> Choice {
    let parts = match &payment.state {
        PaymentState::Open(Some(m)) => &m.parts,
        PaymentState::Invoices(parts) => parts,
        PaymentState::Open(None) | PaymentState::Other => return Choice::default(),
    };
    let short = parts.iter().find(|p| {
        let left = |i: &OpenInvoice<InvoiceId>| i.amount != p.amount + p.discount;
        open.iter().any(|i| i.id == p.id && left(i))
    });
    let discount = parts.iter().find(|p| !p.discount.is_zero());
    Choice {
        chosen: parts.iter().map(|p| p.id).collect(),
        reason: match (short, discount) {
            (Some(_), _) => PART,
            (None, Some(_)) => DISCOUNT,
            (None, None) => "",
        }
        .into(),
        short: short.or(discount).map(|p| p.id),
    }
}

fn choice(request: &Request) -> Choice {
    let rows: Vec<Row> = serde_json::from_value(request.at("/rows").clone()).unwrap_or_default();
    let text = |path| request.at(path).as_str().unwrap_or("");
    Choice {
        chosen: rows.iter().filter(|r| r.chosen).map(|r| r.id).collect(),
        reason: text("/form/reason").into(),
        short: text("/form/short").parse().ok(),
    }
}

fn search(request: &Request) -> String {
    let text = request.at("/search").as_str().unwrap_or("");
    text.trim().to_lowercase()
}

/// The list and the sums for a choice.
fn shown(
    payment: &PaymentRow,
    open: &[OpenInvoice<InvoiceId>],
    choice: &Choice,
    search: &str,
) -> Update {
    let t = &payment.transaction;
    let sign = way(t.amount);
    let chosen = |i: &OpenInvoice<InvoiceId>| choice.chosen.contains(&i.id);
    let partner = |i: &OpenInvoice<InvoiceId>| {
        let name = t.name.as_deref().unwrap_or("");
        (t.iban.is_some() && t.iban == i.iban) || crate::backend::same_name(name, &i.name)
    };
    let found = |i: &OpenInvoice<InvoiceId>| {
        i.name.to_lowercase().contains(search) || i.number.to_lowercase().contains(search)
    };
    // The other way round, only what can be deducted: a credit note of the
    // payment's or a chosen invoice's partner.
    let names: Vec<&str> = open
        .iter()
        .filter(|i| chosen(i))
        .map(|i| i.name.as_str())
        .collect();
    let counts = |i: &OpenInvoice<InvoiceId>| {
        i.amount * sign > Decimal::ZERO || partner(i) || names.contains(&i.name.as_str())
    };
    // What is chosen stays in sight; then the partner's own, the newest first.
    let mut list: Vec<&OpenInvoice<InvoiceId>> = open
        .iter()
        .filter(|i| chosen(i) || (counts(i) && found(i)))
        .collect();
    list.sort_by_key(|i| (!chosen(i), !partner(i), std::cmp::Reverse(i.date)));
    let more = list.len().saturating_sub(MOST.max(choice.chosen.len()));
    list.truncate(MOST.max(choice.chosen.len()));
    let rows: Vec<Row> = list
        .iter()
        .map(|i| Row {
            id: i.id,
            number: i.number.clone(),
            name: format!("{} · {}", date(i.date), i.name),
            amount: money(i.amount * sign, "EUR"),
            chosen: chosen(i),
        })
        .collect();
    let out = work_out(t.amount, open, choice);
    let euro = |a: Decimal| money(a, "EUR");
    let paying = open
        .iter()
        .filter(|i| chosen(i) && i.amount * sign > out.difference);
    let which: Vec<Value> = paying
        .map(|i| {
            let label = format!("{} · {}", i.number, euro(i.amount * sign));
            json!({"value": i.id, "label": label})
        })
        .collect();
    let kept = which
        .iter()
        .any(|w| w["value"].as_str().map(str::parse) == choice.short.map(Ok));
    let short = choice.short.filter(|_| kept);
    Update::new()
        .set("/rows", to_value(rows).expect("plain values"))
        .set(
            "/more",
            if more > 0 {
                tr!("{} weitere finden Sie über die Suche.", more)
            } else {
                String::new()
            },
        )
        .set("/nothing", list.is_empty())
        .set("/which", which)
        .set(
            "/form",
            json!({
                "reason": choice.reason,
                "short": short.map_or(String::new(), |id| id.to_string()),
            }),
        )
        .set(
            "/sum",
            json!({
                "payment": euro(t.amount.abs()),
                "invoices": euro(out.invoices),
                "difference": euro(out.difference.abs()),
                "lower": out.lower,
                "which": out.which,
                "discount": if out.discount.is_zero() { String::new() } else { euro(out.discount) },
                "rate": match out.rate {
                    Some(rate) => tr!("Skonto ({})", percent(rate * Decimal::ONE_HUNDRED)),
                    None => t_discount(),
                },
                "rest": euro(out.rest),
                "note": note(&out, choice),
            }),
        )
        .set("/can", out.parts.is_some())
}

fn t_discount() -> String {
    t("Skonto").into()
}

/// What will happen, or what is still missing.
fn note(out: &Outcome, choice: &Choice) -> String {
    let many = choice.chosen.len();
    // A discount no supplier grants is more likely a mistake.
    let much = out.rate.is_some_and(|r| r > Decimal::new(5, 2));
    match out {
        _ if many == 0 => t("Noch keiner Rechnung zugeordnet."),
        Outcome { invoices, .. } if *invoices <= Decimal::ZERO => {
            t("Wählen Sie auch die Rechnung zu dieser Gutschrift.")
        }
        Outcome { difference, .. } if *difference < Decimal::ZERO => {
            t("Die Zahlung ist höher. Fehlt noch eine Rechnung?")
        }
        Outcome {
            lower: true,
            parts: None,
            which,
            ..
        } => match (choice.reason.as_str(), which) {
            ("", _) => t("Bitte wählen Sie einen Grund."),
            (_, true) => t("Bitte wählen Sie die Rechnung, bei der etwas fehlt."),
            _ => t("Die Zahlung ist zu klein für diese Auswahl."),
        },
        _ if much => t("So viel Skonto ist unüblich. Bitte prüfen Sie den Betrag."),
        Outcome { rest, .. } if !rest.is_zero() => t("Der Rest bleibt offen."),
        _ if many == 1 => t("Die Rechnung gilt danach als bezahlt."),
        _ => t("Alle ausgewählten gelten danach als bezahlt."),
    }
    .into()
}

fn changed(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let payment = payment(backend, request)?;
    let open = backend.to_settle_with(payment.id)?;
    Ok(shown(&payment, &open, &choice(request), &search(request)))
}

/// A press anywhere on the row.
fn toggle(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut request = request.clone();
    let id = request.text("id").to_string();
    for row in request.data["rows"].as_array_mut().into_iter().flatten() {
        if row["id"] == id.as_str() {
            row["chosen"] = (row["chosen"] != true).into();
        }
    }
    changed(backend, &request)
}

fn look(_: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(Update::new().go(super::invoice::at(request.text("id"), Screen::Assign)))
}

fn confirm(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let payment = payment(backend, request)?;
    let open = backend.to_settle_with(payment.id)?;
    let choice = choice(request);
    if choice
        .chosen
        .iter()
        .any(|id| open.iter().all(|i| i.id != *id))
    {
        return Err(UserError::new(
            "Eine der Rechnungen ist schon bezahlt. Bitte die Auswahl prüfen.",
        ));
    }
    let Some(parts) = work_out(payment.transaction.amount, &open, &choice).parts else {
        return Err(UserError::new("Es ist nichts ausgewählt."));
    };
    backend.settle(payment.id, parts)?;
    let update = leave().done(t("Zahlung zugeordnet"));
    Ok(super::payments::with_undo(update, &[payment.id]))
}

fn none(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let payment = payment(backend, request)?;
    let always = request.at("/always") == true;
    Ok(match backend.settle_as_other(payment.id, always)? {
        1 => {
            let update = leave().done(t("Als erledigt markiert"));
            super::payments::with_undo(update, &[payment.id])
        }
        n => leave().done(tr!("{} Zahlungen als erledigt markiert", n)),
    })
}

fn undo(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.unsettle(payment(backend, request)?.id)?;
    Ok(leave().done(t("Zuordnung aufgehoben")))
}

fn leave() -> Update {
    Update::new().set("/state", "").go(super::payments::at())
}

fn back(_: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(leave())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().unwrap()
    }

    fn open(amounts: &[&str]) -> Vec<OpenInvoice<InvoiceId>> {
        let invoice = |amount: &&str| OpenInvoice {
            id: InvoiceId::new(),
            amount: d(amount),
            number: "R-1".into(),
            date: "2026-12-01".parse().unwrap(),
            name: "Nordpapier GmbH".into(),
            iban: None,
        };
        amounts.iter().map(invoice).collect()
    }

    fn all(open: &[OpenInvoice<InvoiceId>], reason: &str) -> Choice {
        Choice {
            chosen: open.iter().map(|i| i.id).collect(),
            reason: reason.into(),
            short: None,
        }
    }

    fn amounts(out: &Outcome) -> Vec<(Decimal, Decimal)> {
        let parts = out.parts.as_ref().expect("nothing is missing");
        parts.iter().map(|p| (p.amount, p.discount)).collect()
    }

    #[test]
    fn invoices_and_a_credit_note_add_up_to_the_payment() {
        let list = open(&["-214.20", "-85.80", "20"]);
        let out = work_out(d("-280"), &list, &all(&list, ""));
        assert_eq!((out.invoices, out.difference), (d("280"), d("0")));
        let zero = d("0");
        assert_eq!(
            amounts(&out),
            [(d("-214.20"), zero), (d("-85.80"), zero), (d("20"), zero)]
        );
        // Without the credit note the payment is too low, and why is asked.
        let out = work_out(d("-280"), &list, &all(&list[..2], ""));
        assert!(out.lower && out.parts.is_none());
        // The credit note alone is not paid for.
        let out = work_out(d("-280"), &list, &all(&list[2..], ""));
        assert_eq!(out.parts, None);
    }

    #[test]
    fn a_part_payment_leaves_the_rest_open() {
        let list = open(&["-214.20"]);
        let out = work_out(d("-150"), &list, &all(&list, PART));
        assert_eq!(out.rest, d("64.20"));
        assert_eq!(amounts(&out), [(d("-150"), d("0"))]);

        // Of several, the owner says which one.
        let list = open(&["-214.20", "-85.80"]);
        let mut choice = all(&list, PART);
        let out = work_out(d("-200"), &list, &choice);
        assert!(out.which && out.parts.is_none());
        choice.short = Some(list[0].id);
        let out = work_out(d("-200"), &list, &choice);
        assert_eq!(
            amounts(&out),
            [(d("-114.20"), d("0")), (d("-85.80"), d("0"))]
        );
        // More is missing than the other one has.
        choice.short = Some(list[1].id);
        assert_eq!(work_out(d("-200"), &list, &choice).parts, None);
    }

    #[test]
    fn a_discount_settles_the_invoice() {
        let list = open(&["214.20"]);
        let out = work_out(d("209.92"), &list, &all(&list, DISCOUNT));
        assert_eq!((out.discount, out.rate), (d("4.28"), Some(d("0.020"))));
        assert_eq!(out.rest, d("0"));
        assert_eq!(amounts(&out), [(d("209.92"), d("4.28"))]);
        // The same rate on both: nobody has to say which one.
        let list = open(&["100", "200"]);
        let out = work_out(d("294"), &list, &all(&list, DISCOUNT));
        assert!(!out.which);
        assert_eq!(amounts(&out), [(d("98"), d("2")), (d("196"), d("4"))]);
    }

    #[test]
    fn a_payment_may_be_higher() {
        let list = open(&["100"]);
        let out = work_out(d("120"), &list, &all(&list, ""));
        assert_eq!(out.difference, d("-20"));
        assert_eq!(amounts(&out), [(d("100"), d("0"))]);
    }
}
