//! Reading IMAP responses (RFC 3501, section 7): the pieces of one
//! response, its values, and the parts a `BODYSTRUCTURE` describes.

/// A piece of a response: text up to a line end, or a literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// Text without its `CRLF` and without a trailing `{n}`.
    Text(Vec<u8>),
    /// The bytes of a literal.
    Literal(Vec<u8>),
}

/// A value of a response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// An atom, a number, `NIL`, or a section such as `BODY[1.MIME]`.
    Atom(String),
    /// A quoted string or a literal.
    Str(Vec<u8>),
    /// A parenthesised list.
    List(Vec<Value>),
}

impl Value {
    /// An atom or a string as text; `NIL` is `None`.
    pub fn text(&self) -> Option<String> {
        match self {
            Value::Atom(a) if a.eq_ignore_ascii_case("NIL") => None,
            Value::Atom(a) => Some(a.clone()),
            Value::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
            Value::List(_) => None,
        }
    }

    /// A number.
    pub fn number(&self) -> Option<u32> {
        match self {
            Value::Atom(a) => a.parse().ok(),
            _ => None,
        }
    }

    /// The bytes of a string; `NIL` is empty.
    pub fn into_bytes(self) -> Option<Vec<u8>> {
        match self {
            Value::Str(s) => Some(s),
            Value::Atom(a) if a.eq_ignore_ascii_case("NIL") => Some(Vec::new()),
            _ => None,
        }
    }

    fn list(&self) -> Option<&[Value]> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }
}

const MAX_DEPTH: usize = 64;

struct Reader {
    pieces: std::vec::IntoIter<Piece>,
    text: Vec<u8>,
    at: usize,
}

impl Reader {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    /// The values up to the closing `)`, or the end at depth 0.
    fn values(&mut self, depth: usize) -> Option<Vec<Value>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut out = Vec::new();
        loop {
            match self.peek() {
                None => match self.pieces.next() {
                    Some(Piece::Text(t)) => {
                        self.text = t;
                        self.at = 0;
                    }
                    Some(Piece::Literal(b)) => out.push(Value::Str(b)),
                    None => return (depth == 0).then_some(out),
                },
                Some(b' ') => self.at += 1,
                Some(b'(') => {
                    self.at += 1;
                    out.push(Value::List(self.values(depth + 1)?));
                }
                Some(b')') => {
                    self.at += 1;
                    return (depth > 0).then_some(out);
                }
                Some(b'"') => out.push(Value::Str(self.quoted()?)),
                Some(_) => out.push(self.atom()?),
            }
        }
    }

    fn quoted(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let mut s = Vec::new();
        loop {
            let mut b = self.peek()?;
            self.at += 1;
            if b == b'"' {
                return Some(s);
            }
            if b == b'\\' {
                b = self.peek()?;
                self.at += 1;
            }
            s.push(b);
        }
    }

    /// An atom; inside `[...]` spaces and parentheses belong to it.
    fn atom(&mut self) -> Option<Value> {
        let start = self.at;
        let mut section = false;
        while let Some(b) = self.peek() {
            match b {
                b'[' => section = true,
                b']' => section = false,
                b' ' | b'(' | b')' | b'"' if !section => break,
                _ => {}
            }
            self.at += 1;
        }
        let a = &self.text[start..self.at];
        (!section).then(|| Value::Atom(String::from_utf8_lossy(a).into_owned()))
    }
}

/// The values of a response; `None` if it is not well formed.
pub fn parse(pieces: Vec<Piece>) -> Option<Vec<Value>> {
    Reader {
        pieces: pieces.into_iter(),
        text: Vec::new(),
        at: 0,
    }
    .values(0)
}

/// A leaf of a message's MIME tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaf {
    /// The section of its body, e.g. `2` or `3.1`.
    pub body: String,
    /// The section of its MIME headers, e.g. `2.MIME`.
    pub headers: String,
    /// `type/subtype`, lower case.
    pub media_type: String,
    /// Whether a file name is given.
    pub named: bool,
    /// The encoded size in bytes.
    pub size: usize,
}

/// The header fields that describe a part that is a whole message's body.
const MIME_FIELDS: &str =
    "HEADER.FIELDS (CONTENT-TYPE CONTENT-TRANSFER-ENCODING CONTENT-DISPOSITION)";
const MAX_LEAVES: usize = 500;
const MAX_NESTING: usize = 16;

/// The leaves of a `BODYSTRUCTURE`, attached messages included. `None` if
/// it is not one, or nested beyond reason.
pub fn leaves(structure: &Value) -> Option<Vec<Leaf>> {
    let mut out = Vec::new();
    message(structure, "", &mut out, 0)?;
    Some(out)
}

fn join(path: &str, n: &str) -> String {
    if path.is_empty() {
        n.to_string()
    } else {
        format!("{path}.{n}")
    }
}

/// The body of a message at `path` (`""` for the message itself): its
/// children are `path.1`…, or it is the single part `path.1`.
fn message(v: &Value, path: &str, out: &mut Vec<Leaf>, depth: usize) -> Option<()> {
    if multipart(v)? {
        node(v, path, out, depth)
    } else {
        leaf(v, &join(path, "1"), join(path, MIME_FIELDS), out, depth)
    }
}

fn multipart(v: &Value) -> Option<bool> {
    Some(v.list()?.first()?.list().is_some())
}

