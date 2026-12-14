//! What a document says it is: its syntax and its specification identifier
//! (BT-24), read without validating it, to choose the profile to validate against.

use crate::{CII_NAMESPACE, FormatError, Syntax, SyntaxFamily, decode, root_syntax};

const CII_RAM: &str =
    "urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100";
const UBL_CBC: &str = "urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2";

/// The elements from the root (excluded) to the specification identifier.
const CII_PATH: &[(&str, &str)] = &[
    (CII_NAMESPACE, "ExchangedDocumentContext"),
    (CII_RAM, "GuidelineSpecifiedDocumentContextParameter"),
    (CII_RAM, "ID"),
];
const UBL_PATH: &[(&str, &str)] = &[(UBL_CBC, "CustomizationID")];

/// The syntax and specification identifier of a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The syntax, from the root element.
    pub syntax: Syntax,
    /// BT-24, the specification identifier (the first one, if the document has
    /// several), without surrounding white space; `None` if there is none.
    pub specification_identifier: Option<String>,
}

/// Reads the syntax and the specification identifier (BT-24) of a document. The
/// document need not be valid, only well-formed.
///
/// # Errors
///
/// The format error of a document that does not decode, is not well-formed or has
/// an unknown root element.
pub fn identify(document: &[u8]) -> Result<Identity, FormatError> {
    let text = decode(document)?;
    let syntax = root_syntax(&text)?;
    let path = match syntax.family() {
        SyntaxFamily::Cii => CII_PATH,
        SyntaxFamily::Ubl => UBL_PATH,
    };
    Ok(Identity {
        syntax,
        specification_identifier: text_at(&text, path)
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty()),
    })
}

/// The text of the first element at `path` below the root of a well-formed document.
fn text_at(text: &str, path: &[(&str, &str)]) -> Option<String> {
    let mut reader = einvoice_xml::Reader::new(text);
    // Open elements, and how many of them, from the root's children on, are `path`.
    let (mut depth, mut matched) = (0, 0);
    let mut found = String::new();
    while let Ok(Some(event)) = reader.next_event() {
        match event {
            einvoice_xml::Event::Start(start) => {
                let name = start.name();
                if depth == matched + 1
                    && path.get(matched).is_some_and(|(ns, local)| {
                        name.namespace == Some(ns) && name.local == *local
                    })
                {
                    matched += 1;
                }
                depth += 1;
            }
            einvoice_xml::Event::Text(t) if matched == path.len() && depth == matched + 1 => {
                found.push_str(&t.value);
            }
            einvoice_xml::Event::End(_) => {
                depth -= 1;
                if depth == matched {
                    if matched == path.len() {
                        return Some(found);
                    }
                    matched = matched.saturating_sub(1);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FormatErrorKind, UBL_INVOICE_NAMESPACE};

    fn cii(body: &str) -> Identity {
        identify(
            format!("<r:CrossIndustryInvoice xmlns:r='{CII_NAMESPACE}' xmlns:a='{CII_RAM}'>{body}</r:CrossIndustryInvoice>")
                .as_bytes(),
        )
        .expect("CII")
    }

    #[test]
    fn cii_identifier() {
        let id = cii(
            "<r:ExchangedDocumentContext><a:BusinessProcessSpecifiedDocumentContextParameter>\
             <a:ID>process</a:ID></a:BusinessProcessSpecifiedDocumentContextParameter>\
             <a:GuidelineSpecifiedDocumentContextParameter><a:ID> urn:<!-- c -->x<![CDATA[:y]]>\n</a:ID>\
             </a:GuidelineSpecifiedDocumentContextParameter></r:ExchangedDocumentContext>",
        );
        assert_eq!(id.syntax, Syntax::Cii);
        assert_eq!(id.specification_identifier.as_deref(), Some("urn:x:y"));
    }

    #[test]
    fn only_at_its_path() {
        for body in [
            "",
            "<a:ID>x</a:ID>",
            "<a:GuidelineSpecifiedDocumentContextParameter><a:ID>x</a:ID></a:GuidelineSpecifiedDocumentContextParameter>",
            "<r:ExchangedDocumentContext><a:ID>x</a:ID><a:Other><a:GuidelineSpecifiedDocumentContextParameter><a:ID>x</a:ID></a:GuidelineSpecifiedDocumentContextParameter></a:Other></r:ExchangedDocumentContext>",
            "<r:ExchangedDocumentContext><a:GuidelineSpecifiedDocumentContextParameter><a:ID> </a:ID></a:GuidelineSpecifiedDocumentContextParameter></r:ExchangedDocumentContext>",
        ] {
            assert_eq!(cii(body).specification_identifier, None, "{body}");
        }
    }

    #[test]
    fn ubl_identifier() {
        let id = identify(
            format!(
                "<Invoice xmlns='{UBL_INVOICE_NAMESPACE}' xmlns:b='{UBL_CBC}'><b:ID>1</b:ID>\
                 <b:CustomizationID>urn:x</b:CustomizationID></Invoice>"
            )
            .as_bytes(),
        )
        .expect("UBL");
        assert_eq!(id.syntax, Syntax::UblInvoice);
        assert_eq!(id.specification_identifier.as_deref(), Some("urn:x"));
    }

    #[test]
    fn not_an_invoice() {
        assert_eq!(
            identify(b"<a>").expect_err("malformed").kind,
            FormatErrorKind::NotWellFormed
        );
    }
}
