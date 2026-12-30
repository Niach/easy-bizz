//! CAMT.053 (statements) and CAMT.052 (the same for a day that is not over),
//! in every version: elements are found by their local name.
//!
//! The files come from a bank, by way of a download folder: size and depth
//! are bounded, and a statement whose sums do not add up is refused.

use std::io::{Cursor, Read};

use chrono::NaiveDate;
use roxmltree::{Document, Node};
use rust_decimal::Decimal;

use crate::{Error, Statement, Transaction};

/// A year of a busy shop is a few megabytes.
const MAX_XML: u64 = 64 << 20;
/// The files in one ZIP: a year of daily statements, and then some.
const MAX_FILES: usize = 1000;
/// All files of one ZIP together.
const MAX_ALL: u64 = 256 << 20;

/// The statements in a file: one or several in an XML file, or in every XML
/// file of a ZIP. Transactions the bank has not booked yet are left out.
pub fn statements(bytes: &[u8]) -> Result<Vec<Statement>, Error> {
    if !bytes.starts_with(b"PK\x03\x04") {
        if bytes.len() as u64 > MAX_XML {
            return Err(Error::TooLarge);
        }
        return read(bytes);
    }
    let unreadable = |_| Error::NotAStatement;
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(unreadable)?;
    if zip.len() > MAX_FILES {
        return Err(Error::TooLarge);
    }
    let mut all = Vec::new();
    let mut left = MAX_ALL;
    for i in 0..zip.len() {
        let file = zip.by_index(i).map_err(unreadable)?;
        let xml = |name: &str| name.to_lowercase().ends_with(".xml");
        if !file.is_file() || !file.name().is_ok_and(|n| xml(&n)) {
            continue;
        }
        let most = left.min(MAX_XML);
        let mut xml = Vec::new();
        file.take(most + 1)
            .read_to_end(&mut xml)
            .map_err(|_| Error::NotAStatement)?;
        if xml.len() as u64 > most {
            return Err(Error::TooLarge);
        }
        left -= xml.len() as u64;
        match read(&xml) {
            Ok(found) => all.extend(found),
            // Something else beside the statements.
            Err(Error::NotAStatement) => {}
            Err(e) => return Err(e),
        }
    }
    match all.is_empty() {
        true => Err(Error::NotAStatement),
        false => Ok(all),
    }
}

/// Children by local name.
fn all<'a, 'i>(node: Node<'a, 'i>, name: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |n| n.is_element() && n.tag_name().name() == name)
}

/// The first element down a path of local names.
fn at<'a, 'i>(node: Node<'a, 'i>, path: &[&str]) -> Option<Node<'a, 'i>> {
    let Some((first, rest)) = path.split_first() else {
        return Some(node);
    };
    all(node, first).find_map(|n| at(n, rest))
}

fn text(node: Node<'_, '_>, path: &[&str]) -> Option<String> {
    let text = at(node, path)?.text()?;
    let words: Vec<&str> = text.split_whitespace().collect();
    Some(words.join(" ")).filter(|t| !t.is_empty())
}

fn damaged(what: &str) -> Error {
    Error::Damaged(what.into())
}

fn read(xml: &[u8]) -> Result<Vec<Statement>, Error> {
    let xml = std::str::from_utf8(xml).map_err(|_| Error::NotAStatement)?;
    let document = Document::parse(xml.trim_start_matches('\u{feff}'));
    let document = document.map_err(|_| Error::NotAStatement)?;
    let root = document.root_element();
    let found: Vec<_> = [
        ("BkToCstmrStmt", "Stmt"),
        ("BkToCstmrAcctRpt", "Rpt"),
        ("BkToCstmrStmtV01", "Stmt"),
    ]
    .into_iter()
    .flat_map(|(message, part)| all(root, message).flat_map(move |m| all(m, part)))
    .collect();
    if root.tag_name().name() != "Document" || found.is_empty() {
        return Err(Error::NotAStatement);
    }
    found.into_iter().map(statement).collect()
}

fn statement(node: Node<'_, '_>) -> Result<Statement, Error> {
    let iban = text(node, &["Acct", "Id", "IBAN"]).ok_or_else(|| damaged("no IBAN"))?;
    let iban = compact(&iban);
    let mut currency = text(node, &["Acct", "Ccy"]);
    let mut transactions = Vec::new();
    let mut booked = Decimal::ZERO;
    for entry in all(node, "Ntry") {
        // `<Sts>BOOK</Sts>`, later `<Sts><Cd>BOOK</Cd></Sts>`.
        let status = text(entry, &["Sts", "Cd"]).or_else(|| text(entry, &["Sts"]));
        if status.is_some_and(|s| s != "BOOK") {
            continue;
        }
        let found = transactions_of(entry, &iban)?;
        booked += found.iter().map(|t| t.amount).sum::<Decimal>();
        currency = currency.or_else(|| found.first().map(|t| t.currency.clone()));
        transactions.extend(found);
    }
    let balance = |codes: &[&str]| {
        let of = |n: &Node<'_, '_>| text(*n, &["Tp", "CdOrPrtry", "Cd"]);
        all(node, "Bal").find(|n| of(n).is_some_and(|c| codes.contains(&c.as_str())))
    };
    let read = |n: Node<'_, '_>| Some((day(n, "Dt")?, signed(n)?.0));
    let opening = balance(&["OPBD", "PRCD"]).and_then(read);
    let closing = balance(&["CLBD"]).and_then(read);
    if let (Some((_, before)), Some((_, after))) = (opening, closing)
        && before + booked != after
    {
        return Err(damaged("the transactions do not add up to the balance"));
    }
    Ok(Statement {
        iban,
        owner: text(node, &["Acct", "Ownr", "Nm"]),
        currency: currency.unwrap_or_else(|| "EUR".into()),
        balance: closing,
        transactions,
    })
}

