//! What the owner enters once: the company, its bank account, the DATEV
//! numbers.

use accounting::ChartId;
use serde::{Deserialize, Serialize};

use crate::error::FieldProblem;

/// The settings of a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The own company: the seller of issued invoices, the buyer of received
    /// ones.
    pub company: Company,
    /// For the DATEV export.
    pub datev: Datev,
    /// How the numbers of issued invoices look: `{JJJJ}` or `{JJ}` is the
    /// year, `{MM}` the month, `{NNNN}` the running number with at least that
    /// many digits. Counting starts again when year or month change.
    pub invoice_number: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            company: Company::default(),
            datev: Datev::default(),
            invoice_number: "RE-{JJJJ}-{NNNN}".into(),
        }
    }
}

/// The own company. Empty strings mean: not entered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Company {
    /// Name as on invoices.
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
    /// Steuernummer.
    pub tax_number: String,
    /// The contact person XRechnung asks for.
    pub contact_name: String,
    /// Their telephone number.
    pub phone: String,
    /// Their e-mail address, also the company's electronic address.
    pub email: String,
    /// The account customers pay to.
    pub iban: String,
    /// Its BIC, optional within SEPA.
    pub bic: String,
    /// Kleinunternehmer, § 19 UStG: invoices without VAT.
    pub small_business: bool,
}

impl Default for Company {
    fn default() -> Self {
        Self {
            name: String::new(),
            street: String::new(),
            post_code: String::new(),
            city: String::new(),
            country: "DE".into(),
            vat_id: String::new(),
            tax_number: String::new(),
            contact_name: String::new(),
            phone: String::new(),
            email: String::new(),
            iban: String::new(),
            bic: String::new(),
            small_business: false,
        }
    }
}

/// The numbers the tax adviser gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Datev {
    /// Beraternummer.
    pub consultant: Option<u32>,
    /// Mandantennummer.
    pub client: Option<u32>,
    /// The month the fiscal year starts in, 1–12.
    pub fiscal_year_start: u32,
    /// The chart of accounts the tax adviser works with. Fixed once a month
    /// is handed over ([`crate::Workspace::chart_fixed`]).
    pub chart: ChartId,
}

impl Default for Datev {
    fn default() -> Self {
        Self {
            consultant: None,
            client: None,
            fiscal_year_start: 1,
            chart: ChartId::default(),
        }
    }
}

impl Settings {
    /// Trims the texts, normalises IBAN and VAT id, and reports what is
    /// wrong. Only the company name is needed; the rest may come later.
    pub fn check(&mut self) -> Vec<FieldProblem> {
        let mut problems = Vec::new();
        let c = &mut self.company;
        for text in [
            &mut c.name,
            &mut c.street,
            &mut c.post_code,
            &mut c.city,
            &mut c.country,
            &mut c.tax_number,
            &mut c.contact_name,
            &mut c.phone,
            &mut c.email,
        ] {
            *text = text.trim().to_owned();
        }
        c.vat_id = accounting::parties::normalize_vat_id(&c.vat_id);
        c.bic = accounting::parties::normalize_vat_id(&c.bic);
        c.country = c.country.to_ascii_uppercase();
        let mut bad = |field: &str, message: &str| {
            problems.push(FieldProblem::new(field, message));
        };
        if c.name.is_empty() {
            bad("company.name", "Der Firmenname fehlt.");
        }
        if c.country.len() != 2 || !c.country.bytes().all(|b| b.is_ascii_uppercase()) {
            bad("company.country", "Das Land muss ein Kürzel wie DE sein.");
        }
        let german = c.vat_id.strip_prefix("DE");
        if !c.vat_id.is_empty()
            && !german.is_some_and(|n| n.len() == 9 && n.bytes().all(|b| b.is_ascii_digit()))
        {
            bad(
                "company.vat_id",
                "Eine deutsche USt-IdNr. besteht aus DE und neun Ziffern.",
            );
        }
        if !c.iban.trim().is_empty() {
            match vault::doctype::normalise_iban(&c.iban) {
                Some(iban) => c.iban = iban,
                None => bad("company.iban", "Die IBAN ist nicht richtig."),
            }
        } else {
            c.iban.clear();
        }
        if !matches!(c.bic.len(), 0 | 8 | 11) {
            bad("company.bic", "Eine BIC hat 8 oder 11 Zeichen.");
        }
        if !c.email.is_empty() && !is_email(&c.email) {
            bad("company.email", "Die E-Mail-Adresse ist nicht richtig.");
        }
        let d = &self.datev;
        if d.consultant
            .is_some_and(|n| !(1001..=9_999_999).contains(&n))
        {
            bad(
                "datev.consultant",
                "Die Beraternummer liegt zwischen 1001 und 9999999.",
            );
        }
        if d.client.is_some_and(|n| !(1..=99_999).contains(&n)) {
            bad(
                "datev.client",
                "Die Mandantennummer liegt zwischen 1 und 99999.",
            );
        }
        if !(1..=12).contains(&d.fiscal_year_start) {
            bad(
                "datev.fiscal_year_start",
                "Das Wirtschaftsjahr muss in einem Monat von 1 bis 12 beginnen.",
            );
        }
        self.invoice_number = self.invoice_number.trim().to_owned();
        if let Err(message) = crate::drafts::check_pattern(&self.invoice_number) {
            bad("invoice_number", message);
        }
        problems
    }
}

pub(crate) fn is_email(s: &str) -> bool {
    !s.contains(char::is_whitespace)
        && s.split_once('@')
            .is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !b.contains('@'))
}
