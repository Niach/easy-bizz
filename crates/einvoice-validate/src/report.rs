//! The validation report: the format layer and the rule layer, kept apart.

use serde::{Deserialize, Serialize};

use crate::Syntax;

/// The result of validating one document against one profile.
///
/// The two layers are reported separately, as the German Federal Ministry of
/// Finance distinguishes them (BMF letters of 15 October 2025 and 2026):
///
/// - [`Report::format`]: is the file an e-invoice at all? Well-formed XML, a
///   recognised syntax (UN/CEFACT CII D16B, UBL 2.1 Invoice or `CreditNote`),
///   valid against its XML schema. A format error means the file is **not an
///   e-invoice**.
/// - [`Report::rules`]: the business rules of the profile (EN 16931 `BR-*`,
///   `BR-CO-*`, `BR-CL-*`, the syntax bindings `UBL-*`/`CII-*`, a CIUS such as
///   XRechnung `BR-DE-*`), each finding with its rule id and severity. A rule
///   violation is always a rule finding, never a format error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The overall verdict.
    pub verdict: Verdict,
    /// Layer 1: the format.
    pub format: FormatReport,
    /// Layer 2: the business rules. Not run when the format layer failed.
    pub rules: RulesReport,
    /// The profile the document was validated against.
    pub profile: ProfileInfo,
    /// The versions of the validator, its engine and every artefact of the profile.
    pub versions: Versions,
}

impl Report {
    /// The report on a document whose declared profile the country pack excludes as
    /// not an invoice: a format error of the kind
    /// [`FormatErrorKind::ExcludedProfile`], no rules run.
    #[must_use]
    pub fn excluded_profile(
        syntax: Syntax,
        profile: ProfileInfo,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            verdict: Verdict::NotAnEInvoice,
            format: FormatReport {
                ok: false,
                syntax: Some(syntax),
                errors: vec![FormatError {
                    kind: FormatErrorKind::ExcludedProfile,
                    message: reason.into(),
                    line: None,
                    column: None,
                    element: None,
                    code: None,
                }],
            },
            rules: RulesReport::not_run("the declared profile is not an e-invoice"),
            profile,
            versions: Versions {
                validator: format!("einvoice-validate {}", crate::VERSION),
                engine: crate::ENGINE.to_owned(),
                artefacts: Vec::new(),
            },
        }
    }

    /// Whether the document is accepted: a valid e-invoice of the profile, as the
    /// reference validator (KoSIT) would accept it.
    #[must_use]
    pub fn is_accepted(&self) -> bool {
        self.verdict.is_accepted()
    }
}

/// The overall verdict on a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// The format is valid and no rule finding has the level error.
    Valid,
    /// The format is valid, but at least one rule finding has the level error.
    RuleErrors,
    /// The format is valid, but the profile does not cover the document (no
    /// scenario of the profile matches its specification identifier, BT-24): a
    /// different CIUS or extension, such as Peppol BIS.
    NotCovered,
    /// A format error: the file is not an e-invoice.
    NotAnEInvoice,
    /// The rule engine could not finish (an internal limit or error); the
    /// document is not accepted.
    Undetermined,
}

impl Verdict {
    /// Whether this verdict accepts the document (only [`Verdict::Valid`]).
    #[must_use]
    pub const fn is_accepted(self) -> bool {
        matches!(self, Self::Valid)
    }

    /// `valid`, `rule-errors`, `not-covered`, `not-an-e-invoice` or `undetermined`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::RuleErrors => "rule-errors",
            Self::NotCovered => "not-covered",
            Self::NotAnEInvoice => "not-an-e-invoice",
            Self::Undetermined => "undetermined",
        }
    }
}

/// Layer 1: whether the file is an e-invoice in format terms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatReport {
    /// No format error.
    pub ok: bool,
    /// The syntax recognised from the root element, if any.
    pub syntax: Option<Syntax>,
    /// The format errors, in document order; empty when `ok`.
    pub errors: Vec<FormatError>,
}

/// One format error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatError {
    /// What kind of error.
    pub kind: FormatErrorKind,
    /// The explanation.
    pub message: String,
    /// 1-based line, when known.
    pub line: Option<u32>,
    /// 1-based column, when known.
    pub column: Option<u32>,
    /// The element concerned, in Clark notation (`{namespace}local`), for schema
    /// errors.
    pub element: Option<String>,
    /// The schema error code (`missing-element`, `invalid-value`, ...), for schema
    /// errors.
    pub code: Option<String>,
}

