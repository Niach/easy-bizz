//! The Germany country pack for easy-bizz.
//!
//! The pack is data: [`PACK_TOML`] (`pack.toml`) says what it is (id, version,
//! validity), the legal rules data ([`LegalRules`]: retention, numbering,
//! deadlines, mandates), its profiles (the XRechnung 3.0.2 CIUS as the official
//! KoSIT validator configuration, and the ZUGFeRD / Factur-X profiles BASIC,
//! EN16931 and EXTENDED as the official XML schemas and Schematron; all embedded
//! unmodified), the profiles that are not e-invoices (MINIMUM, BASIC WL) and its
//! conformance fixtures. This crate only reads that data and hands a profile to the
//! shared engine ([`einvoice_validate::Validator`]).
//!
//! [`PackValidator`] picks the profile of each document by its specification
//! identifier (BT-24):
//!
//! ```no_run
//! let validator = pack_de::pack().auto_validator();
//! let report = validator.validate(&std::fs::read("invoice.xml")?);
//! println!("{}: {} rule findings", report.verdict.as_str(), report.rules.findings.len());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::fmt;
use std::sync::OnceLock;

use einvoice_validate::{
    Artefact, BuildError, ProfileSource, SyntaxFamily, SyntaxSource, Validator,
};
use serde::Deserialize;

mod auto;

pub use auto::PackValidator;

mod files {
    include!(concat!(env!("OUT_DIR"), "/files.rs"));
}

/// The pack description, `pack.toml`.
pub const PACK_TOML: &str = include_str!("../pack.toml");

/// An embedded file of the pack (under `artefacts/` or `profiles/`), by its path
/// relative to the crate.
#[must_use]
pub fn file(path: &str) -> Option<&'static [u8]> {
    files::FILES
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, bytes)| *bytes)
}

/// Every embedded file whose path starts with `prefix`.
pub fn files_under(prefix: &str) -> impl Iterator<Item = (&'static str, &'static [u8])> + '_ {
    files::FILES
        .iter()
        .filter(move |(p, _)| p.starts_with(prefix))
        .copied()
}

/// The pack, read from [`PACK_TOML`] once.
///
/// # Panics
///
/// If the embedded `pack.toml` is invalid; a test of this crate reads it, so a
/// released pack cannot have that.
#[must_use]
pub fn pack() -> &'static Pack {
    static PACK: OnceLock<Pack> = OnceLock::new();
    PACK.get_or_init(|| Pack::parse(PACK_TOML).unwrap_or_else(|e| panic!("pack.toml: {e}")))
}

/// The country pack.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pack {
    /// What the pack is.
    pub pack: PackInfo,
    /// The legal rules data.
    pub rules: LegalRules,
    /// The profiles (CIUS rule sets).
    #[serde(rename = "profile")]
    pub profiles: Vec<Profile>,
    /// The profiles that are not e-invoices.
    #[serde(default)]
    pub excluded: Vec<ExcludedProfile>,
    /// The conformance fixtures.
    #[serde(rename = "fixture")]
    pub fixtures: Vec<Fixture>,
}

/// What a pack is.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackInfo {
    /// `de`.
    pub id: String,
    /// The pack version.
    pub version: String,
    /// ISO 3166-1 alpha-2.
    pub country: String,
    /// The version of the pack format.
    pub engine: u32,
    /// From when the pack applies (ISO date).
    pub valid_from: String,
    /// Until when, if it ends.
    pub valid_until: Option<String>,
    /// The profile used when none is asked for.
    pub default_profile: String,
    /// The national syntax module, `none` when the pack uses UBL/CII.
    pub syntax: String,
}

/// Legal rules data of the country.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegalRules {
    /// Retention period of invoices, in years.
    pub retention_years: u32,
    /// The numbering rule.
    pub numbering: String,
    /// The deadline to issue an invoice, in months after the supply.
    pub issue_within_months: u32,
    /// The official language.
    pub copy_language: String,
    /// When e-invoices become mandatory.
    #[serde(rename = "mandate")]
    pub mandates: Vec<Mandate>,
}

/// An e-invoice mandate.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mandate {
    /// `receive` or `issue`.
    pub what: String,
    /// From when (ISO date).
    pub from: String,
    /// For whom, if not everyone.
    pub condition: Option<String>,
}

