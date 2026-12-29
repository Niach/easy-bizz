//! Invoice drafts and what becomes of them: the EN 16931 invoice with its
//! totals, and the invoice number.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, NaiveDate};
use einvoice::model as m;
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::FieldProblem;
use crate::settings::{Company, Settings, is_email};

/// BT-24 of XRechnung 3.0.
const XRECHNUNG: &str = "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0";
/// BT-24 of plain EN 16931, ZUGFeRD's profile of that name.
const EN16931: &str = "urn:cen.eu:en16931:2017";
/// BT-23, the billing process.
const BILLING: &str = "urn:fdc:peppol.eu:2017:poacc:billing:01:1.0";
/// The electronic address scheme for e-mail (EAS).
const EMAIL: &str = "EM";

/// The file an invoice is issued as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueFormat {
    /// A PDF with the invoice embedded: for other businesses.
    #[default]
    Zugferd,
    /// XRechnung in CII: for public authorities.
    XrechnungCii,
    /// XRechnung in UBL: for public authorities that ask for UBL.
    XrechnungUbl,
}

impl IssueFormat {
    /// The format a stored invoice was issued in.
    pub(crate) fn syntax(self, type_code: &str) -> einvoice::Format {
        match self {
            Self::Zugferd | Self::XrechnungCii => einvoice::Format::Cii,
            Self::XrechnungUbl if type_code == "381" => einvoice::Format::UblCreditNote,
            Self::XrechnungUbl => einvoice::Format::UblInvoice,
        }
    }

    pub(crate) fn specification(self) -> &'static str {
        match self {
            Self::Zugferd => EN16931,
            Self::XrechnungCii | Self::XrechnungUbl => XRECHNUNG,
        }
    }
}

/// A customer as drafts name them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Customer {
    /// Name of the company or person.
    pub name: String,
    /// Street and number.
    pub street: String,
    /// Postleitzahl.
    pub post_code: String,
    /// City.
    pub city: String,
    /// ISO 3166-1 alpha-2, `DE`.
    pub country: String,
    /// USt-IdNr.
    pub vat_id: String,
    /// Contact person.
    pub contact: String,
    /// E-mail address: where the invoice goes (XRechnung asks for it).
    pub email: String,
    /// Käuferreferenz: the Leitweg-ID of an authority, or what the customer
    /// names (XRechnung asks for it).
    pub buyer_reference: String,
}

impl Default for Customer {
    fn default() -> Self {
        Self {
            name: String::new(),
            street: String::new(),
            post_code: String::new(),
            city: String::new(),
            country: "DE".into(),
            vat_id: String::new(),
            contact: String::new(),
            email: String::new(),
            buyer_reference: String::new(),
        }
    }
}

impl Customer {
    fn trim(&mut self) {
        for text in [
            &mut self.name,
            &mut self.street,
            &mut self.post_code,
            &mut self.city,
            &mut self.contact,
            &mut self.email,
            &mut self.buyer_reference,
        ] {
            *text = text.trim().to_owned();
        }
        self.country = self.country.trim().to_ascii_uppercase();
        self.vat_id = accounting::parties::normalize_vat_id(&self.vat_id);
    }
}

/// Why an invoice carries no VAT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxFree {
    /// The customer owes the VAT, § 13b UStG.
    ReverseCharge,
    /// A delivery to a business in another EU country.
    IntraEu,
    /// An export outside the EU.
    Export,
}

impl TaxFree {
    /// VAT category, exemption code and the sentence on the invoice.
    fn terms(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::ReverseCharge => (
                "AE",
                "VATEX-EU-AE",
                "Steuerschuldnerschaft des Leistungsempfängers",
            ),
            Self::IntraEu => (
                "K",
                "VATEX-EU-IC",
                "Steuerfreie innergemeinschaftliche Lieferung",
            ),
            Self::Export => ("G", "VATEX-EU-G", "Steuerfreie Ausfuhrlieferung"),
        }
    }
}

