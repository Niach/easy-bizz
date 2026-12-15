//! A minimal, namespace-aware XML tree plus a string writer.
//!
//! The codecs parse a document into [`Element`]s once and then map the tree
//! to the model, which keeps every mapping a plain lookup. Writing goes
//! through [`Writer`], which only escapes and indents: the codecs decide the
//! element order.

use std::fmt::Write as _;

use quick_xml::NsReader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;

use crate::FormatError;

/// One element: its namespace URI, local name, attributes, child elements and
/// concatenated character data (mixed content is not used by e-invoices).
#[derive(Debug, Clone, Default)]
pub(crate) struct Element {
    pub ns: String,
    pub name: String,
    /// Attributes by local name (namespace declarations are dropped).
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    /// The first child with this local name in the namespace `ns`.
    pub fn child(&self, ns: &str, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name && c.ns == ns)
    }

    /// All children with this local name in the namespace `ns`.
    pub fn children<'a, 'b>(
        &'a self,
        ns: &'b str,
        name: &'b str,
    ) -> impl Iterator<Item = &'a Element> + use<'a, 'b> {
        self.children
            .iter()
            .filter(move |c| c.name == name && c.ns == ns)
    }

    /// An attribute by local name.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// How deep elements nest at most. Real invoices stay below 20; the codecs
/// walk the tree recursively.
const MAX_DEPTH: usize = 128;

/// Parses a UTF-8 document into its root element.
pub(crate) fn parse(bytes: &[u8]) -> Result<Element, FormatError> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|e| FormatError::NotXml {
        message: format!("not UTF-8: {e}"),
        position: e.valid_up_to() as u64,
    })?;
    let mut reader = NsReader::from_str(text);
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    let not_xml = |reader: &NsReader<&[u8]>, message: String| FormatError::NotXml {
        message,
        position: reader.buffer_position(),
    };
    loop {
        let (resolved, event) = match reader.read_resolved_event() {
            Ok((r, e)) => (ns_of(r), e),
            Err(e) => return Err(not_xml(&reader, e.to_string())),
        };
        match event {
            Event::Start(start) => {
                let el = open(&reader, resolved, &start)?;
                if root.is_some() {
                    return Err(not_xml(&reader, "content after the root element".into()));
                }
                if stack.len() == MAX_DEPTH {
                    let message = format!("elements nested deeper than {MAX_DEPTH}");
                    return Err(not_xml(&reader, message));
                }
                stack.push(el);
            }
            Event::Empty(start) => {
                let el = open(&reader, resolved, &start)?;
                close(&mut stack, &mut root, el, &reader)?;
            }
            Event::End(_) => {
                let el = stack
                    .pop()
                    .ok_or_else(|| not_xml(&reader, "unbalanced end tag".into()))?;
                close(&mut stack, &mut root, el, &reader)?;
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.xml10_content());
                } else if !t.xml10_content().trim().is_empty() {
                    return Err(not_xml(&reader, "text outside the root element".into()));
                }
            }
            Event::CData(c) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&c.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                let resolved = if r.is_char_ref() {
                    r.resolve_char_ref()
                        .map_err(|e| not_xml(&reader, e.to_string()))?
                        .map(String::from)
                } else {
                    resolve_predefined_entity(&r.xml10_content()).map(String::from)
                };
                let value = resolved.ok_or_else(|| {
                    not_xml(&reader, format!("unknown entity &{};", r.xml10_content()))
                })?;
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&value);
                }
            }
            Event::Eof => break,
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {}
        }
    }
    if !stack.is_empty() {
        return Err(not_xml(&reader, "unexpected end of document".into()));
    }
    root.ok_or_else(|| not_xml(&reader, "no root element".into()))
}

fn ns_of(r: ResolveResult<'_>) -> String {
    match r {
        ResolveResult::Bound(ns) => ns.into_inner().to_owned(),
        _ => String::new(),
    }
}

fn open(
    reader: &NsReader<&[u8]>,
    ns: String,
    start: &quick_xml::events::BytesStart<'_>,
) -> Result<Element, FormatError> {
    let mut attrs = Vec::new();
    for attr in start.attributes() {
        let attr = attr.map_err(|e| FormatError::NotXml {
            message: e.to_string(),
            position: reader.buffer_position(),
        })?;
        let key = attr.key.into_inner();
        if key == "xmlns" || key.starts_with("xmlns:") {
            continue;
        }
        let value = attr
            .normalized_value(quick_xml::XmlVersion::Explicit1_0)
            .map_err(|e| FormatError::NotXml {
                message: e.to_string(),
                position: reader.buffer_position(),
            })?;
        let local = attr.key.local_name().into_inner().to_owned();
        attrs.push((local, value.into_owned()));
    }
    Ok(Element {
        ns,
        name: start.local_name().into_inner().to_owned(),
        attrs,
        children: Vec::new(),
        text: String::new(),
    })
}

