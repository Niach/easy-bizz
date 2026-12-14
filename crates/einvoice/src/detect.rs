//! Syntax and profile detection.

use crate::xml::Element;
use crate::{FormatError, Syntax, cii, ubl};

/// The concrete document format: the syntax plus, for UBL, the root element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// UN/CEFACT CII D16B `rsm:CrossIndustryInvoice`.
    Cii,
    /// UBL 2.1 `Invoice`.
    UblInvoice,
    /// UBL 2.1 `CreditNote`.
    UblCreditNote,
}

impl Format {
    /// The syntax family of this format.
    pub fn syntax(self) -> Syntax {
        match self {
            Format::Cii => Syntax::Cii,
            Format::UblInvoice | Format::UblCreditNote => Syntax::Ubl,
        }
    }
}

/// The ZUGFeRD 2.x / Factur-X profiles below XRECHNUNG (which uses the
/// XRechnung specification identifier and is reported as
/// [`Profile::XRechnung`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ZugferdProfile {
    /// MINIMUM: a booking aid, not an invoice under §14 UStG.
    Minimum,
    /// BASIC WL ("without lines"): a booking aid, not an invoice under §14
    /// UStG.
    BasicWl,
    /// BASIC: an EN 16931 subset with lines.
    Basic,
    /// EN 16931 (formerly COMFORT).
    En16931,
    /// EXTENDED: EN 16931 plus extensions (BT-X-n).
    Extended,
}

/// The profile (CIUS or extension) a document claims in BT-24.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Profile {
    /// XRechnung (CII or UBL; also ZUGFeRD's XRECHNUNG profile).
    XRechnung {
        /// The XRechnung version from BT-24, e.g. `3.0`.
        version: String,
        /// The XRechnung extension (`#conformant#…:extension:xrechnung_…`).
        extension: bool,
    },
    /// A ZUGFeRD 2.x / Factur-X profile (CII).
    Zugferd(ZugferdProfile),
    /// Peppol BIS Billing 3.0.
    PeppolBis3,
    /// Plain EN 16931 (`urn:cen.eu:en16931:2017`) in UBL. In CII the same
    /// identifier is ZUGFeRD/Factur-X EN 16931 ([`ZugferdProfile::En16931`]).
    En16931,
    /// Any other specification identifier.
    Other(String),
}

impl Profile {
    /// Recognises a profile from the specification identifier (BT-24) and
    /// the format it was found in.
    pub fn from_specification_identifier(id: &str, format: Format) -> Profile {
        let id = id.trim();
        let core = "urn:cen.eu:en16931:2017";
        if let Some(version) = xrechnung_version(id) {
            return Profile::XRechnung {
                version: version.to_owned(),
                extension: id.contains(":extension:xrechnung_"),
            };
        }
        let zugferd = |p| Profile::Zugferd(p);
        match id {
            "urn:factur-x.eu:1p0:minimum" | "urn:zugferd.de:2p0:minimum" => {
                zugferd(ZugferdProfile::Minimum)
            }
            "urn:factur-x.eu:1p0:basicwl" | "urn:zugferd.de:2p0:basicwl" => {
                zugferd(ZugferdProfile::BasicWl)
            }
            "urn:cen.eu:en16931:2017#compliant#urn:factur-x.eu:1p0:basic"
            | "urn:cen.eu:en16931:2017#compliant#urn:zugferd.de:2p0:basic" => {
                zugferd(ZugferdProfile::Basic)
            }
            "urn:cen.eu:en16931:2017#conformant#urn:factur-x.eu:1p0:extended"
            | "urn:cen.eu:en16931:2017#conformant#urn:zugferd.de:2p0:extended" => {
                zugferd(ZugferdProfile::Extended)
            }
            "urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0" => {
                Profile::PeppolBis3
            }
            _ if id == core && format == Format::Cii => zugferd(ZugferdProfile::En16931),
            _ if id == core => Profile::En16931,
            _ => Profile::Other(id.to_owned()),
        }
    }

    /// Whether a document of this profile can be an e-invoice
    /// ("elektronische Rechnung") under §14 (1) UStG. MINIMUM and BASIC WL
    /// cannot: they lack mandatory invoice content. For every other profile
    /// this is `true`, which means "not excluded by profile"; the validator
    /// decides whether the content complies.
    pub fn is_e_invoice_under_14_ustg(&self) -> bool {
        !matches!(
            self,
            Profile::Zugferd(ZugferdProfile::Minimum | ZugferdProfile::BasicWl)
        )
    }
}