fn node(v: &Value, path: &str, out: &mut Vec<Leaf>, depth: usize) -> Option<()> {
    if depth > MAX_NESTING {
        return None;
    }
    if !multipart(v)? {
        return leaf(v, path, join(path, "MIME"), out, depth);
    }
    for (i, child) in v
        .list()?
        .iter()
        .take_while(|c| c.list().is_some())
        .enumerate()
    {
        node(child, &join(path, &(i + 1).to_string()), out, depth + 1)?;
    }
    Some(())
}

fn leaf(v: &Value, path: &str, headers: String, out: &mut Vec<Leaf>, depth: usize) -> Option<()> {
    let l = v.list()?;
    let main = l.first()?.text()?.to_ascii_lowercase();
    let sub = l.get(1)?.text().unwrap_or_default().to_ascii_lowercase();
    // type subtype params id description encoding size envelope body lines
    if main == "message"
        && sub == "rfc822"
        && let Some(inner) = l.get(8).filter(|b| b.list().is_some())
    {
        return message(inner, path, out, depth + 1);
    }
    if out.len() >= MAX_LEAVES {
        return None;
    }
    out.push(Leaf {
        body: path.to_string(),
        headers,
        media_type: format!("{main}/{sub}"),
        named: l.iter().skip(2).any(|v| named(v, 0)),
        size: l.get(6).and_then(Value::number).unwrap_or(0) as usize,
    });
    Some(())
}

/// Whether a parameter list gives a `name` or `filename` (also in the
/// `name*0*` spelling).
fn named(v: &Value, depth: usize) -> bool {
    let Some(l) = v.list() else { return false };
    let key = |v: &Value| {
        v.text().is_some_and(|t| {
            let t = t.to_ascii_lowercase();
            t.starts_with("name") || t.starts_with("filename")
        })
    };
    l.iter().step_by(2).any(key) || (depth < 4 && l.iter().any(|v| named(v, depth + 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Vec<Piece> {
        vec![Piece::Text(s.as_bytes().to_vec())]
    }

    #[test]
    fn values_quotes_sections_and_literals() {
        let v = parse(vec![
            Piece::Text(br#"3 FETCH (UID 7 X "a \"b\" )" BODY[HEADER.FIELDS (A B)] "#.to_vec()),
            Piece::Literal(b"A: (1)\r\n".to_vec()),
            Piece::Text(b" N NIL)".to_vec()),
        ])
        .unwrap();
        assert_eq!(v[0].number(), Some(3));
        let Value::List(items) = &v[2] else { panic!() };
        assert_eq!(items[3], Value::Str(b"a \"b\" )".to_vec()));
        assert_eq!(items[4], Value::Atom("BODY[HEADER.FIELDS (A B)]".into()));
        assert_eq!(items[5], Value::Str(b"A: (1)\r\n".to_vec()));
        assert_eq!(items[7].text(), None);
    }

    #[test]
    fn broken_responses_do_not_parse() {
        for bad in ["(a", "a)", "\"a", "BODY[1", &"(".repeat(100_000)] {
            assert_eq!(parse(text(bad)), None);
        }
    }

    fn sections(s: &str) -> Vec<(String, String, String)> {
        let v = parse(text(s)).unwrap();
        leaves(&v[0])
            .unwrap()
            .into_iter()
            .map(|l| (l.body, l.headers, l.media_type))
            .collect()
    }

    #[test]
    fn part_numbers_follow_the_rfc() {
        // RFC 3501 6.4.5: a single-part message is part 1, its description is
        // in the message header.
        let one = sections(r#"("APPLICATION" "PDF" ("NAME" "a.pdf") NIL NIL "BASE64" 120)"#);
        assert_eq!(one[0].0, "1");
        assert_eq!(one[0].1, MIME_FIELDS);
        // Mixed: text, a PDF, a forwarded message with two parts, one with a
        // single part.
        let all = sections(concat!(
            r#"(("TEXT" "PLAIN" NIL NIL NIL "7BIT" 5 1)"#,
            r#"("APPLICATION" "PDF" NIL NIL NIL "BASE64" 120)"#,
            r#"("MESSAGE" "RFC822" NIL NIL NIL "7BIT" 900 (NIL NIL) "#,
            r#"(("TEXT" "PLAIN" NIL NIL NIL "7BIT" 5 1)("TEXT" "XML" NIL NIL NIL "BASE64" 90 2) "MIXED") 30)"#,
            r#"("MESSAGE" "RFC822" NIL NIL NIL "7BIT" 900 (NIL NIL) "#,
            r#"("APPLICATION" "XML" NIL NIL NIL "BASE64" 90) 30) "MIXED")"#
        ));
        let got: Vec<_> = all.iter().map(|l| (l.0.as_str(), l.1.as_str())).collect();
        let nested = format!("4.{MIME_FIELDS}");
        assert_eq!(
            got,
            [
                ("1", "1.MIME"),
                ("2", "2.MIME"),
                ("3.1", "3.1.MIME"),
                ("3.2", "3.2.MIME"),
                ("4.1", nested.as_str()),
            ]
        );
    }

    #[test]
    fn a_name_in_the_type_or_the_disposition_counts() {
        let v = parse(text(concat!(
            r#"("TEXT" "PLAIN" ("CHARSET" "name") NIL NIL "7BIT" 5 1 NIL NIL)"#,
            r#"("TEXT" "PLAIN" NIL NIL NIL "7BIT" 5 1 NIL ("ATTACHMENT" ("FILENAME*" "utf-8''a.xml")))"#
        )))
        .unwrap();
        assert!(!leaves(&v[0]).unwrap()[0].named);
        assert!(leaves(&v[1]).unwrap()[0].named);
    }
}
