//! The text of a document, in the encodings the KoSIT validator reads.
//!
//! The rule engine reads UTF-8, UTF-16, US-ASCII, ISO-8859-1, ISO-8859-15 and
//! windows-1252. The other encodings with one byte per character that contain ASCII
//! are decoded here with the tables of the XML parser KoSIT uses ([`CHARSETS`]).

use std::borrow::Cow;

use crate::charsets::CHARSETS;
use crate::{FormatError, FormatErrorKind, error};

const UTF_8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// The text of a document, from its byte order mark or XML declaration: UTF-8,
/// UTF-16, US-ASCII, or an IANA encoding with one byte per character that contains
/// ASCII (ISO-8859-*, windows-125*, IBM850 and the other DOS code pages, KOI8-R, ...).
///
/// The text still has the XML declaration of the document, which then names an
/// encoding the text no longer has: drop it before handing the text on as bytes.
///
/// # Errors
///
/// [`FormatErrorKind::Encoding`]: the bytes are not text in one of them. A byte that
/// is no character of the encoding is an error.
pub fn decode(document: &[u8]) -> Result<Cow<'_, str>, FormatError> {
    let e = match einvoice_xml::decode(document) {
        Ok(text) => return Ok(text),
        Err(e) => e,
    };
    if let einvoice_xml::Error::UnsupportedEncoding(name) = &e
        && let Some(table) = table(name)
    {
        let bytes = document.strip_prefix(UTF_8_BOM).unwrap_or(document);
        // A UTF-16 document naming another encoding contradicts itself.
        if bytes.starts_with(b"<?xml") {
            return decode_single_byte(bytes, name, table).map(Cow::Owned);
        }
    }
    let pos = e.pos();
    Err(error(
        FormatErrorKind::Encoding,
        e.to_string(),
        Some((pos.row, pos.col)),
    ))
}

/// The document as bytes the rule engine reads: itself, or, where only [`decode`]
/// reads its encoding, its `text` as UTF-8 without the XML declaration.
pub(crate) fn for_engine<'a>(document: &'a [u8], text: &'a str) -> &'a [u8] {
    match einvoice_xml::encoding_of(document) {
        Ok(_) => document,
        Err(_) => text
            .split_once("?>")
            .map_or(text, |(_, rest)| rest)
            .as_bytes(),
    }
}

/// The characters of the bytes 0x80 to 0xFF in the encoding with this name.
fn table(name: &str) -> Option<&'static str> {
    CHARSETS
        .iter()
        .find(|(names, _)| names.iter().any(|n| n.eq_ignore_ascii_case(name)))
        .map(|(_, table)| *table)
}

fn decode_single_byte(bytes: &[u8], name: &str, table: &str) -> Result<String, FormatError> {
    let high: Vec<char> = table.chars().collect();
    let mut text = String::with_capacity(bytes.len() + bytes.len() / 2);
    for &b in bytes {
        let c = match b.checked_sub(0x80) {
            None => char::from(b),
            Some(i) => high[usize::from(i)],
        };
        if c == char::REPLACEMENT_CHARACTER {
            let pos = einvoice_xml::TextPos::at(&text, text.len());
            return Err(error(
                FormatErrorKind::Encoding,
                format!("bytes that are not {name} at {pos}"),
                Some((pos.row, pos.col)),
            ));
        }
        text.push(c);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(encoding: &str, content: &[u8]) -> Vec<u8> {
        let mut d = format!("<?xml version='1.0' encoding='{encoding}'?>\n<a>").into_bytes();
        d.extend_from_slice(content);
        d.extend_from_slice(b"</a>");
        d
    }

    #[test]
    fn tables_are_complete() {
        for (names, table) in CHARSETS {
            assert!(!names.is_empty());
            assert_eq!(table.chars().count(), 128, "{names:?}");
        }
    }

    /// The tables come from the JDK, the engine's encodings do not: they agree.
    #[test]
    fn tables_agree_with_the_engine() {
        for name in ["ISO-8859-1", "ISO-8859-15", "windows-1252"] {
            for (b, c) in (0x80..=0xFF_u8).zip(table(name).expect(name).chars()) {
                let doc = document(name, &[b]);
                match einvoice_xml::decode(&doc) {
                    Ok(text) => assert!(text.ends_with(&format!("<a>{c}</a>")), "{name} {b:x}"),
                    Err(_) => assert_eq!(c, char::REPLACEMENT_CHARACTER, "{name} {b:x}"),
                }
            }
        }
    }

    #[test]
    fn reads_single_byte_encodings() {
        for (name, bytes, text) in [
            ("ISO-8859-2", &b"\xA3\xF3d\xBC"[..], "Łódź"),
            ("latin2", b"\xA3\xF3d\xBC", "Łódź"),
            ("windows-1250", b"\xA3\xF3d\x9F \x80", "Łódź €"),
            ("ISO-8859-9", b"\xDDzmir", "İzmir"),
            ("IBM850", b"Stra\xE1e", "Straße"),
        ] {
            let doc = document(name, bytes);
            let decoded = decode(&doc).expect(name);
            assert!(decoded.ends_with(&format!("<a>{text}</a>")), "{decoded}");
            let engine = for_engine(&doc, &decoded);
            assert_eq!(engine, format!("\n<a>{text}</a>").as_bytes());
            let with_bom = [UTF_8_BOM, &doc].concat();
            assert_eq!(decode(&with_bom).expect(name), decoded);
        }
        let utf_8 = document("UTF-8", "Łódź".as_bytes());
        assert_eq!(for_engine(&utf_8, &decode(&utf_8).unwrap()), utf_8);
    }

    #[test]
    fn refuses_what_is_not_text() {
        let e = decode(&document("windows-1250", b"ab\x81")).unwrap_err();
        assert_eq!(e.kind, FormatErrorKind::Encoding);
        assert_eq!((e.line, e.column), (Some(2), Some(6)));
        let utf_16: Vec<u8> = std::iter::once(0xFEFF)
            .chain("<?xml version='1.0' encoding='ISO-8859-2'?><a/>".encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        for doc in [
            utf_16,
            document("Shift_JIS", b""),
            document("IBM273", b""),
            document("X-UNKNOWN", b""),
        ] {
            assert_eq!(decode(&doc).unwrap_err().kind, FormatErrorKind::Encoding);
        }
    }
}
