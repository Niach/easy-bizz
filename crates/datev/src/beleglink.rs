//! The Beleglink (Buchungsstapel field 20): a link from a posting to its
//! document in a DATEV app.
//!
//! Source: the page on the Buchungsstapel at
//! <https://developer.datev.de/datev/platform/en/schnittstellenvorgaben/dtvf>.
//!
//! The field's value is `BEDI "<GUID>"`: the program code, one space, the
//! GUID in double quotes; written into the file as a text field, its quotes
//! are doubled like any other ([`crate::csv::quote`]). `BEDI` is DATEV
//! Unternehmen online (Belege online), where the Beleg-ZIP puts the
//! documents under the same GUID ([`crate::package`]).

use uuid::Uuid;

/// The program codes DATEV names for links into its apps.
pub const SYSTEMS: [&str; 3] = ["BEDI", "DDMS", "DORG"];

/// The program code of DATEV Unternehmen online (Belege online).
pub const BEDI: &str = "BEDI";

/// A GUID as DATEV writes it: upper case, hyphenated, 36 characters.
pub fn guid(id: Uuid) -> String {
    id.hyphenated().to_string().to_uppercase()
}

/// The Beleglink value for document `id` in Unternehmen online:
/// `BEDI "<GUID>"` (unquoted; the CSV layer doubles the quotes).
pub fn beleglink(id: Uuid) -> String {
    format!("{BEDI} \"{}\"", guid(id))
}

/// A parsed link into a DATEV app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beleglink {
    /// `BEDI`, `DDMS` or `DORG`.
    pub system: &'static str,
    /// The document GUID.
    pub guid: Uuid,
}

/// Reads a Beleglink value (already unquoted from the CSV field).
///
/// `Ok(None)` for a generic link that does not start with a DATEV program
/// code; `Err` for a DATEV link that is malformed.
pub fn parse(value: &str) -> Result<Option<Beleglink>, String> {
    let Some(system) = SYSTEMS.into_iter().find(|s| {
        value
            .get(..s.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(s))
    }) else {
        return Ok(None);
    };
    let rest = &value[system.len()..];
    let quoted = rest
        .strip_prefix(" \"")
        .and_then(|r| r.strip_suffix('"'))
        .ok_or_else(|| {
            format!(
                "{value:?} is not {system} \"<GUID>\": the code, one space, the GUID in double quotes (doubled inside the CSV text field)"
            )
        })?;
    if quoted.len() != 36 {
        return Err(format!("{quoted:?} is not a 36-character GUID"));
    }
    let guid = Uuid::try_parse(quoted).map_err(|_| format!("{quoted:?} is not a GUID"))?;
    if !value.starts_with(system) {
        return Err(format!("the program code must be upper case: {system}"));
    }
    Ok(Some(Beleglink { system, guid }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::csv;

    const DATEV_EXAMPLE: &str = r#""BEDI ""E0A08953-FBAA-4054-AF36-993D5D68F040""""#;

    #[test]
    fn writes_datevs_example_byte_for_byte() {
        let id = Uuid::parse_str("e0a08953-fbaa-4054-af36-993d5d68f040").unwrap();
        assert_eq!(csv::quote(&beleglink(id)), DATEV_EXAMPLE);
    }

    #[test]
    fn reads_datevs_example() {
        let field = &csv::parse_line(DATEV_EXAMPLE).unwrap()[0];
        let link = parse(&field.value).unwrap().unwrap();
        assert_eq!(link.system, "BEDI");
        assert_eq!(guid(link.guid), "E0A08953-FBAA-4054-AF36-993D5D68F040");
    }

    #[test]
    fn malformed_links() {
        assert!(parse("BEDI E0A08953-FBAA-4054-AF36-993D5D68F040").is_err());
        assert!(parse("BEDI \"E0A08953FBAA4054AF36993D5D68F040\"").is_err());
        assert!(parse("BEDI  \"E0A08953-FBAA-4054-AF36-993D5D68F040\"").is_err());
        assert!(parse("bedi \"E0A08953-FBAA-4054-AF36-993D5D68F040\"").is_err());
        assert_eq!(parse("https://example.org/beleg/1"), Ok(None));
    }
}