/// The sentence on a Kleinunternehmer's invoices.
const SMALL_BUSINESS: &str =
    "Gemäß § 19 UStG wird keine Umsatzsteuer berechnet (Kleinunternehmer).";

/// A line of a draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftLine {
    /// What is sold.
    pub name: String,
    /// More about it.
    pub description: String,
    /// How many; negative to take something back.
    #[serde(with = "rust_decimal::serde::float")]
    pub quantity: Decimal,
    /// UN/ECE unit code: `C62` piece, `HUR` hour, `DAY`, `KGM`, `MTR`, `LS`
    /// flat rate.
    pub unit: String,
    /// Net price of one unit.
    #[serde(with = "rust_decimal::serde::float")]
    pub price: Decimal,
    /// VAT rate in percent. Ignored (0) on an invoice without VAT.
    #[serde(with = "rust_decimal::serde::float")]
    pub vat_rate: Decimal,
    /// On an invoice without VAT, the rate this line had before, so that it
    /// can come back. Only a note: nothing is computed from it.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub rate_before: Option<Decimal>,
}

impl Default for DraftLine {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            quantity: Decimal::ONE,
            unit: "C62".into(),
            price: Decimal::ZERO,
            vat_rate: Decimal::from(19),
            rate_before: None,
        }
    }
}

/// An invoice being written. It may be incomplete until it is issued.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    /// Its id; nil for a new draft, set when it is saved.
    pub id: Uuid,
    /// The customer.
    pub customer: Customer,
    /// The invoice date; the day it is issued if empty.
    pub date: Option<NaiveDate>,
    /// The day of delivery or service (§ 14 UStG asks for it or a period).
    pub delivery_date: Option<NaiveDate>,
    /// First day of the service period.
    pub period_start: Option<NaiveDate>,
    /// Last day of the service period.
    pub period_end: Option<NaiveDate>,
    /// Payable within this many days of the invoice date; at once if empty.
    pub payment_days: Option<u16>,
    /// The customer's order number.
    pub order_reference: String,
    /// A text on the invoice.
    pub note: String,
    /// Why there is no VAT, if so. A Kleinunternehmer needs no reason here.
    pub tax_free: Option<TaxFree>,
    /// The lines.
    pub lines: Vec<DraftLine>,
    /// The file it is issued as.
    pub format: IssueFormat,
}

/// Cents, rounded the way invoices are (half away from zero).
fn cents(a: Decimal) -> Decimal {
    let mut a = a.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    a.rescale(2);
    a
}

fn some(s: &str) -> Option<String> {
    Some(s.trim().to_owned()).filter(|s| !s.is_empty())
}

impl Draft {
    pub(crate) fn trim(&mut self) {
        self.customer.trim();
        self.order_reference = self.order_reference.trim().to_owned();
        self.note = self.note.trim().to_owned();
        for l in &mut self.lines {
            l.name = l.name.trim().to_owned();
            l.description = l.description.trim().to_owned();
        }
    }