/// A profile of the pack.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// `xrechnung-3.0.2`.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its version.
    pub version: String,
    /// The profile it restricts (`en16931`).
    pub base: String,
    /// The official configuration it is.
    pub configuration: String,
    /// Its artefact directory, relative to the crate.
    pub dir: String,
    /// The specification identifiers (BT-24) that choose it, in the syntaxes it
    /// has. The default profile needs none: it gets every other document.
    #[serde(default)]
    pub specification_identifiers: Vec<String>,
    /// UBL data.
    pub ubl: Option<ProfileSyntax>,
    /// CII data.
    pub cii: Option<ProfileSyntax>,
    /// Its artefacts, for reports.
    #[serde(rename = "artefact")]
    pub artefacts: Vec<Artefact>,
}

/// A profile whose documents are not e-invoices, whatever their content.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExcludedProfile {
    /// `factur-x-minimum`.
    pub id: String,
    /// Its title.
    pub title: String,
    /// The specification identifiers (BT-24) that name it.
    pub specification_identifiers: Vec<String>,
    /// Why it is not an e-invoice, for reports.
    pub reason: String,
}

/// A profile's data for one syntax family.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSyntax {
    /// The rule-set manifest, relative to the crate.
    pub manifest: String,
    /// The schema directory, relative to the profile's `dir`.
    pub schema_dir: String,
    /// The schema entry points, relative to `schema_dir`.
    pub schema_entry_points: Vec<String>,
}

/// A conformance fixture suite.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    /// The suite's name, and its directory under `fixtures/` unless `path` says
    /// otherwise.
    pub suite: String,
    /// Its directory, relative to the crate.
    pub path: Option<String>,
    /// How it is validated: `de` (the default profile), `auto` (the profile picked
    /// by BT-24), or the rules of one profile alone, as parity harnesses:
    /// `en16931-rules` (CEN), `factur-x-<profile>-rules`.
    pub mode: String,
    /// What is expected: `kosit-parity`.
    pub expect: String,
}

/// An error of the pack data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<BuildError> for Error {
    fn from(e: BuildError) -> Self {
        Self(e.to_string())
    }
}

impl Pack {
    /// Reads a pack description.
    ///
    /// # Errors
    ///
    /// Invalid TOML, or a default profile that is not one of the profiles.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let pack: Self = toml::from_str(text).map_err(|e| Error(e.to_string()))?;
        if pack.profile(&pack.pack.default_profile).is_none() {
            return Err(Error(format!(
                "default_profile {:?} is not a profile",
                pack.pack.default_profile
            )));
        }
        Ok(pack)
    }

    /// The profile with this id.
    #[must_use]
    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// The profile for a document of this syntax family with this specification
    /// identifier (BT-24): the one that names the identifier, else the default one.
    #[must_use]
    pub fn select(&self, family: SyntaxFamily, specification_identifier: Option<&str>) -> &Profile {
        let named = specification_identifier.and_then(|id| {
            self.profiles.iter().find(|p| {
                p.syntax(family).is_some() && p.specification_identifiers.iter().any(|i| i == id)
            })
        });
        named
            .or_else(|| self.profile(&self.pack.default_profile))
            .expect("Pack::parse checks the default profile")
    }

    /// The excluded profile with this specification identifier (BT-24), if it is one.
    #[must_use]
    pub fn excluded(&self, specification_identifier: &str) -> Option<&ExcludedProfile> {
        self.excluded.iter().find(|p| {
            p.specification_identifiers
                .iter()
                .any(|i| i == specification_identifier)
        })
    }

    /// The validator that picks the profile of each document by its specification
    /// identifier (BT-24).
    #[must_use]
    pub fn auto_validator(&'static self) -> PackValidator {
        PackValidator::new(self)
    }

    /// The data of a profile (the default one for `None`) for the engine.
    ///
    /// # Errors
    ///
    /// An unknown profile, or a file it names that is not embedded or not UTF-8.
    pub fn profile_source(
        &'static self,
        id: Option<&str>,
    ) -> Result<ProfileSource<'static>, Error> {
        let id = id.unwrap_or(&self.pack.default_profile);
        let profile = self
            .profile(id)
            .ok_or_else(|| Error(format!("no profile {id:?} in pack {}", self.pack.id)))?;
        let mut syntaxes = Vec::new();
        for (family, data) in [
            (SyntaxFamily::Ubl, &profile.ubl),
            (SyntaxFamily::Cii, &profile.cii),
        ] {
            if let Some(data) = data {
                syntaxes.push(syntax_source(profile, family, data, &data.manifest)?);
            }
        }
        Ok(ProfileSource {
            id: &profile.id,
            title: &profile.title,
            version: &profile.version,
            artefacts: profile.artefacts.clone(),
            syntaxes,
        })
    }

    /// The validator of a profile (the default one for `None`). Building one
    /// compiles the profile's stylesheets: keep it and reuse it.
    ///
    /// # Errors
    ///
    /// As [`Pack::profile_source`], or a profile the engine cannot build.
    pub fn validator(&'static self, id: Option<&str>) -> Result<Validator, Error> {
        Ok(Validator::new(&self.profile_source(id)?)?)
    }
}

