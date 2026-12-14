//! Made-up data behind the screens, for screenshots and tests only: it is
//! not part of the app.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::NaiveDate;
use easy_bizz_desktop::backend::{
    Backend, Check, InvoiceRow, Month, NewInvoice, PostingRow, Result, Settings, UserError,
};

pub struct Demo {
    invoices: Mutex<Vec<InvoiceRow>>,
    settings: Mutex<Settings>,
}

fn day(text: &str) -> NaiveDate {
    text.parse().expect("a date")
}

fn invoice(line: (&str, &str, &str, &str, Option<&str>, Check)) -> InvoiceRow {
    let (party, number, date, due, total, check) = line;
    InvoiceRow {
        id: number.into(),
        party: party.into(),
        number: number.into(),
        date: Some(day(date)),
        due: (!due.is_empty()).then(|| day(due)),
        total: total.map(|t| t.parse().expect("an amount")),
        check,
    }
}

impl Demo {
    pub fn new() -> Self {
        let invoices = [
            (
                "Stadtwerke Musterstadt",
                "2027-004812",
                "2027-01-28",
                "2027-02-11",
                Some("1273.82"),
                Check::Notes,
            ),
            (
                "Bürobedarf Beispiel KG",
                "RE-88123",
                "2027-01-27",
                "2027-02-10",
                Some("342.17"),
                Check::Valid,
            ),
            (
                "Telefon und Netz AG",
                "9000 1234 5678",
                "2027-01-26",
                "2027-02-09",
                Some("89.90"),
                Check::Valid,
            ),
            (
                "Malerbetrieb Muster",
                "R-2027-017",
                "2027-01-23",
                "2027-02-06",
                Some("2150.00"),
                Check::Invalid,
            ),
            (
                "Onlinehandel Beispiel",
                "DE7Q1-2027",
                "2027-01-19",
                "",
                None,
                Check::NoData,
            ),
        ];
        Demo {
            invoices: Mutex::new(invoices.into_iter().map(invoice).collect()),
            settings: Mutex::new(Settings {
                company: "Muster GmbH".into(),
                vat_id: "DE123456789".into(),
                iban: "DE02 1203 0000 0000 2020 51".into(),
                advisor_number: "1001".into(),
                client_number: "456".into(),
            }),
        }
    }

    /// A fresh installation.
    pub fn empty() -> Self {
        Demo {
            invoices: Mutex::default(),
            settings: Mutex::default(),
        }
    }
}

impl Backend for Demo {
    fn invoices(&self) -> Result<Vec<InvoiceRow>> {
        Ok(self.invoices.lock().unwrap().clone())
    }

    /// Takes XML and PDF files, refuses the rest.
    fn import(&self, files: &[PathBuf]) -> Result<usize> {
        let mut invoices = self.invoices.lock().unwrap();
        for file in files {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if !name.ends_with(".xml") && !name.ends_with(".pdf") {
                return Err(
                    UserError::new(format!("„{name}“ konnte nicht importiert werden."))
                        .detail("Unterstützt werden XRechnung (XML), ZUGFeRD und PDF."),
                );
            }
            invoices.insert(
                0,
                InvoiceRow {
                    id: name.to_string(),
                    party: "Neuer Absender".into(),
                    number: name.to_string(),
                    date: Some(day("2027-01-29")),
                    due: None,
                    total: None,
                    check: Check::Valid,
                },
            );
        }
        Ok(files.len())
    }

    fn create_invoice(&self, new: &NewInvoice) -> Result<String> {
        let number = "RE-2027-001".to_string();
        self.invoices.lock().unwrap().insert(
            0,
            InvoiceRow {
                id: number.clone(),
                party: new.customer.clone(),
                number: number.clone(),
                date: Some(new.date),
                due: None,
                total: Some(new.net),
                check: Check::Valid,
            },
        );
        Ok(number)
    }

    fn months(&self) -> Result<Vec<String>> {
        if self.invoices.lock().unwrap().is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec!["2027-01".into(), "2026-12".into()])
    }

    fn month(&self, id: &str) -> Result<Month> {
        let lines: &[(&str, &str, &str, &str, &str)] = if id == "2027-01" {
            &[
                (
                    "2027-01-28",
                    "Stadtwerke Musterstadt, Strom",
                    "6325",
                    "70001",
                    "1273.82",
                ),
                (
                    "2027-01-27",
                    "Bürobedarf Beispiel KG",
                    "4930",
                    "70002",
                    "342.17",
                ),
                (
                    "2027-01-26",
                    "Telefon und Netz AG",
                    "4920",
                    "70003",
                    "89.90",
                ),
                ("2027-01-25", "Tageseinnahmen", "1000", "8400", "1846.50"),
            ]
        } else {
            &[("2026-12-30", "Tageseinnahmen", "1000", "8400", "2210.00")]
        };
        let postings = lines.iter().map(|(date, text, account, contra, amount)| {
            let (text, amount) = (text.to_string(), amount.parse().expect("an amount"));
            PostingRow {
                id: format!("{date} {account}"),
                date: day(date),
                text,
                account: account.to_string(),
                contra_account: contra.to_string(),
                amount,
            }
        });
        Ok(Month {
            id: id.into(),
            postings: postings.collect(),
        })
    }

    fn export_datev(&self, month: &str, folder: &Path) -> Result<PathBuf> {
        Ok(folder.join(format!("DATEV_{month}.zip")))
    }

    fn settings(&self) -> Result<Settings> {
        Ok(self.settings.lock().unwrap().clone())
    }

    fn save_settings(&self, settings: &Settings) -> Result<()> {
        *self.settings.lock().unwrap() = settings.clone();
        Ok(())
    }
}
