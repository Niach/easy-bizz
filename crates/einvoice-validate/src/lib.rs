//! Two-layer e-invoice validation for easy-bizz.
//!
//! A [`Validator`] is built once from a profile ([`ProfileSource`]: data a
//! country pack such as `pack-de` provides) and validates any number of
//! documents, given as XML bytes. It does not depend on the invoice model: it
//! works on the document as the official artefacts do.
//!
//! Every [`Report`] keeps two layers apart, as the German Federal Ministry of
//! Finance does in its letters of 15 October 2025 and 2026 on e-invoicing:
//!
//! 1. **Format** ([`Report::format`]): the bytes decode, the XML is well-formed,
//!    the root element is a known syntax (UN/CEFACT CII D16B, UBL 2.1 Invoice or
//!    `CreditNote`) and the document is valid against the XML schema of that
//!    syntax (the profile's schema files). A format error means the file is not
//!    an e-invoice ([`Verdict::NotAnEInvoice`]); the rules are then not run, as
//!    the KoSIT validator does not run them on a schema-invalid document.
//! 2. **Business rules** ([`Report::rules`]): the official compiled Schematron
//!    of the profile (EN 16931 and its CII/UBL syntax bindings, a CIUS such as
//!    XRechnung), selected by the profile's scenarios exactly as the KoSIT
//!    validator selects them, each finding with its rule id, its Schematron
//!    severity, the level the profile gives it, its message and its XPath
//!    location. A rule violation is a finding, never a format error.
//!
//! The rules run on [einvoice-validator](https://crates.io/crates/einvoice-validator),
//! a pure-Rust XSLT 2.0 / XPath 2.0 engine that executes the official compiled
//! stylesheets with the behaviour of Saxon-HE: no JVM, no C library. `pack-de`
//! proves parity with the KoSIT validator on the official fixtures.

mod identify;
mod report;
mod syntax;

use std::borrow::Cow;
use std::fmt;

pub use identify::{Identity, identify};
pub use report::{
    Artefact, Finding, FindingKind, FormatError, FormatErrorKind, FormatReport, Level, ProfileInfo,
    Report, RulesReport, RulesStatus, Severity, Verdict, Versions,
};
pub use syntax::{
    CII_NAMESPACE, Syntax, SyntaxFamily, UBL_CREDIT_NOTE_NAMESPACE, UBL_INVOICE_NAMESPACE,
};

/// The version of this crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The rule engine and its version (pinned exactly in `Cargo.toml`).
pub const ENGINE: &str = "einvoice-validator 0.4.0";

/// The data of a profile, as a country pack provides it.
#[derive(Debug, Clone)]
pub struct ProfileSource<'a> {
    /// The profile id (`xrechnung-3.0.2`).
    pub id: &'a str,
    /// Its title.
    pub title: &'a str,
    /// Its version.
    pub version: &'a str,
    /// The artefacts it is made of, for reports.
    pub artefacts: Vec<Artefact>,
    /// One entry per syntax family the profile covers.
    pub syntaxes: Vec<SyntaxSource<'a>>,
}

/// The data of a profile for one syntax family.
#[derive(Debug, Clone)]
pub struct SyntaxSource<'a> {
    /// The syntax family.
    pub family: SyntaxFamily,
    /// The XML schema documents: (path, text). Imports of the `XAdES` namespaces
    /// may be left out (signature content is then validated laxly).
    pub schema_files: Vec<(&'a str, &'a str)>,
    /// The schema entry points (paths into `schema_files`).
    pub schema_entry_points: Vec<&'a str>,
    /// The rule-set manifest: an einvoice-validator bundle manifest (format 2)
    /// naming the stylesheets, their SHA-256 and the scenarios (`match`,
    /// `customLevel`s). It must not name a schema: the schema is the format
    /// layer's.
    pub rules_manifest: &'a str,
    /// The files the manifest names: (path, bytes).
    pub rules_files: Vec<(&'a str, &'a [u8])>,
}