    /// What the law (§ 14 UStG) and the format ask for and is still missing.
    /// The full set of rules comes on top, in the check.
    pub(crate) fn problems(&self, settings: &Settings) -> Vec<FieldProblem> {
        let mut out = Vec::new();
        let mut need = |ok: bool, field: &str, message: &str| {
            if !ok {
                out.push(FieldProblem::new(field, message));
            }
        };
        let c = &settings.company;
        need(
            ![&c.name, &c.street, &c.post_code, &c.city]
                .iter()
                .any(|t| t.is_empty()),
            "company",
            "In den Einstellungen fehlt die vollständige Adresse Ihrer Firma.",
        );
        need(
            !(c.vat_id.is_empty() && c.tax_number.is_empty()),
            "company.vat_id",
            "In den Einstellungen fehlt Ihre USt-IdNr. oder Steuernummer.",
        );
        need(
            !c.iban.is_empty(),
            "company.iban",
            "In den Einstellungen fehlt Ihre IBAN.",
        );
        let k = &self.customer;
        need(
            !k.name.is_empty(),
            "customer.name",
            "Der Name des Kunden fehlt.",
        );
        need(
            !k.street.is_empty(),
            "customer.street",
            "Die Straße des Kunden fehlt.",
        );
        need(
            !k.city.is_empty(),
            "customer.city",
            "Der Ort des Kunden fehlt.",
        );
        need(
            !k.post_code.is_empty(),
            "customer.post_code",
            "Die Postleitzahl des Kunden fehlt.",
        );
        need(
            k.country.len() == 2 && k.country.bytes().all(|b| b.is_ascii_uppercase()),
            "customer.country",
            "Das Land des Kunden muss ein Kürzel wie DE sein.",
        );
        need(
            k.email.is_empty() || is_email(&k.email),
            "customer.email",
            "Die E-Mail-Adresse des Kunden ist nicht richtig.",
        );
        if self.format != IssueFormat::Zugferd {
            need(
                !k.buyer_reference.is_empty(),
                "customer.buyer_reference",
                "Für eine XRechnung fehlt die Leitweg-ID oder Referenz des Kunden.",
            );
            need(
                !k.email.is_empty(),
                "customer.email",
                "Für eine XRechnung fehlt die E-Mail-Adresse des Kunden.",
            );
            need(
                ![&c.contact_name, &c.phone, &c.email]
                    .iter()
                    .any(|t| t.is_empty()),
                "company.contact_name",
                "Für eine XRechnung fehlen in den Einstellungen Ansprechpartner, Telefon und E-Mail-Adresse Ihrer Firma.",
            );
        }
        need(
            !(matches!(
                self.tax_free,
                Some(TaxFree::ReverseCharge | TaxFree::IntraEu)
            ) && k.vat_id.is_empty()),
            "customer.vat_id",
            "Für eine Rechnung ohne Umsatzsteuer fehlt die USt-IdNr. des Kunden.",
        );
        need(
            self.delivery_date.is_some()
                || self.period_start.is_some()
                || self.period_end.is_some(),
            "delivery_date",
            "Das Liefer- oder Leistungsdatum fehlt.",
        );
        need(
            self.period_start.is_some() || self.period_end.is_none(),
            "period_start",
            "Der Beginn des Leistungszeitraums fehlt.",
        );
        need(
            self.period_end.is_some() || self.period_start.is_none(),
            "period_end",
            "Das Ende des Leistungszeitraums fehlt.",
        );
        need(
            !matches!((self.period_start, self.period_end), (Some(a), Some(b)) if b < a),
            "period_end",
            "Der Leistungszeitraum endet, bevor er beginnt.",
        );
        need(
            !self.lines.is_empty(),
            "lines",
            "Die Rechnung hat noch keine Position.",
        );
        for (i, l) in self.lines.iter().enumerate() {
            let n = i + 1;
            let mut need = |ok: bool, field: &str, message: String| {
                if !ok {
                    out.push(FieldProblem::new(format!("lines.{i}.{field}"), message));
                }
            };
            need(
                !l.name.is_empty(),
                "name",
                format!("In Position {n} fehlt die Bezeichnung."),
            );
            need(
                !l.quantity.is_zero(),
                "quantity",
                format!("In Position {n} fehlt die Menge."),
            );
            need(
                l.price >= Decimal::ZERO,
                "price",
                format!("Der Preis in Position {n} ist negativ. Bitte die Menge negativ eingeben."),
            );
            need(
                self.without_vat(&settings.company)
                    || [Decimal::from(19), Decimal::from(7)].contains(&l.vat_rate),
                "vat_rate",
                format!("Der Steuersatz in Position {n} muss 19 % oder 7 % sein."),
            );
        }
        out
    }

    fn without_vat(&self, company: &Company) -> bool {
        company.small_business || self.tax_free.is_some()
    }

