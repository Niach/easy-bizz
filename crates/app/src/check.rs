//! The check result as the shell shows it: is the file an e-invoice at all
//! (format), and which business rules does it break, each with its rule id, a
//! German sentence and the original text.

use std::sync::OnceLock;

use einvoice_validate::{FormatErrorKind, Level, Report, RulesStatus, Verdict as Checked};
use serde::{Deserialize, Serialize};

use crate::reading::{Reading, format_label};

/// The result in one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// An e-invoice without errors.
    Ok,
    /// An e-invoice that breaks business rules. It stays an e-invoice.
    RuleErrors,
    /// An e-invoice in format terms; its rules could not be checked.
    RulesNotChecked,
    /// Not an e-invoice: a plain PDF, a booking aid, or a format error.
    NotEInvoice,
}

/// How much a rule finding matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingLevel {
    /// The invoice breaks the rule.
    Error,
    /// Worth a look.
    Warning,
    /// For information.
    Info,
}

/// The check result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    /// The result in one word.
    pub verdict: Verdict,
    /// The result in one German sentence.
    pub summary: String,
    /// What the file claims to be (`XRechnung 3.0`), if it says so.
    pub format: Option<String>,
    /// Why it is not an e-invoice. Empty for an e-invoice.
    pub format_errors: Vec<FormatProblem>,
    /// Broken rules, errors first. Never a reason not to be an e-invoice.
    pub rule_findings: Vec<RuleFinding>,
}

impl CheckResult {
    /// Whether the file is an e-invoice in format terms.
    #[must_use]
    pub fn is_e_invoice(&self) -> bool {
        self.verdict != Verdict::NotEInvoice
    }

    /// The findings that are errors.
    pub fn rule_errors(&self) -> impl Iterator<Item = &RuleFinding> {
        self.rule_findings
            .iter()
            .filter(|f| f.level == FindingLevel::Error)
    }
}

/// A reason why a file is not an e-invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatProblem {
    /// In German.
    pub text: String,
    /// The technical message.
    pub original: String,
    /// The line in the XML, if known.
    pub line: Option<u32>,
}

/// A broken business rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleFinding {
    /// The rule (`BR-DE-15`), if it has an id.
    pub rule_id: Option<String>,
    /// Error, warning or information.
    pub level: FindingLevel,
    /// What is wrong, in German.
    pub text: String,
    /// The rule's own message.
    pub original: String,
    /// The invoice line concerned, counted from 1.
    pub position: Option<u32>,
    /// Where in the XML (XPath).
    pub location: String,
}

const RULES: &str = include_str!("../data/rules_de.tsv");

fn rules() -> &'static std::collections::BTreeMap<&'static str, &'static str> {
    static R: OnceLock<std::collections::BTreeMap<&str, &str>> = OnceLock::new();
    R.get_or_init(|| RULES.lines().filter_map(|l| l.split_once('\t')).collect())
}

/// The names of the VAT categories in rule ids (`BR-AE-08`).
const CATEGORIES: &[(&str, &str)] = &[
    ("S", "Umsatz mit normalem Steuersatz"),
    ("Z", "Umsatz mit Nullsteuersatz"),
    ("E", "steuerfreier Umsatz"),
    ("AE", "Umkehr der Steuerschuld (§ 13b UStG)"),
    ("IC", "steuerfreie Lieferung ins EU-Ausland"),
    ("G", "steuerfreie Ausfuhr"),
    ("O", "nicht steuerbarer Umsatz"),
    ("AF", "Umsatz auf den Kanarischen Inseln"),
    ("AG", "Umsatz in Ceuta oder Melilla"),
];

fn category_rule(id: &str) -> Option<String> {
    let (category, number) = id.strip_prefix("BR-")?.split_once('-')?;
    let name = CATEGORIES.iter().find(|(c, _)| *c == category)?.1;
    let what = match number.parse::<u32>().ok()? {
        1 => "Die Aufstellung der Umsatzsteuer enthält diese Steuerart nicht genau einmal.",
        2..=4 if category == "O" => {
            "Bei dieser Steuerart darf keine USt-IdNr. auf der Rechnung stehen."
        }
        2..=4 if matches!(category, "AE" | "IC") => {
            "Die USt-IdNr. von Verkäufer oder Käufer fehlt."
        }
        2..=4 => "Die Steuernummer oder USt-IdNr. des Verkäufers fehlt.",
        5..=7 if category == "S" => "Der Steuersatz muss größer als null sein.",
        5..=7 if category == "O" => "Es darf kein Steuersatz angegeben sein.",
        5..=7 if matches!(category, "AF" | "AG") => "Der Steuersatz ist nicht erlaubt.",
        5..=7 => "Der Steuersatz muss 0 % sein.",
        8 => "Der Nettobetrag in der Aufstellung der Umsatzsteuer ist falsch berechnet.",
        9 => "Der Steuerbetrag ist falsch berechnet.",
        10 if matches!(category, "S" | "Z" | "AF" | "AG") => {
            "Es ist ein Grund für eine Steuerbefreiung angegeben, obwohl keine vorliegt."
        }
        10 => "Der Grund, warum keine Umsatzsteuer berechnet wird, fehlt.",
        11..=14 if category == "O" => {
            "Diese Steuerart darf nicht mit anderen auf einer Rechnung stehen."
        }
        _ => return None,
    };
    Some(format!("{what} Es geht um: {name}."))
}