/// An error building a [`Validator`] from a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildError {
    /// The syntax family whose data is wrong, if one.
    pub family: Option<SyntaxFamily>,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.family {
            Some(family) => write!(f, "{family:?}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for BuildError {}

struct Layers {
    family: SyntaxFamily,
    schema: einvoice_xsd::Schema,
    rules: einvoice_validator::Validator,
}

/// A validator for one profile: built once, `Send + Sync`, validates any number of
/// documents.
pub struct Validator {
    profile: ProfileInfo,
    artefacts: Vec<Artefact>,
    layers: Vec<Layers>,
}

impl fmt::Debug for Validator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Validator")
            .field("profile", &self.profile)
            .field(
                "families",
                &self.layers.iter().map(|l| l.family).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl Validator {
    /// Builds the validator of a profile: loads its schemas and prepares its
    /// stylesheets (checking each file's SHA-256 against the manifest).
    ///
    /// # Errors
    ///
    /// A [`BuildError`] for a schema or stylesheet that does not load, a file
    /// whose digest differs from the manifest, a manifest that names a schema, or
    /// a syntax family given twice.
    pub fn new(source: &ProfileSource<'_>) -> Result<Self, BuildError> {
        let mut layers = Vec::with_capacity(source.syntaxes.len());
        for syntax in &source.syntaxes {
            let err = |message: String| BuildError {
                family: Some(syntax.family),
                message,
            };
            if layers.iter().any(|l: &Layers| l.family == syntax.family) {
                return Err(err("the syntax family is given twice".into()));
            }
            let schema =
                einvoice_xsd::Schema::load(&syntax.schema_files, &syntax.schema_entry_points)
                    .map_err(|e| err(format!("schema: {e}")))?;
            let rules = einvoice_validator::Validator::from_bundle(
                syntax.rules_manifest,
                &syntax.rules_files,
            )
            .map_err(|e| err(format!("rules: {e}")))?;
            if rules.rule_set().schema().is_some() {
                return Err(err(
                    "rules: the manifest names a schema; the schema belongs to the format layer"
                        .into(),
                ));
            }
            layers.push(Layers {
                family: syntax.family,
                schema,
                rules,
            });
        }
        Ok(Self {
            profile: ProfileInfo {
                id: source.id.to_owned(),
                title: source.title.to_owned(),
                version: source.version.to_owned(),
            },
            artefacts: source.artefacts.clone(),
            layers,
        })
    }

    /// The profile.
    #[must_use]
    pub const fn profile(&self) -> &ProfileInfo {
        &self.profile
    }

    /// The versions every report of this validator names.
    #[must_use]
    pub fn versions(&self) -> Versions {
        Versions {
            validator: format!("einvoice-validate {VERSION}"),
            engine: ENGINE.to_owned(),
            artefacts: self.artefacts.clone(),
        }
    }

    /// Validates a document: the format layer, then, if the format is valid, the
    /// rule layer.
    #[must_use]
    pub fn validate(&self, document: &[u8]) -> Report {
        let (format, layers) = self.format(document);
        let rules = match layers {
            Some(layers) if format.ok => run_rules(layers, document),
            _ => RulesReport::not_run("the format is not valid: the file is not an e-invoice"),
        };
        let verdict = if !format.ok {
            Verdict::NotAnEInvoice
        } else {
            match rules.status {
                RulesStatus::Passed => Verdict::Valid,
                RulesStatus::Failed => Verdict::RuleErrors,
                RulesStatus::NoScenario => Verdict::NotCovered,
                RulesStatus::NotRun | RulesStatus::Error => Verdict::Undetermined,
            }
        };
        Report {
            verdict,
            format,
            rules,
            profile: self.profile.clone(),
            versions: self.versions(),
        }
    }

    /// The format layer alone.
    #[must_use]
    pub fn check_format(&self, document: &[u8]) -> FormatReport {
        self.format(document).0
    }

    /// The rule layer alone, whatever the format layer would say, as long as the
    /// document is well-formed XML of a syntax of the profile. For diagnostics and
    /// for rule unit tests on fragments that are not schema-valid; applications
    /// use [`Validator::validate`].
    #[must_use]
    pub fn check_rules(&self, document: &[u8]) -> RulesReport {
        match self.detect(document) {
            Ok((_, layers)) => run_rules(layers, document),
            Err(error) => RulesReport::not_run(error.message),
        }
    }

    /// Decodes the document, checks it is well-formed and finds the layers of its
    /// syntax.
    fn detect(&self, document: &[u8]) -> Result<(Syntax, &Layers), FormatError> {
        let text = decode(document)?;
        let syntax = root_syntax(&text)?;
        let layers = self
            .layers
            .iter()
            .find(|l| l.family == syntax.family())
            .ok_or_else(|| {
                error(
                    FormatErrorKind::UnsupportedSyntax,
                    format!(
                        "the profile {} has no rules for the syntax {}",
                        self.profile.id,
                        syntax.as_str()
                    ),
                    None,
                )
            })?;
        Ok((syntax, layers))
    }

    fn format(&self, document: &[u8]) -> (FormatReport, Option<&Layers>) {
        let failed = |syntax, errors| FormatReport {
            ok: false,
            syntax,
            errors,
        };
        let text = match decode(document) {
            Ok(text) => text,
            Err(e) => return (failed(None, vec![e]), None),
        };
        let syntax = match root_syntax(&text) {
            Ok(syntax) => syntax,
            Err(e) => return (failed(None, vec![e]), None),
        };
        let Some(layers) = self.layers.iter().find(|l| l.family == syntax.family()) else {
            let e = error(
                FormatErrorKind::UnsupportedSyntax,
                format!(
                    "the profile {} does not support the syntax {}",
                    self.profile.id,
                    syntax.as_str()
                ),
                None,
            );
            return (failed(Some(syntax), vec![e]), None);
        };
        let errors = match layers.schema.validate(&text) {
            Ok(report) => report
                .errors
                .into_iter()
                .map(|e| FormatError {
                    kind: FormatErrorKind::Schema,
                    message: match &e.attribute {
                        Some(attribute) => format!("{} (attribute {attribute})", e.message),
                        None => e.message.clone(),
                    },
                    line: Some(e.line),
                    column: Some(e.column),
                    element: Some(e.element),
                    code: Some(e.kind.as_str().to_owned()),
                })
                .collect(),
            Err(einvoice_xsd::DocumentError::Malformed {
                line,
                column,
                message,
            }) => vec![error(
                FormatErrorKind::NotWellFormed,
                message,
                Some((line, column)),
            )],
            Err(einvoice_xsd::DocumentError::Unsupported {
                line,
                column,
                message,
            }) => vec![error(
                FormatErrorKind::Unsupported,
                message,
                Some((line, column)),
            )],
        };
        (
            FormatReport {
                ok: errors.is_empty(),
                syntax: Some(syntax),
                errors,
            },
            Some(layers),
        )
    }
}

fn error(kind: FormatErrorKind, message: String, at: Option<(u32, u32)>) -> FormatError {
    FormatError {
        kind,
        message,
        line: at.map(|a| a.0),
        column: at.map(|a| a.1),
        element: None,
        code: None,
    }
}

/// The text of a document in any encoding the validator reads (UTF-8, UTF-16,
/// US-ASCII, ISO-8859-1, ISO-8859-15, windows-1252), from its byte order mark or
/// XML declaration.
///
/// # Errors
///
/// [`FormatErrorKind::Encoding`]: the bytes are not text in one of them.
pub fn decode(document: &[u8]) -> Result<Cow<'_, str>, FormatError> {
    einvoice_xml::decode(document).map_err(|e| {
        let pos = e.pos();
        error(
            FormatErrorKind::Encoding,
            e.to_string(),
            Some((pos.row, pos.col)),
        )
    })
}

/// The syntax of a well-formed document, from its root element.
fn root_syntax(text: &str) -> Result<Syntax, FormatError> {
    let not_well_formed = |e: einvoice_xml::Error| {
        let pos = e.pos();
        error(
            FormatErrorKind::NotWellFormed,
            e.to_string(),
            Some((pos.row, pos.col)),
        )
    };
    let mut reader = einvoice_xml::Reader::new(text);
    let mut root: Option<(Option<String>, String)> = None;
    while let Some(event) = reader.next_event().map_err(not_well_formed)? {
        if root.is_none()
            && let einvoice_xml::Event::Start(start) = event
        {
            let name = start.name();
            root = Some((name.namespace.map(str::to_owned), name.local.to_owned()));
        }
    }
    let (namespace, local) = root.ok_or_else(|| {
        error(
            FormatErrorKind::NotWellFormed,
            "no root element".into(),
            None,
        )
    })?;
    Syntax::from_root(namespace.as_deref(), &local).ok_or_else(|| {
        let clark = match &namespace {
            Some(ns) => format!("{{{ns}}}{local}"),
            None => local.clone(),
        };
        FormatError {
            kind: FormatErrorKind::UnknownSyntax,
            message: format!(
                "the root element {clark} is not an e-invoice syntax (UN/CEFACT CII \
                 CrossIndustryInvoice, UBL 2.1 Invoice or CreditNote)"
            ),
            line: None,
            column: None,
            element: Some(clark),
            code: None,
        }
    })
}

fn run_rules(layers: &Layers, document: &[u8]) -> RulesReport {
    let report = match layers.rules.validate(document) {
        Ok(report) => report,
        Err(e) => {
            return RulesReport {
                status: RulesStatus::Error,
                scenario: None,
                detail: Some(e.to_string()),
                findings: Vec::new(),
            };
        }
    };
    if let Some(no_scenario) = &report.no_scenario {
        return RulesReport {
            status: RulesStatus::NoScenario,
            scenario: None,
            detail: Some(no_scenario.to_string()),
            findings: Vec::new(),
        };
    }
    let mut findings = Vec::new();
    let mut failure = None;
    for stylesheet in &report.stylesheets {
        if let Some(f) = &stylesheet.failure {
            failure = Some(format!(
                "stylesheet {} stopped: {} {}",
                stylesheet.name, f.code, f.message
            ));
        }
        for f in &stylesheet.findings {
            let assert = f.kind == einvoice_validator::FindingKind::FailedAssert;
            findings.push(Finding {
                rule_id: f.id.clone(),
                severity: Severity::from_flag(f.flag.as_deref(), assert),
                flag: f.flag.clone(),
                level: match f.severity {
                    einvoice_validator::Severity::Fatal => Level::Error,
                    einvoice_validator::Severity::Warning => Level::Warning,
                    _ => Level::Information,
                },
                message: f.text.clone(),
                location: f.location.clone(),
                test: f.test.clone(),
                kind: if assert {
                    FindingKind::FailedAssert
                } else {
                    FindingKind::SuccessfulReport
                },
                artefact: stylesheet.name.clone(),
            });
        }
    }
    let status = if failure.is_some() {
        RulesStatus::Error
    } else if findings.iter().any(|f| f.level == Level::Error) {
        RulesStatus::Failed
    } else {
        RulesStatus::Passed
    };
    RulesReport {
        status,
        scenario: report.scenario.clone(),
        detail: failure,
        findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn validator_is_send_sync() {
        assert_send_sync::<Validator>();
    }

    #[test]
    fn severity_from_flag() {
        assert_eq!(Severity::from_flag(Some("fatal"), true), Severity::Fatal);
        assert_eq!(
            Severity::from_flag(Some("warning"), true),
            Severity::Warning
        );
        assert_eq!(
            Severity::from_flag(Some("information"), true),
            Severity::Information
        );
        assert_eq!(Severity::from_flag(None, true), Severity::Error);
        assert_eq!(Severity::from_flag(None, false), Severity::Information);
    }

    #[test]
    fn root_syntax_rejects_unknown_and_malformed() {
        assert_eq!(
            root_syntax("<Order xmlns='urn:x'/>").unwrap_err().kind,
            FormatErrorKind::UnknownSyntax
        );
        assert_eq!(
            root_syntax("<a><b></a>").unwrap_err().kind,
            FormatErrorKind::NotWellFormed
        );
        assert_eq!(
            root_syntax("<!DOCTYPE x><x/>").unwrap_err().kind,
            FormatErrorKind::NotWellFormed
        );
        assert_eq!(
            root_syntax(&format!(
                "<r:CrossIndustryInvoice xmlns:r='{CII_NAMESPACE}'/>"
            )),
            Ok(Syntax::Cii)
        );
    }
}