fn close(
    stack: &mut [Element],
    root: &mut Option<Element>,
    el: Element,
    reader: &NsReader<&[u8]>,
) -> Result<(), FormatError> {
    match stack.last_mut() {
        Some(parent) => parent.children.push(el),
        None if root.is_none() => *root = Some(el),
        None => {
            return Err(FormatError::NotXml {
                message: "more than one root element".into(),
                position: reader.buffer_position(),
            });
        }
    }
    Ok(())
}

/// An indenting XML writer over a `String`. Element names are written as
/// given (with their prefix); the caller declares namespaces on the root.
pub(crate) struct Writer {
    out: String,
    depth: usize,
    /// Open elements, and whether each has content yet (an element without
    /// content is closed as `<a/>`: empty content types allow no
    /// whitespace).
    open: Vec<(String, bool)>,
}

impl Writer {
    pub fn new() -> Self {
        Writer {
            out: String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"),
            depth: 0,
            open: Vec::new(),
        }
    }

    fn indent(&mut self) {
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }

    /// Opens `<name attrs…>`; close it with [`Writer::end`].
    pub fn start(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.child();
        self.indent();
        self.out.push('<');
        self.out.push_str(name);
        self.attrs(attrs);
        self.out.push('>');
        self.depth += 1;
        self.open.push((name.to_owned(), false));
    }

    /// Notes that the innermost open element gets content.
    fn child(&mut self) {
        if let Some((_, has_content)) = self.open.last_mut()
            && !*has_content
        {
            *has_content = true;
            self.out.push('\n');
        }
    }

    fn attrs(&mut self, attrs: &[(&str, &str)]) {
        for (k, v) in attrs {
            let _ = write!(self.out, " {k}=\"");
            escape_into(&mut self.out, v, true);
            self.out.push('"');
        }
    }

    /// Closes the element opened last.
    pub fn end(&mut self) {
        let (name, has_content) = self.open.pop().expect("end() without start()");
        self.depth -= 1;
        if has_content {
            self.indent();
            let _ = writeln!(self.out, "</{name}>");
        } else {
            self.out.pop();
            self.out.push_str("/>\n");
        }
    }

    /// Writes `<name attrs…>text</name>`.
    pub fn leaf(&mut self, name: &str, attrs: &[(&str, &str)], text: &str) {
        self.child();
        self.indent();
        self.out.push('<');
        self.out.push_str(name);
        self.attrs(attrs);
        self.out.push('>');
        escape_into(&mut self.out, text, false);
        let _ = writeln!(self.out, "</{name}>");
    }

    /// Writes a leaf if `text` is present.
    pub fn opt(&mut self, name: &str, text: Option<&str>) {
        if let Some(text) = text {
            self.leaf(name, &[], text);
        }
    }

    pub fn finish(self) -> String {
        debug_assert!(self.open.is_empty());
        self.out
    }
}

fn escape_into(out: &mut String, s: &str, attr: bool) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            '\n' if attr => out.push_str("&#10;"),
            '\t' if attr => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_namespaces_entities_and_attributes() {
        let doc = br#"<?xml version="1.0"?>
<a:root xmlns:a="urn:a" xmlns="urn:b"><child k="x &amp; y">1 &lt; 2 &#x41;<![CDATA[<z>]]></child><a:e/></a:root>"#;
        let root = parse(doc).unwrap();
        assert_eq!((root.ns.as_str(), root.name.as_str()), ("urn:a", "root"));
        let child = root.child("urn:b", "child").unwrap();
        assert_eq!(child.text, "1 < 2 A<z>");
        assert_eq!(child.attr("k"), Some("x & y"));
        assert!(root.child("urn:a", "e").is_some());
    }

    #[test]
    fn rejects_broken_documents() {
        for doc in [&b""[..], b"no xml", b"<a><b></a>", b"<a/><b/>", b"<a>"] {
            assert!(
                matches!(parse(doc), Err(FormatError::NotXml { .. })),
                "{:?}",
                String::from_utf8_lossy(doc)
            );
        }
    }

    #[test]
    fn writer_escapes_and_round_trips() {
        let mut w = Writer::new();
        w.start("r", &[("xmlns", "urn:r")]);
        w.leaf("v", &[("a", "\"<\n")], "a & b\r\n<c>");
        w.start("e", &[]);
        w.end();
        w.end();
        let xml = w.finish();
        assert!(xml.contains("<e/>"), "{xml}");
        let root = parse(xml.as_bytes()).unwrap();
        let v = root.child("urn:r", "v").unwrap();
        assert_eq!(v.text, "a & b\r\n<c>");
        assert_eq!(v.attr("a"), Some("\"<\n"));
    }
}