impl Profile {
    /// The profile's data for a syntax family, if it has the syntax.
    #[must_use]
    pub const fn syntax(&self, family: SyntaxFamily) -> Option<&ProfileSyntax> {
        match family {
            SyntaxFamily::Ubl => self.ubl.as_ref(),
            SyntaxFamily::Cii => self.cii.as_ref(),
        }
    }
}

/// The engine data of one syntax family of a profile, with the rule-set manifest
/// at `manifest` (a path of the pack): a file that is not embedded or not UTF-8 is
/// an error.
fn syntax_source(
    profile: &'static Profile,
    family: SyntaxFamily,
    data: &'static ProfileSyntax,
    manifest: &str,
) -> Result<SyntaxSource<'static>, Error> {
    let text = |path: &str| -> Result<&'static str, Error> {
        let bytes = file(path).ok_or_else(|| Error(format!("{path}: not in the pack")))?;
        std::str::from_utf8(bytes).map_err(|e| Error(format!("{path}: {e}")))
    };
    let schema_prefix = format!("{}/{}/", profile.dir, data.schema_dir);
    let mut schema_files = Vec::new();
    for (path, _) in files_under(&schema_prefix) {
        schema_files.push((&path[schema_prefix.len()..], text(path)?));
    }
    let rules_prefix = format!("{}/", profile.dir);
    let rules_files = files_under(&rules_prefix)
        .map(|(path, bytes)| (&path[rules_prefix.len()..], bytes))
        .collect();
    Ok(SyntaxSource {
        family,
        schema_files,
        schema_entry_points: data
            .schema_entry_points
            .iter()
            .map(String::as_str)
            .collect(),
        rules_manifest: text(manifest)?,
        rules_files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_toml_is_valid() {
        let pack = pack();
        assert_eq!(pack.pack.id, "de");
        assert_eq!(pack.pack.country, "DE");
        assert_eq!(pack.rules.retention_years, 8);
        assert!(pack.profile("xrechnung-3.0.2").is_some());
    }

    #[test]
    fn select_by_identifier_and_syntax() {
        let pack = pack();
        let id = |family, bt24| pack.select(family, bt24).id.as_str();
        let core = "urn:cen.eu:en16931:2017";
        assert_eq!(id(SyntaxFamily::Cii, Some(core)), "factur-x-1.10.0-en16931");
        assert_eq!(id(SyntaxFamily::Ubl, Some(core)), "xrechnung-3.0.2");
        assert_eq!(id(SyntaxFamily::Cii, None), "xrechnung-3.0.2");
        assert_eq!(id(SyntaxFamily::Cii, Some("urn:x")), "xrechnung-3.0.2");
    }

    #[test]
    fn identifiers_are_unique() {
        let pack = pack();
        let mut ids: Vec<&String> = pack
            .profiles
            .iter()
            .flat_map(|p| &p.specification_identifiers)
            .chain(
                pack.excluded
                    .iter()
                    .flat_map(|p| &p.specification_identifiers),
            )
            .collect();
        let all = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all);
    }

    #[test]
    fn every_named_file_is_embedded() {
        for profile in &pack().profiles {
            for data in [&profile.ubl, &profile.cii].into_iter().flatten() {
                assert!(file(&data.manifest).is_some(), "{}", data.manifest);
                for entry in &data.schema_entry_points {
                    let path = format!("{}/{}/{entry}", profile.dir, data.schema_dir);
                    assert!(file(&path).is_some(), "{path}");
                }
            }
        }
    }
}