    /// The VAT category of every line, and why there is no VAT.
    fn category(
        &self,
        company: &Company,
    ) -> (&'static str, Option<&'static str>, Option<&'static str>) {
        if company.small_business {
            return ("E", None, Some(SMALL_BUSINESS));
        }
        match self.tax_free {
            Some(t) => {
                let (category, code, text) = t.terms();
                (category, Some(code), Some(text))
            }
            None => ("S", None, None),
        }
    }

    /// The EN 16931 invoice of this draft.
    pub(crate) fn invoice(
        &self,
        settings: &Settings,
        number: &str,
        today: NaiveDate,
    ) -> m::Invoice {
        let date = self.date.unwrap_or(today);
        let due_date = self
            .payment_days
            .and_then(|n| date.checked_add_days(chrono::Days::new(n.into())));
        let c = &settings.company;
        let k = &self.customer;
        let (category, code, reason) = self.category(c);
        let no_vat = self.without_vat(c);
        let rate_of = |l: &DraftLine| {
            if no_vat {
                Decimal::ZERO
            } else {
                l.vat_rate.normalize()
            }
        };
        let lines: Vec<m::InvoiceLine> = self
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| m::InvoiceLine {
                id: (i + 1).to_string(),
                quantity: Some(l.quantity),
                unit_code: l.unit.clone(),
                net_amount: Some(cents(l.quantity * l.price)),
                price: m::PriceDetails {
                    net_price: Some(l.price),
                    ..Default::default()
                },
                vat: m::LineVat {
                    category_code: category.into(),
                    rate: Some(rate_of(l)),
                },
                item: m::Item {
                    name: l.name.clone(),
                    description: some(&l.description),
                    ..Default::default()
                },
                ..Default::default()
            })
            .collect();
        let mut by_rate: BTreeMap<Decimal, Decimal> = BTreeMap::new();
        for l in &lines {
            *by_rate.entry(l.vat.rate.unwrap_or_default()).or_default() +=
                l.net_amount.unwrap_or_default();
        }
        let vat_breakdown: Vec<m::VatBreakdown> = by_rate
            .iter()
            .rev()
            .map(|(rate, net)| m::VatBreakdown {
                taxable_amount: cents(*net),
                tax_amount: cents(net * rate / Decimal::ONE_HUNDRED),
                category_code: category.into(),
                rate: Some(*rate),
                exemption_reason: reason.map(Into::into),
                exemption_reason_code: code.map(Into::into),
                ..Default::default()
            })
            .collect();
        let net = cents(lines.iter().filter_map(|l| l.net_amount).sum());
        let vat = cents(vat_breakdown.iter().map(|v| v.tax_amount).sum());
        let email = |e: &str| some(e).map(|e| m::Identifier::with_scheme(e, EMAIL));
        let address = |street: &str, post_code: &str, city: &str, country: &str| m::PostalAddress {
            line1: some(street),
            post_code: some(post_code),
            city: some(city),
            country_code: country.to_owned(),
            ..Default::default()
        };
        let delivery = (self.delivery_date.is_some() || self.tax_free == Some(TaxFree::IntraEu))
            .then(|| m::Delivery {
                actual_delivery_date: self.delivery_date,
                // Where the goods went decides about the exemption.
                address: (self.tax_free == Some(TaxFree::IntraEu))
                    .then(|| address(&k.street, &k.post_code, &k.city, &k.country)),
                ..Default::default()
            });
        m::Invoice {
            number: number.into(),
            issue_date: date,
            type_code: "380".into(),
            currency_code: "EUR".into(),
            due_date,
            buyer_reference: some(&k.buyer_reference),
            purchase_order_reference: some(&self.order_reference),
            payment_terms: due_date
                .is_none()
                .then(|| "Sofort zahlbar ohne Abzug.".into()),
            notes: [some(&self.note), reason.map(Into::into)]
                .into_iter()
                .flatten()
                .map(|text| m::Note {
                    text,
                    ..Default::default()
                })
                .collect(),
            process: m::ProcessControl {
                business_process_type: Some(BILLING.into()),
                specification_identifier: self.format.specification().into(),
            },
            seller: m::Seller {
                name: c.name.clone(),
                // Without a VAT id the tax number is what identifies us.
                identifiers: some(&c.tax_number)
                    .filter(|_| c.vat_id.is_empty())
                    .map(m::Identifier::new)
                    .into_iter()
                    .collect(),
                vat_identifier: some(&c.vat_id),
                tax_registration_identifier: some(&c.tax_number),
                electronic_address: email(&c.email),
                address: Some(address(&c.street, &c.post_code, &c.city, &c.country)),
                contact: Some(m::Contact {
                    name: some(&c.contact_name),
                    department: None,
                    telephone: some(&c.phone),
                    email: some(&c.email),
                })
                .filter(|c| *c != m::Contact::default()),
                ..Default::default()
            },
            buyer: m::Buyer {
                name: k.name.clone(),
                vat_identifier: some(&k.vat_id),
                electronic_address: email(&k.email),
                address: Some(address(&k.street, &k.post_code, &k.city, &k.country)),
                contact: some(&k.contact).map(|name| m::Contact {
                    name: Some(name),
                    ..Default::default()
                }),
                ..Default::default()
            },
            delivery,
            invoicing_period: (self.period_start.is_some() || self.period_end.is_some()).then_some(
                m::Period {
                    start: self.period_start,
                    end: self.period_end,
                },
            ),
            payment_instructions: some(&c.iban).map(|iban| m::PaymentInstructions {
                means_code: "58".into(),
                remittance_information: some(number),
                credit_transfers: vec![m::CreditTransfer {
                    account_identifier: iban,
                    account_name: some(&c.name),
                    service_provider_identifier: some(&c.bic),
                }],
                ..Default::default()
            }),
            totals: m::DocumentTotals {
                line_net_total: Some(net),
                total_without_vat: net,
                vat_total: Some(vat),
                total_with_vat: net + vat,
                amount_due: net + vat,
                ..Default::default()
            },
            vat_breakdown,
            lines,
            ..Default::default()
        }
    }
}