/// The `x.y` version from an XRechnung specification identifier, if it is
/// one (`…:kosit:xrechnung_3.0` or the 2.x `…:xoev-de:kosit:standard:…`).
fn xrechnung_version(id: &str) -> Option<&str> {
    let (_, rest) = id.split_once("#compliant#")?;
    let version = rest
        .strip_prefix("urn:xeinkauf.de:kosit:xrechnung_")
        .or_else(|| rest.strip_prefix("urn:xoev-de:kosit:standard:xrechnung_"))?;
    Some(version.split('#').next().unwrap_or(version))
}

/// What [`crate::detect()`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    /// The format (syntax and UBL root).
    pub format: Format,
    /// BT-24 Specification identifier, as written.
    pub specification_identifier: String,
    /// The profile BT-24 names.
    pub profile: Profile,
}

impl Detected {
    /// See [`Profile::is_e_invoice_under_14_ustg`].
    pub fn is_e_invoice_under_14_ustg(&self) -> bool {
        self.profile.is_e_invoice_under_14_ustg()
    }
}

pub(crate) fn format_of(root: &Element) -> Result<Format, FormatError> {
    match (root.ns.as_str(), root.name.as_str()) {
        (cii::RSM, "CrossIndustryInvoice") => Ok(Format::Cii),
        (ubl::INVOICE_NS, "Invoice") => Ok(Format::UblInvoice),
        (ubl::CREDIT_NOTE_NS, "CreditNote") => Ok(Format::UblCreditNote),
        (_, "CrossIndustryDocument") => Err(FormatError::UnsupportedSyntax(
            "ZUGFeRD 1.0 (CrossIndustryDocument)".into(),
        )),
        (ns, name) => Err(FormatError::UnknownRoot {
            namespace: ns.to_owned(),
            name: name.to_owned(),
        }),
    }
}

pub(crate) fn detect_root(root: &Element) -> Result<Detected, FormatError> {
    let format = format_of(root)?;
    let spec = match format {
        Format::Cii => cii::specification_identifier(root)?,
        Format::UblInvoice | Format::UblCreditNote => ubl::specification_identifier(root)?,
    };
    Ok(Detected {
        format,
        profile: Profile::from_specification_identifier(&spec, format),
        specification_identifier: spec,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_profiles() {
        let cases = [
            (
                "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0",
                Profile::XRechnung {
                    version: "3.0".into(),
                    extension: false,
                },
            ),
            (
                "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0#conformant#urn:xeinkauf.de:kosit:extension:xrechnung_3.0",
                Profile::XRechnung {
                    version: "3.0".into(),
                    extension: true,
                },
            ),
            (
                "urn:cen.eu:en16931:2017#compliant#urn:xoev-de:kosit:standard:xrechnung_2.3",
                Profile::XRechnung {
                    version: "2.3".into(),
                    extension: false,
                },
            ),
            (
                "urn:factur-x.eu:1p0:minimum",
                Profile::Zugferd(ZugferdProfile::Minimum),
            ),
            (
                "urn:factur-x.eu:1p0:basicwl",
                Profile::Zugferd(ZugferdProfile::BasicWl),
            ),
            (
                "urn:cen.eu:en16931:2017#compliant#urn:factur-x.eu:1p0:basic",
                Profile::Zugferd(ZugferdProfile::Basic),
            ),
            (
                "urn:cen.eu:en16931:2017",
                Profile::Zugferd(ZugferdProfile::En16931),
            ),
            (
                "urn:cen.eu:en16931:2017#conformant#urn:factur-x.eu:1p0:extended",
                Profile::Zugferd(ZugferdProfile::Extended),
            ),
            (
                "urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0",
                Profile::PeppolBis3,
            ),
            ("urn:example", Profile::Other("urn:example".into())),
        ];
        for (id, profile) in cases {
            assert_eq!(
                Profile::from_specification_identifier(id, Format::Cii),
                profile,
                "{id}"
            );
        }
        assert_eq!(
            Profile::from_specification_identifier("urn:cen.eu:en16931:2017", Format::UblInvoice),
            Profile::En16931
        );
    }

    #[test]
    fn minimum_and_basic_wl_are_not_e_invoices() {
        assert!(!Profile::Zugferd(ZugferdProfile::Minimum).is_e_invoice_under_14_ustg());
        assert!(!Profile::Zugferd(ZugferdProfile::BasicWl).is_e_invoice_under_14_ustg());
        assert!(Profile::Zugferd(ZugferdProfile::Basic).is_e_invoice_under_14_ustg());
        assert!(Profile::PeppolBis3.is_e_invoice_under_14_ustg());
    }
}