/// `<Dt>` or `<DtTm>` inside the element `name`.
fn day(node: Node<'_, '_>, name: &str) -> Option<NaiveDate> {
    let text = text(node, &[name, "Dt"]).or_else(|| text(node, &[name, "DtTm"]))?;
    NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()
}

fn decimal(node: Node<'_, '_>) -> Option<(Decimal, String)> {
    let amount: Decimal = node.text()?.trim().parse().ok()?;
    let sane = !amount.is_sign_negative() && amount < Decimal::from(1_000_000_000_000_i64);
    sane.then(|| {
        (
            amount.normalize(),
            node.attribute("Ccy").unwrap_or("EUR").into(),
        )
    })
}

/// The amount of an element, negative for a debit.
fn signed(node: Node<'_, '_>) -> Option<(Decimal, String)> {
    let (amount, currency) = decimal(at(node, &["Amt"])?)?;
    match text(node, &["CdtDbtInd"])?.as_str() {
        "CRDT" => Some((amount, currency)),
        "DBIT" => Some((-amount, currency)),
        _ => None,
    }
}

/// An entry is one transaction, or the sum of several that were handed in
/// together. Those are told apart if each has its amount.
fn transactions_of(entry: Node<'_, '_>, own: &str) -> Result<Vec<Transaction>, Error> {
    let (total, currency) = signed(entry).ok_or_else(|| damaged("an entry without an amount"))?;
    let date = day(entry, "BookgDt")
        .or_else(|| day(entry, "ValDt"))
        .ok_or_else(|| damaged("an entry without a day"))?;
    let details: Vec<_> = all(entry, "NtryDtls")
        .flat_map(|d| all(d, "TxDtls"))
        .collect();
    let kind = text(entry, &["AddtlNtryInf"]);
    let one = |amount: Decimal, details: Option<Node<'_, '_>>| {
        let (name, iban) = details.map_or((None, None), |d| partner(entry, d, own));
        Transaction {
            date,
            amount,
            currency: currency.clone(),
            name,
            iban,
            reference: details.map(reference).unwrap_or_default(),
            kind: kind.clone(),
        }
    };
    if details.len() > 1 {
        let parts: Option<Vec<Decimal>> = details
            .iter()
            .map(|d| {
                let amount = at(*d, &["Amt"]).or_else(|| at(*d, &["AmtDtls", "TxAmt", "Amt"]))?;
                let (amount, of) = decimal(amount)?;
                let debit = match text(*d, &["CdtDbtInd"]).as_deref() {
                    Some(side) => side == "DBIT",
                    None => total.is_sign_negative(),
                };
                (of == currency).then_some(if debit { -amount } else { amount })
            })
            .collect();
        if let Some(parts) = parts.filter(|p| p.iter().sum::<Decimal>() == total) {
            let each = parts.into_iter().zip(details);
            return Ok(each.map(|(amount, d)| one(amount, Some(d))).collect());
        }
        // Only the sum is certain: whom it went to is not.
        let mut sum = one(total, None);
        let texts: Vec<String> = details.into_iter().map(reference).collect();
        sum.reference = texts.join(" · ");
        return Ok(vec![sum]);
    }
    Ok(vec![one(total, details.first().copied())])
}

/// Name and account of the other side.
fn partner(
    entry: Node<'_, '_>,
    details: Node<'_, '_>,
    own: &str,
) -> (Option<String>, Option<String>) {
    let side = |role: &str, last: &str| {
        // `<Nm>`, later `<Pty><Nm>`.
        let name = |role: &str| {
            text(details, &["RltdPties", role, "Nm"])
                .or_else(|| text(details, &["RltdPties", role, "Pty", "Nm"]))
        };
        let account = format!("{role}Acct");
        let iban = text(details, &["RltdPties", &account, "Id", "IBAN"]);
        // On whose behalf comes first: a payment service in between says
        // nothing.
        (name(last).or_else(|| name(role)), iban.map(|i| compact(&i)))
    };
    let credit = text(entry, &["CdtDbtInd"]).as_deref() == Some("CRDT");
    // Money that comes back keeps the roles it had on the way out.
    let back = text(entry, &["RvslInd"]).as_deref() == Some("true");
    let debtor = side("Dbtr", "UltmtDbtr");
    let creditor = side("Cdtr", "UltmtCdtr");
    let (first, second) = match credit != back {
        true => (debtor, creditor),
        false => (creditor, debtor),
    };
    match first {
        (None, None) if second.1.as_deref() != Some(own) => second,
        (_, Some(iban)) if iban == own => second,
        first => first,
    }
}

fn reference(details: Node<'_, '_>) -> String {
    let info = all(details, "RmtInf");
    let mut parts: Vec<String> = info
        .flat_map(|i| {
            let free = all(i, "Ustrd").filter_map(|u| text(u, &[]));
            let formal = all(i, "Strd").filter_map(|s| text(s, &["CdtrRefInf", "Ref"]));
            free.chain(formal).collect::<Vec<_>>()
        })
        .collect();
    let id = text(details, &["Refs", "EndToEndId"]).filter(|id| id != "NOTPROVIDED");
    if let Some(id) = id.filter(|id| !parts.iter().any(|p| p.contains(id.as_str()))) {
        parts.push(id);
    }
    if parts.is_empty() {
        parts.extend(text(details, &["AddtlTxInf"]));
    }
    parts.join(" ")
}

fn compact(iban: &str) -> String {
    let letters = iban.chars().filter(|c| c.is_ascii_alphanumeric());
    letters.collect::<String>().to_uppercase()
}