/// The cancellation (Stornorechnung) of an issued invoice: the same content
/// as a credit note (type 381) that names the invoice it cancels and says
/// what to do. The first of the terms' lines stands out on the PDF.
pub(crate) fn cancellation(
    original: &m::Invoice,
    number: &str,
    today: NaiveDate,
    format: IssueFormat,
) -> m::Invoice {
    let mut i = original.clone();
    i.type_code = "381".into();
    i.number = number.into();
    i.issue_date = today;
    i.due_date = None;
    i.extended.payment_terms.clear();
    let cancels = format!(
        "Diese Stornorechnung hebt die Rechnung {} auf.",
        original.number
    );
    // Below zero the money went to the customer: nobody was asked to pay.
    i.payment_terms = Some(if original.totals.total_with_vat > Decimal::ZERO {
        format!(
            "Bitte nicht überweisen.\n{cancels}\nBereits gezahlte Beträge werden verrechnet oder erstattet."
        )
    } else {
        format!("{cancels}\nBereits ausgezahlte Beträge werden verrechnet.")
    });
    i.process.specification_identifier = format.specification().into();
    i.preceding_invoices = vec![m::PrecedingInvoice {
        reference: original.number.clone(),
        issue_date: Some(original.issue_date),
    }];
    if let Some(p) = &mut i.payment_instructions {
        p.remittance_information = some(number);
    }
    i
}

/// How invoice numbers look, and the counters.
///
/// The pattern takes `{JJJJ}` or `{JJ}` for the year, `{MM}` for the month
/// and `{N}`, `{NN}`, … for the running number with at least that many
/// digits. Counting starts again whenever the rest of the number changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Counters(BTreeMap<String, u32>);

