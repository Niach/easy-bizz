//! What a file is: an e-invoice, readable but not an e-invoice, or neither.

use einvoice::{Detected, FormatError, Invoice, Profile, ZugferdProfile};
use vault::{FieldValue, Fields};

use crate::zugferd::ZugferdPort;

/// The container a file came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    Xml,
    Pdf,
}

impl Container {
    pub fn media_type(self) -> &'static str {
        match self {
            Container::Xml => "application/xml",
            Container::Pdf => "application/pdf",
        }
    }
}

/// A file that can be read. Whether its XML is valid is the check's job.
#[derive(Debug, Clone)]
pub(crate) struct Reading {
    pub container: Container,
    /// The invoice XML as UTF-8, if the file has one.
    pub xml: Option<Vec<u8>>,
    /// Syntax and profile of the XML.
    pub detected: Option<Detected>,
    /// Its content, as far as the model can hold it.
    pub invoice: Option<Invoice>,
    /// Why the file cannot be an e-invoice, in German; `None` if it claims to
    /// be one.
    pub problem: Option<Problem>,
}

/// A problem in German, with the technical original.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Problem {
    pub text: String,
    pub original: String,
}

impl Problem {
    fn new(text: impl Into<String>, original: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            original: original.into(),
        }
    }
}

fn describe(e: &FormatError) -> Problem {
    let text = match e {
        FormatError::NotXml { .. } => {
            "Die Datei ist keine lesbare Rechnung (weder PDF noch gültiges XML).".to_string()
        }
        FormatError::UnknownRoot { .. } => {
            "Die Datei ist zwar XML, enthält aber keine Rechnung.".to_string()
        }
        FormatError::UnsupportedSyntax(_) => {
            "Die Rechnung hat das veraltete Format ZUGFeRD 1.0. Bitte beim Absender eine aktuelle E-Rechnung anfordern.".to_string()
        }
        FormatError::MissingElement { .. } => {
            "In der Rechnungsdatei fehlt eine Pflichtangabe, ohne die sie keine E-Rechnung ist."
                .to_string()
        }
        FormatError::InvalidValue { value, .. } => {
            format!("Die Rechnungsdatei enthält einen Wert, der nicht lesbar ist: „{value}“.")
        }
        _ => "Die Rechnungsdatei hat einen Formatfehler.".to_string(),
    };
    Problem::new(text, e.to_string())
}

impl Reading {
    /// Reads a file; `Err` if nothing can be done with it.
    pub fn of(bytes: &[u8], zugferd: &dyn ZugferdPort) -> Result<Self, Problem> {
        // Some writers put a few bytes before the PDF header.
        let head = &bytes[..bytes.len().min(1024)];
        if head.windows(5).any(|w| w == b"%PDF-") {
            return Ok(Self::pdf(bytes, zugferd));
        }
        Self::xml(bytes)
    }

    fn pdf(bytes: &[u8], zugferd: &dyn ZugferdPort) -> Self {
        let plain = |problem| Self {
            container: Container::Pdf,
            xml: None,
            detected: None,
            invoice: None,
            problem: Some(problem),
        };
        match zugferd.extract(bytes) {
            Ok(Some(xml)) => match Self::xml(&xml) {
                Ok(r) => Self {
                    container: Container::Pdf,
                    ..r
                },
                Err(p) => plain(Problem::new(
                    "Die PDF enthält Rechnungsdaten, aber sie sind nicht lesbar.",
                    p.original,
                )),
            },
            Ok(None) => plain(Problem::new(
                "Das ist eine normale PDF ohne E-Rechnung.",
                "no embedded invoice XML",
            )),
            Err(e) => plain(Problem::new(
                "Die PDF ließ sich nicht auf eine E-Rechnung prüfen (beschädigt oder geschützt).",
                e,
            )),
        }
    }

    fn xml(bytes: &[u8]) -> Result<Self, Problem> {
        let text = einvoice_validate::decode(bytes).map_err(|e| {
            Problem::new(
                "Die Datei ist keine lesbare Rechnung (weder PDF noch gültiges XML).",
                e.message,
            )
        })?;
        // Recoded to UTF-8, the declaration would name the wrong encoding.
        let xml = match text.trim_start_matches('\u{feff}') {
            same if same.as_bytes() == bytes => same,
            recoded if recoded.starts_with("<?xml") => {
                recoded.split_once("?>").map_or(recoded, |(_, rest)| rest)
            }
            recoded => recoded,
        }
        .as_bytes()
        .to_vec();
        let detected = match einvoice::detect(&xml) {
            Ok(d) => d,
            // An invoice root without a readable BT-24: an invoice of sorts.
            Err(e @ (FormatError::MissingElement { .. } | FormatError::InvalidValue { .. })) => {
                return Ok(Self {
                    container: Container::Xml,
                    xml: Some(xml),
                    detected: None,
                    invoice: None,
                    problem: Some(describe(&e)),
                });
            }
            Err(e) => return Err(describe(&e)),
        };
        let (invoice, mut problem) = match einvoice::read(&xml) {
            Ok(doc) => (Some(doc.invoice), None),
            Err(e) => (None, Some(describe(&e))),
        };
        if !detected.is_e_invoice_under_14_ustg() {
            problem = Some(Problem::new(
                format!(
                    "Das Profil {} enthält nur Buchungsdaten und gilt nicht als E-Rechnung.",
                    format_label(&detected.profile, Container::Xml)
                ),
                detected.specification_identifier.clone(),
            ));
        }
        Ok(Self {
            container: Container::Xml,
            xml: Some(xml),
            detected: Some(detected),
            invoice,
            problem,
        })
    }
}

/// The name of a profile as invoices are called in Germany.
pub(crate) fn format_label(profile: &Profile, container: Container) -> String {
    match profile {
        // Plain EN 16931 is a ZUGFeRD profile only inside a PDF.
        Profile::Zugferd(ZugferdProfile::En16931) if container == Container::Xml => {
            "EN 16931".into()
        }
        Profile::XRechnung { version, .. } => format!("XRechnung {version}"),
        Profile::Zugferd(p) => match p {
            ZugferdProfile::Minimum => "ZUGFeRD MINIMUM",
            ZugferdProfile::BasicWl => "ZUGFeRD BASIC WL",
            ZugferdProfile::Basic => "ZUGFeRD BASIC",
            ZugferdProfile::En16931 => "ZUGFeRD EN 16931",
            ZugferdProfile::Extended => "ZUGFeRD EXTENDED",
        }
        .into(),
        Profile::PeppolBis3 => "Peppol BIS 3.0".into(),
        Profile::En16931 => "EN 16931".into(),
        Profile::Other(id) => id.clone(),
        _ => "Unbekannt".into(),
    }
}

/// The profile of a stored document: its `format` field, which the pipeline
/// sets only when the file is valid in format terms.
pub(crate) fn stored_profile(fields: &Fields) -> Option<Profile> {
    let Some(FieldValue::String(id)) = fields.get("format") else {
        return None;
    };
    // CII and UBL share no identifier but plain EN 16931, which is called
    // ZUGFeRD only in CII; the label is the same standard either way.
    Some(Profile::from_specification_identifier(
        id,
        einvoice::Format::Cii,
    ))
}