/// The German sentence for a rule.
pub(crate) fn rule_text(id: Option<&str>) -> String {
    let Some(id) = id else {
        return "Eine Vorgabe für E-Rechnungen ist nicht eingehalten.".into();
    };
    if let Some(text) = rules().get(id) {
        return (*text).to_string();
    }
    if let Some(text) = category_rule(id) {
        return text;
    }
    if id.starts_with("BR-DEC-") {
        return "Ein Betrag hat mehr als zwei Nachkommastellen.".into();
    }
    if id.starts_with("BR-CL-") {
        return "Ein Schlüssel in der Rechnung steht nicht in der amtlichen Liste.".into();
    }
    if id.starts_with("UBL-") || id.starts_with("CII-") {
        return "Die Datei enthält eine Angabe, die der Standard so nicht vorsieht. Für den Inhalt der Rechnung ist das meist ohne Bedeutung.".into();
    }
    format!("Eine Vorgabe für E-Rechnungen ist nicht eingehalten (Regel {id}).")
}

/// The invoice line a finding's XPath points into.
fn position(location: &str) -> Option<u32> {
    const LINES: [&str; 3] = [
        "IncludedSupplyChainTradeLineItem",
        "InvoiceLine",
        "CreditNoteLine",
    ];
    // Predicates may hold namespace URIs with slashes: cut at brackets.
    let at = LINES
        .iter()
        .filter_map(|l| location.find(l).map(|i| i + l.len()))
        .min()?;
    let mut rest = &location[at..];
    let mut last = None;
    while let Some(inner) = rest.strip_prefix('[') {
        let end = inner.find(']')?;
        last = inner[..end].trim().parse().ok().or(last);
        rest = &inner[end + 1..];
    }
    last
}

/// The CII schema wants the delivery element, also when there is nothing to
/// say in it: an invoice for a period has no day of delivery. XRechnung's
/// rule against empty elements makes this exception, Factur-X's forgets it.
fn needless(rule_id: Option<&str>, location: &str) -> bool {
    let Some((_, mut rest)) = location.rsplit_once(":ApplicableHeaderTradeDelivery") else {
        return false;
    };
    while let Some(end) = rest.strip_prefix('[').and_then(|r| r.find(']')) {
        rest = &rest[end + 2..];
    }
    rule_id == Some("PEPPOL-EN16931-R008") && rest.is_empty()
}

fn format_text(kind: FormatErrorKind) -> &'static str {
    match kind {
        FormatErrorKind::Encoding => "Die Zeichen in der Rechnungsdatei sind nicht lesbar.",
        FormatErrorKind::NotWellFormed => {
            "Die Rechnungsdatei ist beschädigt oder nicht vollständig."
        }
        FormatErrorKind::UnknownSyntax | FormatErrorKind::UnsupportedSyntax => {
            "Die Datei hat kein Format, das als E-Rechnung gilt."
        }
        FormatErrorKind::Schema => {
            "Der Aufbau der Rechnungsdatei entspricht nicht dem vorgeschriebenen Format."
        }
        FormatErrorKind::ExcludedProfile => {
            "Das Profil enthält nur Buchungsdaten und gilt nicht als E-Rechnung."
        }
        FormatErrorKind::Unsupported => "Der Aufbau der Rechnungsdatei ließ sich nicht prüfen.",
    }
}

const NOT_E_INVOICE: &str = "Das ist keine E-Rechnung.";

/// Checks a file that was read.
pub(crate) fn check(reading: &Reading) -> CheckResult {
    let format = reading
        .detected
        .as_ref()
        .map(|d| format_label(&d.profile, reading.container));
    let mut result = match &reading.xml {
        Some(xml) => from_report(&intake::bundled::validator().validate(xml)),
        None => CheckResult {
            verdict: Verdict::NotEInvoice,
            summary: String::new(),
            format: None,
            format_errors: Vec::new(),
            rule_findings: Vec::new(),
        },
    };
    result.format = format;
    if let Some(p) = &reading.problem {
        result.verdict = Verdict::NotEInvoice;
        result.summary = format!("{NOT_E_INVOICE} {}", p.text);
        // The profile's rules say nothing about a file that is not one.
        result.rule_findings.clear();
        result.format_errors.insert(
            0,
            FormatProblem {
                text: p.text.clone(),
                original: p.original.clone(),
                line: None,
            },
        );
    }
    result
}