/// The running-number token of a pattern: its byte range and digits.
fn token(pattern: &str) -> Option<(std::ops::Range<usize>, usize)> {
    let mut from = 0;
    while let Some(open) = pattern[from..].find('{').map(|i| i + from) {
        let close = pattern[open..].find('}')? + open;
        let inner = &pattern[open + 1..close];
        if !inner.is_empty() && inner.bytes().all(|b| b == b'N') {
            return Some((open..close + 1, inner.len()));
        }
        from = close + 1;
    }
    None
}

/// Whether a pattern makes usable numbers.
pub(crate) fn check_pattern(pattern: &str) -> Result<(), &'static str> {
    let Some((range, digits)) = token(pattern) else {
        return Err("In der Rechnungsnummer fehlt die laufende Nummer, z. B. {NNNN}.");
    };
    let mut rest = pattern.to_owned();
    rest.replace_range(range, "");
    for t in ["{JJJJ}", "{JJ}", "{MM}"] {
        rest = rest.replace(t, "2026");
    }
    if !rest
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-/".contains(c))
    {
        return Err(
            "Die Rechnungsnummer darf nur Buchstaben, Ziffern, - und / enthalten (dazu {JJJJ}, {JJ}, {MM} und {NNNN}).",
        );
    }
    // DATEV's Belegfeld 1 takes 36 characters.
    if rest.len() + digits.max(6) > 36 {
        return Err("Die Rechnungsnummer wird zu lang.");
    }
    Ok(())
}

/// The pattern with year and month filled in; the number token stays.
fn series(pattern: &str, date: NaiveDate) -> String {
    pattern
        .replace("{JJJJ}", &format!("{:04}", date.year()))
        .replace("{JJ}", &format!("{:02}", date.year() % 100))
        .replace("{MM}", &format!("{:02}", date.month()))
}

impl Counters {
    /// The next number for an invoice dated `date` that is not `used`, and
    /// its running number.
    pub fn next(&self, pattern: &str, date: NaiveDate, used: &BTreeSet<String>) -> (String, u32) {
        let series = series(pattern, date);
        let mut n = self.0.get(&series).copied().unwrap_or(1);
        let (range, digits) = token(&series).unwrap_or((series.len()..series.len(), 1));
        loop {
            let mut number = series.clone();
            number.replace_range(range.clone(), &format!("{n:0digits$}"));
            if !used.contains(&number) {
                return (number, n);
            }
            n += 1;
        }
    }

    /// Sets the next running number of the series of `date`.
    pub fn set(&mut self, pattern: &str, date: NaiveDate, next: u32) {
        self.0.insert(series(pattern, date), next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn numbers_count_per_series_and_skip_used_ones() {
        let mut c = Counters::default();
        let p = "RE-{JJJJ}-{NNNN}";
        let none = BTreeSet::new();
        assert_eq!(c.next(p, day("2026-12-31"), &none).0, "RE-2026-0001");
        c.set(p, day("2026-12-31"), 118);
        assert_eq!(c.next(p, day("2026-01-01"), &none).0, "RE-2026-0118");
        assert_eq!(c.next(p, day("2027-01-01"), &none).0, "RE-2027-0001");
        let used = ["RE-2026-0118".to_string(), "RE-2026-0119".into()].into();
        assert_eq!(c.next(p, day("2026-01-01"), &used).0, "RE-2026-0120");
        assert_eq!(c.next("{N}", day("2027-01-01"), &none).0, "1");
        assert_eq!(
            c.next("{JJ}{MM}/{NN}", day("2027-03-01"), &none).0,
            "2703/01"
        );
        for ok in [p, "{N}", "{JJ}{MM}/{NN}", "A{NNN}"] {
            assert!(check_pattern(ok).is_ok(), "{ok}");
        }
        for bad in ["", "RE", "RE {N}", "{N", "{X}-{N}", "ÄÖ-{N}"] {
            assert!(check_pattern(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn cents_round_half_away_from_zero() {
        for (a, b) in [("1.005", "1.01"), ("-1.005", "-1.01"), ("2", "2.00")] {
            assert_eq!(cents(a.parse().unwrap()).to_string(), b);
        }
    }
}
