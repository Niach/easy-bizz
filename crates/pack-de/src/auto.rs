//! Validating a document against the profile it names.

use std::sync::OnceLock;

use einvoice_validate::{ProfileInfo, Report, Validator, identify};

use crate::{Error, Pack};

/// The validators of every profile of a pack: each document is validated against the
/// profile its specification identifier (BT-24) names, else against the default one.
///
/// A profile's validator is built when its first document comes (its stylesheets are
/// compiled then) and kept. `Send + Sync`: keep one and share it.
#[derive(Debug)]
pub struct PackValidator {
    pack: &'static Pack,
    /// One per profile, in the pack's order.
    validators: Vec<OnceLock<Validator>>,
}

impl PackValidator {
    pub(crate) fn new(pack: &'static Pack) -> Self {
        Self {
            pack,
            validators: pack.profiles.iter().map(|_| OnceLock::new()).collect(),
        }
    }

    /// Validates a document against the profile it names.
    ///
    /// - A document that cannot be read as XML of a known syntax, or whose identifier
    ///   no profile names, gets the default profile's report.
    /// - A document of an excluded profile (ZUGFeRD MINIMUM, BASIC WL) is
    ///   [`einvoice_validate::Verdict::NotAnEInvoice`], with a format error of the kind
    ///   [`einvoice_validate::FormatErrorKind::ExcludedProfile`].
    ///
    /// # Panics
    ///
    /// If an embedded profile is broken; the tests of this crate build every one, so
    /// a released pack cannot have that.
    #[must_use]
    pub fn validate(&self, document: &[u8]) -> Report {
        let default = &self.pack.pack.default_profile;
        let profile = match identify(document) {
            Err(_) => default,
            Ok(identity) => {
                let id = identity.specification_identifier.as_deref();
                if let Some(excluded) = id.and_then(|id| self.pack.excluded(id)) {
                    return Report::excluded_profile(
                        identity.syntax,
                        ProfileInfo {
                            id: excluded.id.clone(),
                            title: excluded.title.clone(),
                            version: String::new(),
                        },
                        excluded.reason.clone(),
                    );
                }
                &self.pack.select(identity.syntax.family(), id).id
            }
        };
        self.validator(profile)
            .unwrap_or_else(|e| panic!("profile {profile}: {e}"))
            .validate(document)
    }

    /// The validator of one profile, built now if no document needed it before. For
    /// an application that wants the cost at a time of its choosing.
    ///
    /// # Errors
    ///
    /// An unknown profile, or one the engine cannot build.
    pub fn validator(&self, profile: &str) -> Result<&Validator, Error> {
        let index = self
            .pack
            .profiles
            .iter()
            .position(|p| p.id == profile)
            .ok_or_else(|| Error(format!("no profile {profile:?}")))?;
        let cell = &self.validators[index];
        if let Some(validator) = cell.get() {
            return Ok(validator);
        }
        let built = self.pack.validator(Some(profile))?;
        Ok(cell.get_or_init(|| built))
    }
}
