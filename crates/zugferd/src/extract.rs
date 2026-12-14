//! Reading the invoice XML out of a ZUGFeRD / Factur-X PDF.

use std::collections::HashSet;

use crate::Error;
use crate::reader::{Dict, Obj, Pdf};

/// The file names an invoice XML is embedded under, best first: ZUGFeRD 2.1+
/// and Factur-X, ZUGFeRD's XRECHNUNG profile, ZUGFeRD 1.0 and 2.0. Compared
/// without case.
pub const INVOICE_FILE_NAMES: [&str; 3] = ["factur-x.xml", "xrechnung.xml", "zugferd-invoice.xml"];

/// The invoice XML found in a PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Embedded {
    /// The attachment's file name, as written in the PDF.
    pub file_name: String,
    /// The XML, as embedded. It is not parsed or checked; give it to
    /// [`einvoice::read`].
    pub xml: Vec<u8>,
    /// `AFRelationship` (`Alternative`, `Data`, `Source`, …), if given.
    pub relationship: Option<String>,
    /// The names of the other attachments, such as delivery notes.
    pub other_files: Vec<String>,
}

/// One embedded file.
struct Attachment {
    name: String,
    relationship: Option<String>,
    dict: Dict,
    start: usize,
}

/// Finds the embedded invoice XML of a PDF, `None` if the PDF has none.
///
/// The PDF may come from anywhere: damaged files give an error, and reading
/// is bounded in time and memory. Encrypted files give
/// [`Error::Encrypted`].
pub fn extract(pdf: &[u8]) -> Result<Option<Embedded>, Error> {
    let mut pdf = Pdf::open(pdf)?;
    match find_invoice(&mut pdf) {
        Err(Error::Broken(_)) if !pdf.rebuilt => {
            pdf.rebuild()?;
            find_invoice(&mut pdf)
        }
        result => result,
    }
}

fn find_invoice(pdf: &mut Pdf) -> Result<Option<Embedded>, Error> {
    if pdf.is_encrypted() {
        return Err(Error::Encrypted);
    }
    let (files, damage) = attachments(pdf)?;
    let rank = |file: &Attachment| {
        let name = file.name.rsplit(['/', '\\']).next().unwrap_or_default();
        INVOICE_FILE_NAMES
            .iter()
            .position(|known| name.trim().eq_ignore_ascii_case(known))
    };
    let best = files
        .iter()
        .enumerate()
        .filter_map(|(i, file)| Some((rank(file)?, i)))
        .min();
    let Some((_, best)) = best else {
        // An unreadable attachment may have been the invoice.
        return damage.map_or(Ok(None), Err);
    };
    let file = &files[best];
    let (xml, intact) = pdf.decode(&file.dict, file.start)?;
    // Writers with a wrong checksum are common, cut-off data is not XML.
    if !intact && !xml.trim_ascii_end().ends_with(b">") {
        return Err(Error::broken(format!("{} is damaged", file.name)));
    }
    Ok(Some(Embedded {
        file_name: file.name.clone(),
        xml,
        relationship: file.relationship.clone(),
        other_files: files
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != best)
            .map(|(_, f)| f.name.clone())
            .collect(),
    }))
}