/// The result for the XML of an invoice we wrote or received.
pub(crate) fn from_report(report: &Report) -> CheckResult {
    let format_errors: Vec<FormatProblem> = report
        .format
        .errors
        .iter()
        .map(|e| FormatProblem {
            text: format_text(e.kind).into(),
            original: match &e.element {
                Some(el) => format!("{} ({el})", e.message),
                None => e.message.clone(),
            },
            line: e.line,
        })
        .collect();
    let mut rule_findings: Vec<RuleFinding> = report
        .rules
        .findings
        .iter()
        .filter(|f| !needless(f.rule_id.as_deref(), &f.location))
        .map(|f| RuleFinding {
            rule_id: f.rule_id.clone(),
            level: match f.level {
                Level::Error => FindingLevel::Error,
                Level::Warning => FindingLevel::Warning,
                Level::Information => FindingLevel::Info,
            },
            text: rule_text(f.rule_id.as_deref()),
            original: f.message.clone(),
            position: position(&f.location),
            location: f.location.clone(),
        })
        .collect();
    rule_findings.sort_by_key(|f| f.level);
    let errors = rule_findings
        .iter()
        .filter(|f| f.level == FindingLevel::Error)
        .count();
    let (verdict, summary) = match (report.verdict, report.rules.status) {
        (Checked::NotAnEInvoice, _) => (
            Verdict::NotEInvoice,
            format!("{NOT_E_INVOICE} Die Datei hat Formatfehler."),
        ),
        (Checked::Valid, _) => (Verdict::Ok, "Das ist eine gültige E-Rechnung.".to_string()),
        (Checked::RuleErrors, _) => (
            Verdict::RuleErrors,
            format!(
                "Das ist eine E-Rechnung, aber {}.",
                if errors == 1 {
                    "eine Angabe verstößt gegen die Regeln".into()
                } else {
                    format!("{errors} Angaben verstoßen gegen die Regeln")
                }
            ),
        ),
        (Checked::NotCovered, _) | (Checked::Undetermined, RulesStatus::NoScenario) => (
            Verdict::RulesNotChecked,
            "Das ist eine E-Rechnung. Für dieses Profil werden die Regeln noch nicht geprüft."
                .into(),
        ),
        (Checked::Undetermined, _) => (
            Verdict::RulesNotChecked,
            "Das ist eine E-Rechnung. Die Regeln konnten nicht vollständig geprüft werden.".into(),
        ),
    };
    CheckResult {
        verdict,
        summary,
        format: None,
        format_errors,
        rule_findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_line_is_one_german_sentence() {
        let mut seen = std::collections::BTreeSet::new();
        for line in RULES.lines() {
            let (id, text) = line.split_once('\t').expect(line);
            assert!(seen.insert(id), "{id} twice");
            assert!(text.ends_with(['.', ')']), "{id}: {text}");
        }
        assert!(rule_text(Some("BR-DE-15")).contains("Leitweg-ID"));
        assert!(rule_text(Some("BR-S-08")).contains("falsch berechnet"));
        assert!(rule_text(Some("BR-XY-1")).contains("BR-XY-1"));
        assert!(rule_text(Some("CII-SR-439")).contains("ohne Bedeutung"));
    }

    #[test]
    fn only_the_delivery_element_itself_may_be_empty() {
        let id = Some("PEPPOL-EN16931-R008");
        let at = "/*:CrossIndustryInvoice[namespace-uri()='urn:x'][1]/*:ApplicableHeaderTradeDelivery[namespace-uri()='urn:x'][1]";
        assert!(needless(id, at));
        assert!(!needless(id, &format!("{at}/*:ShipToTradeParty[1]")));
        assert!(!needless(Some("BR-CO-10"), at));
        assert!(!needless(id, "/*:CrossIndustryInvoice[1]"));
    }

    #[test]
    fn positions_from_xpaths() {
        let cii = "/*:CrossIndustryInvoice[namespace-uri()='urn:x'][1]/*:SupplyChainTradeTransaction[namespace-uri()='urn:x'][1]/*:IncludedSupplyChainTradeLineItem[namespace-uri()='urn:y'][3]/*:SpecifiedLineTradeAgreement[1]";
        assert_eq!(position(cii), Some(3));
        assert_eq!(
            position("/ubl:Invoice[1]/cac:InvoiceLine[12]/cac:Item[1]"),
            Some(12)
        );
        assert_eq!(position("/ubl:Invoice[1]"), None);
    }
}