/// The kind of a format error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FormatErrorKind {
    /// The bytes are not text in an encoding the validator reads (UTF-8, UTF-16,
    /// US-ASCII, ISO-8859-1, ISO-8859-15, windows-1252), or disagree with the XML
    /// declaration.
    Encoding,
    /// The text is not well-formed, namespace-well-formed XML, has a document type
    /// declaration, or is nested too deep.
    NotWellFormed,
    /// The root element is not an e-invoice syntax this validator knows (CII
    /// `CrossIndustryInvoice`, UBL `Invoice` or `CreditNote`).
    UnknownSyntax,
    /// The syntax is known, but the profile does not support it.
    UnsupportedSyntax,
    /// The document is not valid against the XML schema of its syntax.
    Schema,
    /// The document declares a profile that the country pack excludes: by its own
    /// specification not an invoice, such as ZUGFeRD MINIMUM and BASIC WL.
    ExcludedProfile,
    /// The document needs an XML schema feature the validator does not implement;
    /// refused rather than answered wrongly.
    Unsupported,
}

/// Layer 2: the business rules of the profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesReport {
    /// Whether the rules ran and what they found.
    pub status: RulesStatus,
    /// The scenario of the profile the document matched (KoSIT scenario name).
    pub scenario: Option<String>,
    /// Why the rules did not run or did not finish, if so.
    pub detail: Option<String>,
    /// Every failed assert and successful report, in the order the stylesheets
    /// wrote them.
    pub findings: Vec<Finding>,
}

impl RulesReport {
    pub(crate) fn not_run(detail: impl Into<String>) -> Self {
        Self {
            status: RulesStatus::NotRun,
            scenario: None,
            detail: Some(detail.into()),
            findings: Vec::new(),
        }
    }

    /// The distinct rule ids of the findings, sorted.
    #[must_use]
    pub fn rule_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .findings
            .iter()
            .filter_map(|f| f.rule_id.as_deref())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// The number of findings with the given level.
    #[must_use]
    pub fn count(&self, level: Level) -> usize {
        self.findings.iter().filter(|f| f.level == level).count()
    }
}

/// Whether the rule layer ran, and its outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RulesStatus {
    /// The rules ran; no finding has the level error.
    Passed,
    /// The rules ran; at least one finding has the level error.
    Failed,
    /// The rules did not run, because the format layer failed.
    NotRun,
    /// The rules did not run: no scenario of the profile matches the document.
    NoScenario,
    /// The rule engine stopped (an internal limit or error); see `detail`.
    Error,
}

/// One rule finding: a failed Schematron assert or a successful report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// The rule id (`BR-16`, `BR-DE-15`, `UBL-CR-646`), if the rule has one.
    pub rule_id: Option<String>,
    /// The severity as the Schematron defines it (its `flag`).
    pub severity: Severity,
    /// The Schematron `flag` as written, if any.
    pub flag: Option<String>,
    /// The level the profile gives the finding: the Schematron severity unless the
    /// profile overrides it for this rule id (KoSIT `customLevel`). Only `error`
    /// rejects the document.
    pub level: Level,
    /// The message, whitespace normalised.
    pub message: String,
    /// The XPath of the node concerned, as the stylesheet writes it.
    pub location: String,
    /// The XPath test of the rule.
    pub test: String,
    /// Failed assert or successful report.
    pub kind: FindingKind,
    /// The stylesheet that reported it (`EN16931-UBL`, `XRechnung-CII`, ...).
    pub artefact: String,
}

/// The severity of a rule as its Schematron defines it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Severity {
    /// `flag="fatal"`.
    Fatal,
    /// `flag="error"`, or a failed assert without a flag.
    Error,
    /// `flag="warning"`.
    Warning,
    /// `flag="information"` (or `info`), or a successful report without a flag.
    Information,
}

impl Severity {
    pub(crate) fn from_flag(flag: Option<&str>, assert: bool) -> Self {
        match flag.map(str::to_ascii_lowercase).as_deref() {
            Some("fatal") => Self::Fatal,
            Some("warning" | "warn") => Self::Warning,
            Some("information" | "info") => Self::Information,
            Some(_) => Self::Error,
            None if assert => Self::Error,
            None => Self::Information,
        }
    }
}

/// The level of a finding in the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    /// Rejects the document.
    Error,
    /// Reported; the document is still accepted.
    Warning,
    /// Reported; the document is still accepted.
    Information,
}

/// What a finding is in the Schematron report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindingKind {
    /// `svrl:failed-assert`.
    FailedAssert,
    /// `svrl:successful-report`.
    SuccessfulReport,
}

/// The profile a report was made with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileInfo {
    /// The profile id (`xrechnung-3.0.2`).
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its version.
    pub version: String,
}

/// The versions a report was made with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versions {
    /// `einvoice-validate` and its version.
    pub validator: String,
    /// The XSLT/XPath/XSD engine and its version.
    pub engine: String,
    /// Every artefact of the profile.
    pub artefacts: Vec<Artefact>,
}

/// An official artefact a profile is made of (Schematron, XML schema, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artefact {
    /// What it is (`CEN EN 16931 validation artefacts (UBL)`).
    pub name: String,
    /// Its version (`1.3.16`).
    pub version: String,
    /// Its licence, as an SPDX expression (`EUPL-1.2`).
    pub licence: String,
    /// Where it comes from (URL).
    pub source: String,
}