/// Every embedded file of the document: the `EmbeddedFiles` name tree and
/// the catalog's associated files. An attachment that cannot be read is
/// skipped and reported as the second value.
fn attachments(pdf: &mut Pdf) -> Result<(Vec<Attachment>, Option<Error>), Error> {
    let root = pdf.trailer.get(b"Root".as_slice()).cloned();
    let root = pdf.resolve(&root.unwrap_or(Obj::Null))?;
    let Obj::Dict(catalog) = root else {
        return Err(Error::broken("no document catalog"));
    };
    let mut specs: Vec<(Option<Vec<u8>>, Obj)> = Vec::new();
    let mut damage = None;
    let mut note = |e: Error| match e {
        Error::LimitExceeded => Err(e),
        e => {
            damage.get_or_insert(e);
            Ok(())
        }
    };

    match pdf.get(&catalog, "Names") {
        Ok(Obj::Dict(names)) => {
            let tree = names.get(b"EmbeddedFiles".as_slice()).cloned();
            let mut queue: Vec<Obj> = tree.into_iter().collect();
            let mut seen = HashSet::new();
            while let Some(node) = queue.pop() {
                if let Obj::Ref(num) = node
                    && !seen.insert(num)
                {
                    continue;
                }
                let node = match pdf.resolve(&node) {
                    Ok(Obj::Dict(d)) => d,
                    Ok(_) => continue,
                    Err(e) => {
                        note(e)?;
                        continue;
                    }
                };
                match pdf.get(&node, "Names") {
                    Ok(Obj::Array(pairs)) => {
                        for pair in pairs.as_chunks::<2>().0 {
                            let key = match pdf.resolve(&pair[0]) {
                                Ok(Obj::Str(s)) => Some(s),
                                Ok(_) => None,
                                Err(e) => {
                                    note(e)?;
                                    None
                                }
                            };
                            specs.push((key, pair[1].clone()));
                        }
                    }
                    Ok(_) => {}
                    Err(e) => note(e)?,
                }
                match pdf.get(&node, "Kids") {
                    Ok(Obj::Array(kids)) => queue.extend(kids.into_iter().rev()),
                    Ok(_) => {}
                    Err(e) => note(e)?,
                }
            }
        }
        Ok(_) => {}
        Err(e) => note(e)?,
    }
    match pdf.get(&catalog, "AF") {
        Ok(Obj::Array(items)) => specs.extend(items.into_iter().map(|i| (None, i))),
        Ok(_) => {}
        Err(e) => note(e)?,
    }

    let mut files = Vec::new();
    let mut starts = HashSet::new();
    for (key, spec) in specs {
        match attachment(pdf, key, &spec) {
            Ok(Some(file)) => {
                if starts.insert(file.start) {
                    files.push(file);
                }
            }
            Ok(None) => {}
            Err(e) => note(e)?,
        }
    }
    Ok((files, damage))
}

/// Reads a file specification, `None` if it does not embed a file.
fn attachment(
    pdf: &mut Pdf,
    key: Option<Vec<u8>>,
    spec: &Obj,
) -> Result<Option<Attachment>, Error> {
    let Obj::Dict(spec) = pdf.resolve(spec)? else {
        return Ok(None);
    };
    let Obj::Dict(ef) = pdf.get(&spec, "EF")? else {
        return Ok(None);
    };
    let mut stream = None;
    for key in ["UF", "F", "Unix", "DOS", "Mac"] {
        if let Obj::Stream(dict, start) = pdf.get(&ef, key)? {
            stream = Some((dict, start));
            break;
        }
    }
    let Some((dict, start)) = stream else {
        return Err(Error::broken("an attachment has no data"));
    };
    let mut name = None;
    for key in ["UF", "F", "Unix", "DOS", "Mac"] {
        if let Obj::Str(s) = pdf.get(&spec, key)? {
            name = Some(s);
            break;
        }
    }
    let name = name.or(key).unwrap_or_default();
    let relationship = pdf.get(&spec, "AFRelationship")?;
    Ok(Some(Attachment {
        name: text(&name),
        relationship: relationship
            .as_name()
            .map(|n| String::from_utf8_lossy(n).into_owned()),
        dict,
        start,
    }))
}

/// Decodes a PDF text string: UTF-16 or UTF-8 with a byte order mark, else
/// PDFDocEncoding (read as Latin-1, which differs in a few symbols only).
fn text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| unit([p[0], p[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => match std::str::from_utf8(bytes) {
            Ok(s) => s.to_owned(),
            Err(_) => bytes.iter().map(|b| char::from(*b)).collect(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::text;

    #[test]
    fn decodes_text_strings() {
        assert_eq!(text(b"factur-x.xml"), "factur-x.xml");
        assert_eq!(text(&[0xFE, 0xFF, 0, b'a', 0, 0xE4]), "aä");
        assert_eq!(text(&[b'a', 0xE4]), "aä");
    }
}
