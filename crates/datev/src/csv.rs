//! The CSV layer of the DATEV-Format: `;` between fields, text fields in
//! double quotes with inner quotes doubled, CR/LF after every line, no
//! control characters inside text, Windows-1252.
//!
//! Source: DATEV-Format › Einstieg, "Technischer Aufbau", and › Zeichensatz
//! (<https://developer.datev.de/datev/platform/en/schnittstellenvorgaben/dtvf>).

use encoding_rs::WINDOWS_1252;

/// The line end DATEV requires.
pub const CRLF: &str = "\r\n";

/// One field as read from a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// The value, quotes removed and doubled quotes undone.
    pub value: String,
    /// Whether the field was quoted.
    pub quoted: bool,
}

/// `value` as a quoted text field: `"…"` with every `"` doubled.
pub fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// Joins already encoded fields to one line, CR/LF included.
pub fn line(fields: &[String]) -> String {
    let mut s = fields.join(";");
    s.push_str(CRLF);
    s
}

/// Splits one line (without its line end) into fields.
pub fn parse_line(line: &str) -> Result<Vec<Field>, String> {
    let mut fields = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        let mut value = String::new();
        let quoted = chars.peek() == Some(&'"');
        if quoted {
            chars.next();
            loop {
                match chars.next() {
                    Some('"') if chars.peek() == Some(&'"') => {
                        chars.next();
                        value.push('"');
                    }
                    Some('"') => break,
                    Some(c) => value.push(c),
                    None => {
                        return Err(format!(
                            "field {} opens a quote that is never closed",
                            fields.len() + 1
                        ));
                    }
                }
            }
            match chars.peek() {
                None | Some(';') => {}
                Some(c) => {
                    return Err(format!(
                        "field {}: {c:?} after the closing quote (a quote inside a text field must be doubled)",
                        fields.len() + 1
                    ));
                }
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c == ';' {
                    break;
                }
                if c == '"' {
                    return Err(format!(
                        "field {}: a quote inside an unquoted field",
                        fields.len() + 1
                    ));
                }
                value.push(c);
                chars.next();
            }
        }
        fields.push(Field { value, quoted });
        match chars.next() {
            Some(';') => continue,
            None => break,
            Some(_) => unreachable!("fields end at ';' or the line end"),
        }
    }
    Ok(fields)
}

/// Whether Windows-1252 can encode `c`.
pub fn is_cp1252(c: char) -> bool {
    if c.is_ascii() {
        return true;
    }
    let mut buf = [0u8; 4];
    let (_, _, unmappable) = WINDOWS_1252.encode(c.encode_utf8(&mut buf));
    !unmappable
}

/// Text made safe for a DATEV text field: control characters become a
/// space, characters Windows-1252 cannot encode become `?`, and the result
/// is cut to `max` characters. Returns the text and whether it changed.
pub fn clean_text(s: &str, max: usize) -> (String, bool) {
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    for (n, c) in s.chars().enumerate() {
        if n == max {
            changed = true;
            break;
        }
        let d = if c.is_control() {
            ' '
        } else if is_cp1252(c) {
            c
        } else {
            '?'
        };
        changed |= d != c;
        out.push(d);
    }
    (out, changed)
}

/// Encodes a finished file as Windows-1252.
///
/// # Panics
/// If the text holds a character Windows-1252 cannot encode: the writers
/// clean every field with [`clean_text`] first.
pub fn encode(text: &str) -> Vec<u8> {
    let (bytes, _, unmappable) = WINDOWS_1252.encode(text);
    assert!(!unmappable, "unencodable character slipped through");
    bytes.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_doubles_inner_quotes() {
        assert_eq!(quote(r#"BEDI "abc""#), r#""BEDI ""abc""""#);
        assert_eq!(quote(""), r#""""#);
    }

    #[test]
    fn parse_round_trips() {
        let l = format!("{};1,00;;{}", quote(r#"a "b"; c"#), quote(""));
        let f = parse_line(&l).unwrap();
        assert_eq!(f.len(), 4);
        assert_eq!(f[0].value, r#"a "b"; c"#);
        assert!(f[0].quoted);
        assert_eq!(f[1].value, "1,00");
        assert!(!f[1].quoted);
        assert_eq!(f[2].value, "");
        assert!(!f[2].quoted);
        assert!(f[3].quoted);
    }

    #[test]
    fn single_quotes_inside_a_text_field_are_an_error() {
        assert!(parse_line(r#""BEDI "E0A08953-FBAA-4054-AF36-993D5D68F040"""#).is_err());
        assert!(parse_line(r#"BEDI "x""#).is_err());
        assert!(parse_line(r#""open"#).is_err());
    }

    #[test]
    fn clean_text_maps_and_cuts() {
        assert_eq!(clean_text("Bäcker €", 60), ("Bäcker €".into(), false));
        assert_eq!(clean_text("a\tb\nc", 60), ("a b c".into(), true));
        assert_eq!(clean_text("Łódź", 60), ("?ód?".into(), true));
        assert_eq!(clean_text("abcdef", 3), ("abc".into(), true));
        assert_eq!(encode("€ü"), vec![0x80, 0xfc]);
    }
}
