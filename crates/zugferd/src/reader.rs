//! A small, defensive PDF object reader: just enough to walk from the
//! trailer to the embedded files.
//!
//! The input is untrusted. Three rules keep it safe:
//!
//! - every byte that is scanned, parsed or decoded is charged to one work
//!   budget ([`Pdf::charge`]), so no construction loops forever;
//! - parsing depth and reference depth are bounded, so the stack is;
//! - decoded streams are capped, so a decompression bomb ends in
//!   [`Error::LimitExceeded`].
//!
//! Real files often have a wrong cross-reference table. Every object is
//! checked against the number it is expected to have, and [`Pdf::rebuild`]
//! indexes the file by scanning it instead.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use crate::Error;
use crate::filters;

type Result<T> = std::result::Result<T, Error>;

/// Nesting depth of arrays and dictionaries.
const MAX_NESTING: usize = 64;
/// How deep objects may depend on each other while one is being read (an
/// object in an object stream whose length is a reference, …).
const MAX_DEPTH: usize = 16;
/// Work every document may cause, on top of [`WORK_PER_BYTE`].
const WORK_BASE: u64 = 256 << 20;
const WORK_PER_BYTE: u64 = 32;

/// A dictionary. Keys are the decoded name bytes without the slash.
pub(crate) type Dict = BTreeMap<Vec<u8>, Obj>;

/// A PDF object.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Obj {
    Null,
    Bool,
    Int(i64),
    Real,
    Str(Vec<u8>),
    Name(Vec<u8>),
    Array(Vec<Obj>),
    Dict(Dict),
    /// A stream: its dictionary and the offset of its first data byte.
    Stream(Dict, usize),
    Ref(u32),
}

impl Obj {
    pub(crate) fn as_int(&self) -> Option<i64> {
        match self {
            Obj::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub(crate) fn as_name(&self) -> Option<&[u8]> {
        match self {
            Obj::Name(n) => Some(n),
            _ => None,
        }
    }

    /// The dictionary of a dictionary or stream.
    pub(crate) fn as_dict(&self) -> Option<&Dict> {
        match self {
            Obj::Dict(d) | Obj::Stream(d, _) => Some(d),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Entry {
    /// At a byte offset of the file.
    Offset(usize),
    /// In the object stream with this number.
    InStream(u32),
    Free,
}

struct ObjStm {
    data: Vec<u8>,
    /// Object number → offset into `data`.
    offsets: HashMap<u32, usize>,
}

/// An opened PDF.
pub(crate) struct Pdf<'a> {
    data: &'a [u8],
    /// Where `%PDF-` starts; some files have junk before it, and then their
    /// offsets may count from either place.
    base: usize,
    xref: HashMap<u32, Entry>,
    pub(crate) trailer: Dict,
    object_streams: HashMap<u32, Rc<ObjStm>>,
    work: u64,
    depth: usize,
    pub(crate) rebuilt: bool,
}

impl<'a> Pdf<'a> {
    /// Opens a document by its cross-reference data, or by scanning the file
    /// if that is unusable.
    pub(crate) fn open(data: &'a [u8]) -> Result<Pdf<'a>> {
        let head = &data[..data.len().min(8192)];
        let base = find(head, b"%PDF-").ok_or(Error::NotAPdf)?;
        let mut pdf = Pdf {
            data,
            base,
            xref: HashMap::new(),
            trailer: Dict::new(),
            object_streams: HashMap::new(),
            work: WORK_BASE + WORK_PER_BYTE * data.len() as u64,
            depth: 0,
            rebuilt: false,
        };
        match pdf.read_xref_chain() {
            Ok(()) if pdf.trailer.contains_key(b"Root".as_slice()) => {}
            Err(Error::LimitExceeded) => return Err(Error::LimitExceeded),
            _ => pdf.rebuild()?,
        }
        Ok(pdf)
    }

    /// Takes `n` bytes of work from the budget.
    pub(crate) fn charge(&mut self, n: usize) -> Result<()> {
        self.work = self
            .work
            .checked_sub(n as u64)
            .ok_or(Error::LimitExceeded)?;
        Ok(())
    }

    /// Follows references until something else turns up. Missing objects
    /// are null, as PDF defines.
    pub(crate) fn resolve(&mut self, obj: &Obj) -> Result<Obj> {
        let mut cur = obj.clone();
        for _ in 0..MAX_DEPTH {
            match cur {
                Obj::Ref(num) => cur = self.object(num)?,
                other => return Ok(other),
            }
        }
        Err(Error::broken("a chain of references does not end"))
    }

    /// The resolved value of `key`, null if absent.
    pub(crate) fn get(&mut self, dict: &Dict, key: &str) -> Result<Obj> {
        match dict.get(key.as_bytes()) {
            Some(v) => self.resolve(v),
            None => Ok(Obj::Null),
        }
    }

    /// The object with this number, null if there is none.
    pub(crate) fn object(&mut self, num: u32) -> Result<Obj> {
        self.charge(64)?;
        if self.depth >= MAX_DEPTH {
            return Err(Error::broken("objects depend on each other in a circle"));
        }
        self.depth += 1;
        let result = self.object_inner(num);
        self.depth -= 1;
        result
    }

    fn object_inner(&mut self, num: u32) -> Result<Obj> {
        match self.xref.get(&num).copied() {
            None | Some(Entry::Free) => Ok(Obj::Null),
            Some(Entry::Offset(offset)) => match self.object_at(offset) {
                Ok((n, obj)) if n == num => Ok(obj),
                Err(Error::LimitExceeded) => Err(Error::LimitExceeded),
                first => {
                    if self.base > 0
                        && let Ok((n, obj)) = self.object_at(offset.saturating_add(self.base))
                        && n == num
                    {
                        return Ok(obj);
                    }
                    Err(match first {
                        Err(e) => e,
                        Ok(_) => Error::broken(format!("object {num} is not where it should be")),
                    })
                }
            },
            Some(Entry::InStream(container)) => {
                let stream = self.object_stream(container)?;
                let offset = *stream
                    .offsets
                    .get(&num)
                    .ok_or_else(|| Error::broken(format!("object {num} is missing")))?;
                let mut lexer = Lexer::new(&stream.data, offset);
                let obj = lexer.object(0);
                self.charge(lexer.pos.saturating_sub(offset))?;
                obj
            }
        }
    }

    fn object_stream(&mut self, num: u32) -> Result<Rc<ObjStm>> {
        if let Some(s) = self.object_streams.get(&num) {
            return Ok(s.clone());
        }
        if !matches!(self.xref.get(&num), Some(Entry::Offset(_))) {
            return Err(Error::broken(format!("object stream {num} is missing")));
        }
        let Obj::Stream(dict, start) = self.object(num)? else {
            return Err(Error::broken(format!("object {num} is not a stream")));
        };
        let first = self.get(&dict, "First")?.as_int();
        let first = first
            .and_then(|f| usize::try_from(f).ok())
            .ok_or_else(|| Error::broken("object stream without First"))?;
        let data = self.decode(&dict, start)?.0;
        let mut offsets = HashMap::new();
        let mut lexer = Lexer::new(&data, 0);
        while lexer.pos < first {
            let (Some(n), Some(off)) = (lexer.uint(), lexer.uint()) else {
                break;
            };
            if let (Ok(n), Ok(off)) = (u32::try_from(n), usize::try_from(off)) {
                offsets.insert(n, first.saturating_add(off));
            }
        }
        self.charge(first.min(data.len()))?;
        let stream = Rc::new(ObjStm { data, offsets });
        self.object_streams.insert(num, stream.clone());
        Ok(stream)
    }

    /// Parses `N G obj …` at `offset`.
    fn object_at(&mut self, offset: usize) -> Result<(u32, Obj)> {
        if offset >= self.data.len() {
            return Err(Error::broken("an offset points past the end of the file"));
        }
        let mut lexer = Lexer::new(self.data, offset);
        let result = lexer.indirect_object();
        let used = lexer.pos.saturating_sub(offset);
        self.charge(used)?;
        result
    }

    /// The raw bytes of a stream. The length is checked against
    /// `endstream`, and searched for if it is wrong.
    fn raw_stream(&mut self, dict: &Dict, start: usize) -> Result<&'a [u8]> {
        let data = self.data;
        let length = match self.get(dict, "Length") {
            Ok(v) => v.as_int().and_then(|l| usize::try_from(l).ok()),
            Err(Error::LimitExceeded) => return Err(Error::LimitExceeded),
            Err(_) => None,
        };
        if let Some(end) = length.and_then(|l| start.checked_add(l))
            && end <= data.len()
        {
            let mut lexer = Lexer::new(data, end);
            lexer.skip_space();
            if data[lexer.pos..].starts_with(b"endstream") {
                return Ok(&data[start..end]);
            }
        }
        let rest = data.get(start..).unwrap_or_default();
        let found = find(rest, b"endstream");
        self.charge(found.unwrap_or(rest.len()))?;
        let mut body = match found {
            Some(at) => &rest[..at],
            None => return Err(Error::broken("a stream is cut off")),
        };
        if let Some(b) = body.strip_suffix(b"\n") {
            body = b;
        }
        Ok(body.strip_suffix(b"\r").unwrap_or(body))
    }

    /// Decodes a stream. The flag says whether the data was intact; damaged
    /// data is returned as far as it decodes.
    pub(crate) fn decode(&mut self, dict: &Dict, start: usize) -> Result<(Vec<u8>, bool)> {
        let raw = self.raw_stream(dict, start)?;
        self.charge(raw.len())?;
        let names = match self.get(dict, "Filter")? {
            Obj::Name(n) => vec![n],
            Obj::Array(items) => {
                let mut names = Vec::new();
                for item in &items {
                    match self.resolve(item)? {
                        Obj::Name(n) => names.push(n),
                        _ => return Err(Error::broken("a filter has no name")),
                    }
                }
                names
            }
            _ => Vec::new(),
        };
        let parms = match self.get(dict, "DecodeParms")? {
            Obj::Array(items) => items,
            other => vec![other],
        };
        let mut data = raw.to_vec();
        let mut intact = true;
        for (i, name) in names.iter().enumerate() {
            let parms = match parms.get(i) {
                Some(p) => self.resolve(p)?,
                None => Obj::Null,
            };
            let predictor = match &parms {
                Obj::Dict(d) => {
                    let mut int = |key, default| -> Result<i64> {
                        Ok(self.get(d, key)?.as_int().unwrap_or(default))
                    };
                    filters::Predictor {
                        kind: int("Predictor", 1)?,
                        colors: int("Colors", 1)?,
                        bits: int("BitsPerComponent", 8)?,
                        columns: int("Columns", 1)?,
                        early_change: int("EarlyChange", 1)? != 0,
                    }
                }
                _ => filters::Predictor::default(),
            };
            let (out, ok) = filters::decode(name, &data, &predictor)?;
            self.charge(out.len())?;
            intact &= ok;
            data = out;
        }
        Ok((data, intact))
    }

    /// Reads every cross-reference section, newest first.
    fn read_xref_chain(&mut self) -> Result<()> {
        let tail = self.data.len().saturating_sub(4096);
        let at =
            rfind(&self.data[tail..], b"startxref").ok_or_else(|| Error::broken("no startxref"))?;
        let offset = Lexer::new(self.data, tail + at + 9)
            .uint()
            .ok_or_else(|| Error::broken("no startxref offset"))?;
        let mut next = Some(offset);
        let mut seen = HashSet::new();
        while let Some(offset) = next.take() {
            if !seen.insert(offset) {
                break;
            }
            let offset = usize::try_from(offset).unwrap_or(usize::MAX);
            let dict = self.read_xref_section(offset)?;
            let int = |key: &str| {
                dict.get(key.as_bytes())
                    .and_then(Obj::as_int)
                    .and_then(|o| u64::try_from(o).ok())
            };
            // Hybrid files: the stream holds what old readers must not see.
            if let Some(hybrid) = int("XRefStm")
                && seen.insert(hybrid)
            {
                self.read_xref_section(usize::try_from(hybrid).unwrap_or(usize::MAX))?;
            }
            next = int("Prev");
            self.merge_trailer(dict);
        }
        Ok(())
    }

    /// Adds the keys of an older trailer.
    fn merge_trailer(&mut self, dict: Dict) {
        for (k, v) in dict {
            self.trailer.entry(k).or_insert(v);
        }
    }

    fn read_xref_section(&mut self, offset: usize) -> Result<Dict> {
        for start in [offset, offset.saturating_add(self.base)] {
            if start >= self.data.len() {
                continue;
            }
            let mut lexer = Lexer::new(self.data, start);
            lexer.skip_space();
            if lexer.eat(b"xref") {
                let result = self.read_xref_table(&mut lexer);
                self.charge(lexer.pos - start)?;
                return result;
            }
            if let Ok((_, Obj::Stream(dict, body))) = self.object_at(start) {
                return self.read_xref_stream(dict, body);
            }
        }
        Err(Error::broken(
            "no cross-reference table where one should be",
        ))
    }

    fn read_xref_table(&mut self, lexer: &mut Lexer) -> Result<Dict> {
        while let Some(first) = lexer.uint() {
            let count = lexer
                .uint()
                .ok_or_else(|| Error::broken("bad cross-reference table"))?;
            let mut first = first;
            for i in 0..count {
                let (Some(offset), Some(generation)) = (lexer.uint(), lexer.uint()) else {
                    return Err(Error::broken("bad cross-reference table"));
                };
                lexer.skip_space();
                let used = lexer.eat(b"n");
                if !used && !lexer.eat(b"f") {
                    return Err(Error::broken("bad cross-reference table"));
                }
                // A common mistake: the free head of the list, object 0,
                // numbered 1.
                if i == 0 && first == 1 && !used && offset == 0 && generation == 65535 {
                    first = 0;
                }
                let Ok(num) = u32::try_from(first.saturating_add(i)) else {
                    continue;
                };
                let entry = match usize::try_from(offset) {
                    Ok(offset) if used => Entry::Offset(offset),
                    _ => Entry::Free,
                };
                self.xref.entry(num).or_insert(entry);
            }
        }
        lexer.skip_space();
        if !lexer.eat(b"trailer") {
            return Err(Error::broken("no trailer"));
        }
        match lexer.object(0)? {
            Obj::Dict(d) => Ok(d),
            _ => Err(Error::broken("no trailer")),
        }
    }

    fn read_xref_stream(&mut self, dict: Dict, body: usize) -> Result<Dict> {
        let bad = || Error::broken("bad cross-reference stream");
        let ints = |pdf: &mut Self, key: &str| -> Result<Option<Vec<u64>>> {
            let Obj::Array(items) = pdf.get(&dict, key)? else {
                return Ok(None);
            };
            items
                .iter()
                .map(|i| i.as_int().and_then(|i| u64::try_from(i).ok()))
                .collect::<Option<Vec<_>>>()
                .map(Some)
                .ok_or_else(bad)
        };
        let widths = ints(self, "W")?.ok_or_else(bad)?;
        if widths.len() < 3 || widths.iter().any(|w| *w > 8) {
            return Err(bad());
        }
        let widths: Vec<usize> = widths.iter().map(|w| *w as usize).collect();
        let row: usize = widths.iter().sum();
        if row == 0 {
            return Err(bad());
        }
        let size = dict.get(b"Size".as_slice()).and_then(Obj::as_int);
        let index = match ints(self, "Index")? {
            Some(i) => i,
            None => vec![0, u64::try_from(size.unwrap_or(0)).unwrap_or(0)],
        };
        let data = self.decode(&dict, body)?.0;
        let mut rows = data.chunks_exact(row);
        'sections: for section in index.as_chunks::<2>().0 {
            for i in 0..section[1] {
                let Some(bytes) = rows.next() else {
                    break 'sections;
                };
                let field = |from: usize, width: usize| {
                    bytes[from..from + width]
                        .iter()
                        .fold(0u64, |acc, b| (acc << 8) | u64::from(*b))
                };
                let kind = if widths[0] == 0 {
                    1
                } else {
                    field(0, widths[0])
                };
                let value = field(widths[0], widths[1]);
                let Ok(num) = u32::try_from(section[0].saturating_add(i)) else {
                    continue;
                };
                let entry = match kind {
                    0 => Entry::Free,
                    1 => usize::try_from(value).map_or(Entry::Free, Entry::Offset),
                    2 => u32::try_from(value).map_or(Entry::Free, Entry::InStream),
                    _ => continue,
                };
                self.xref.entry(num).or_insert(entry);
            }
        }
        Ok(dict)
    }

    /// Rebuilds the object index by scanning the file for `N G obj`, for
    /// files whose cross-reference data is missing or wrong. Later
    /// definitions replace earlier ones, as in an incremental update.
    pub(crate) fn rebuild(&mut self) -> Result<()> {
        self.rebuilt = true;
        self.xref.clear();
        self.object_streams.clear();
        self.trailer.clear();
        let data = self.data;
        self.charge(data.len())?;
        let mut trailers = Vec::new();
        let mut positions: HashMap<u32, usize> = HashMap::new();
        let mut at = 0;
        while let Some(i) = data[at..].iter().position(|b| matches!(b, b'o' | b't')) {
            let here = at + i;
            at = here + 1;
            if data[here..].starts_with(b"obj") {
                if let Some((num, start)) = object_header_before(data, here) {
                    self.xref.insert(num, Entry::Offset(start));
                    positions.insert(num, start);
                }
            } else if data[here..].starts_with(b"trailer") {
                let mut lexer = Lexer::new(data, here + 7);
                let parsed = lexer.object(0);
                self.charge(lexer.pos - here)?;
                if let Ok(Obj::Dict(d)) = parsed {
                    trailers.push((here, d));
                }
            }
        }
        // Object streams, and the trailer keys of cross-reference streams.
        let mut containers = Vec::new();
        let mut catalog = None;
        let mut objects: Vec<(usize, u32)> = positions.iter().map(|(n, p)| (*p, *n)).collect();
        objects.sort_unstable();
        for (pos, num) in &objects {
            let obj = match self.object(*num) {
                Ok(o) => o,
                Err(Error::LimitExceeded) => return Err(Error::LimitExceeded),
                Err(_) => continue,
            };
            let Some(dict) = obj.as_dict() else { continue };
            match dict.get(b"Type".as_slice()).and_then(Obj::as_name) {
                Some(b"ObjStm") => containers.push((*pos, *num)),
                Some(b"XRef") => trailers.push((*pos, dict.clone())),
                Some(b"Catalog") => catalog = Some(*num),
                _ => {}
            }
        }
        trailers.sort_by_key(|(pos, _)| *pos);
        for (_, dict) in trailers.into_iter().rev() {
            self.merge_trailer(dict);
        }
        if self.is_encrypted() {
            return Ok(());
        }
        for (pos, container) in containers {
            let stream = match self.object_stream(container) {
                Ok(s) => s,
                Err(Error::LimitExceeded) => return Err(Error::LimitExceeded),
                Err(_) => continue,
            };
            self.charge(stream.offsets.len() * 16)?;
            for num in stream.offsets.keys() {
                if positions.get(num).is_none_or(|p| *p < pos) {
                    positions.insert(*num, pos);
                    self.xref.insert(*num, Entry::InStream(container));
                }
            }
        }
        if !self.trailer.contains_key(b"Root".as_slice()) {
            if catalog.is_none() {
                let mut compressed: Vec<u32> = self
                    .xref
                    .iter()
                    .filter(|(_, e)| matches!(e, Entry::InStream(_)))
                    .map(|(n, _)| *n)
                    .collect();
                compressed.sort_unstable();
                for num in compressed {
                    match self.object(num) {
                        Ok(Obj::Dict(d))
                            if d.get(b"Type".as_slice()).and_then(Obj::as_name)
                                == Some(b"Catalog") =>
                        {
                            catalog = Some(num);
                        }
                        Err(Error::LimitExceeded) => return Err(Error::LimitExceeded),
                        _ => {}
                    }
                }
            }
            let num = catalog.ok_or_else(|| Error::broken("no document catalog"))?;
            self.trailer.insert(b"Root".to_vec(), Obj::Ref(num));
        }
        Ok(())
    }

    /// Whether the trailer names an encryption dictionary.
    pub(crate) fn is_encrypted(&self) -> bool {
        !matches!(
            self.trailer.get(b"Encrypt".as_slice()),
            None | Some(Obj::Null)
        )
    }
}

/// For `obj` at `at`: the object number and start of `N G obj`.
fn object_header_before(data: &[u8], at: usize) -> Option<(u32, usize)> {
    let mut pos = at;
    let mut number = |spaces_needed: bool| -> Option<(u64, usize)> {
        let before = pos;
        while pos > 0 && before - pos < 16 && is_space(data[pos - 1]) {
            pos -= 1;
        }
        if spaces_needed && pos == before {
            return None;
        }
        let end = pos;
        while pos > 0 && end - pos < 10 && data[pos - 1].is_ascii_digit() {
            pos -= 1;
        }
        let text = std::str::from_utf8(&data[pos..end]).ok()?;
        Some((text.parse().ok()?, pos))
    };
    number(false)?;
    let (num, start) = number(true)?;
    Some((u32::try_from(num).ok()?, start))
}

/// The first position of `needle`.
pub(crate) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let first = needle[0];
    let mut at = 0;
    while let Some(i) = haystack[at..].iter().position(|b| *b == first) {
        if haystack[at + i..].starts_with(needle) {
            return Some(at + i);
        }
        at += i + 1;
    }
    None
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

struct Lexer<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Lexer {
            data,
            pos: pos.min(data.len()),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    /// Skips white space and comments.
    fn skip_space(&mut self) {
        while let Some(b) = self.peek() {
            if b == b'%' {
                while let Some(b) = self.peek() {
                    if matches!(b, b'\r' | b'\n') {
                        break;
                    }
                    self.pos += 1;
                }
            } else if is_space(b) {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn eat(&mut self, token: &[u8]) -> bool {
        let hit = self.data[self.pos..].starts_with(token);
        if hit {
            self.pos += token.len();
        }
        hit
    }

    /// An unsigned integer token. Nothing is consumed if there is none.
    fn uint(&mut self) -> Option<u64> {
        let start = self.pos;
        self.skip_space();
        let token = self.regular();
        let value = std::str::from_utf8(token)
            .ok()
            .filter(|t| t.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|t| t.parse().ok());
        if value.is_none() {
            self.pos = start;
        }
        value
    }

    /// The run of regular characters from here.
    fn regular(&mut self) -> &'a [u8] {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if is_space(b) || is_delimiter(b) {
                break;
            }
            self.pos += 1;
        }
        &self.data[start..self.pos]
    }

    /// `N G obj <object>`, with the start of the data if it is a stream.
    fn indirect_object(&mut self) -> Result<(u32, Obj)> {
        let header = (|| {
            let num = u32::try_from(self.uint()?).ok()?;
            self.uint()?;
            self.skip_space();
            self.eat(b"obj").then_some(num)
        })();
        let num = header.ok_or_else(|| Error::broken("no object where one should be"))?;
        let obj = self.object(0)?;
        if let Obj::Dict(dict) = obj {
            self.skip_space();
            if !self.eat(b"stream") {
                return Ok((num, Obj::Dict(dict)));
            }
            // CR LF or LF; a lone CR is wrong but seen.
            self.eat(b"\r");
            self.eat(b"\n");
            return Ok((num, Obj::Stream(dict, self.pos)));
        }
        Ok((num, obj))
    }

    fn object(&mut self, depth: usize) -> Result<Obj> {
        if depth > MAX_NESTING {
            return Err(Error::broken("objects are nested too deeply"));
        }
        self.skip_space();
        let Some(b) = self.peek() else {
            return Err(Error::broken("an object is cut off"));
        };
        match b {
            b'/' => {
                self.pos += 1;
                Ok(Obj::Name(self.name()))
            }
            b'(' => self.literal_string(),
            b'<' if self.data[self.pos..].starts_with(b"<<") => {
                self.pos += 2;
                self.dict(depth)
            }
            b'<' => self.hex_string(),
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    if self.eat(b"]") {
                        return Ok(Obj::Array(items));
                    }
                    items.push(self.object(depth + 1)?);
                }
            }
            b'0'..=b'9' => {
                let start = self.pos;
                if let Some(num) = self.uint() {
                    let after = self.pos;
                    // `N G R` is a reference.
                    if self.uint().is_some() {
                        self.skip_space();
                        if self.regular() == b"R"
                            && let Ok(num) = u32::try_from(num)
                        {
                            return Ok(Obj::Ref(num));
                        }
                    }
                    self.pos = after;
                    return Ok(i64::try_from(num).map_or(Obj::Real, Obj::Int));
                }
                self.pos = start;
                self.regular();
                Ok(Obj::Real)
            }
            b'+' | b'-' | b'.' => {
                let token = self.regular();
                let int = std::str::from_utf8(token)
                    .ok()
                    .and_then(|t| t.parse::<i64>().ok());
                Ok(int.map_or(Obj::Real, Obj::Int))
            }
            _ => match self.regular() {
                b"true" | b"false" => Ok(Obj::Bool),
                b"null" => Ok(Obj::Null),
                _ => Err(Error::broken("unexpected token in an object")),
            },
        }
    }

    /// The entries up to `>>`.
    fn dict(&mut self, depth: usize) -> Result<Obj> {
        let mut dict = Dict::new();
        loop {
            self.skip_space();
            if self.eat(b">>") {
                return Ok(Obj::Dict(dict));
            }
            if !self.eat(b"/") {
                return Err(Error::broken("a dictionary key is not a name"));
            }
            let key = self.name();
            self.skip_space();
            // `/Key >>`: a missing value, seen in the wild.
            if self.data[self.pos..].starts_with(b">>") {
                continue;
            }
            let value = self.object(depth + 1)?;
            dict.insert(key, value);
        }
    }

    /// A name after its slash, with `#xx` decoded.
    fn name(&mut self) -> Vec<u8> {
        let raw = self.regular();
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'#'
                && let (Some(h), Some(l)) = (
                    raw.get(i + 1).and_then(|b| hex(*b)),
                    raw.get(i + 2).and_then(|b| hex(*b)),
                )
            {
                out.push(h << 4 | l);
                i += 3;
            } else {
                out.push(raw[i]);
                i += 1;
            }
        }
        out
    }

    fn hex_string(&mut self) -> Result<Obj> {
        self.pos += 1;
        let mut digits = Vec::new();
        while let Some(b) = self.peek() {
            self.pos += 1;
            if b == b'>' {
                if digits.len() % 2 == 1 {
                    digits.push(0);
                }
                return Ok(Obj::Str(
                    digits
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|p| p[0] << 4 | p[1])
                        .collect(),
                ));
            }
            digits.extend(hex(b));
        }
        Err(Error::broken("a string is cut off"))
    }

    fn literal_string(&mut self) -> Result<Obj> {
        self.pos += 1;
        let mut out = Vec::new();
        let mut open = 1usize;
        while let Some(b) = self.peek() {
            self.pos += 1;
            match b {
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        return Ok(Obj::Str(out));
                    }
                }
                b'\\' => {
                    let Some(e) = self.peek() else { break };
                    self.pos += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            self.eat(b"\n");
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut value = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.peek() {
                                    Some(d @ b'0'..=b'7') => {
                                        value = value * 8 + u32::from(d - b'0');
                                        self.pos += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push((value & 0xff) as u8);
                        }
                        other => out.push(other),
                    }
                    continue;
                }
                _ => {}
            }
            out.push(b);
        }
        Err(Error::broken("a string is cut off"))
    }
}

pub(crate) fn hex(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Obj> {
        Lexer::new(text.as_bytes(), 0).object(0)
    }

    #[test]
    fn parses_objects() {
        assert_eq!(parse(" 12 0 R").unwrap(), Obj::Ref(12));
        assert_eq!(parse("-7").unwrap(), Obj::Int(-7));
        assert_eq!(parse("1.5").unwrap(), Obj::Real);
        assert_eq!(parse("/A#20B").unwrap(), Obj::Name(b"A B".to_vec()));
        assert_eq!(
            parse(r"(a\(b\)\101 (c))").unwrap(),
            Obj::Str(b"a(b)A (c)".to_vec())
        );
        assert_eq!(parse("<FEFF 4>").unwrap(), Obj::Str(vec![0xfe, 0xff, 0x40]));
        let Obj::Dict(d) = parse("<</A[1 2 0 R]/B<</C null>>/D>>").unwrap() else {
            panic!("no dict");
        };
        assert_eq!(
            d[b"A".as_slice()],
            Obj::Array(vec![Obj::Int(1), Obj::Ref(2)])
        );
        assert!(parse("<</A 1").is_err());
        assert!(parse("(abc").is_err());
        assert!(parse(&"[".repeat(100_000)).is_err());
    }

    #[test]
    fn finds_object_headers() {
        let data = b"xx 12 0 obj";
        assert_eq!(object_header_before(data, 8), Some((12, 3)));
        assert_eq!(object_header_before(b"endobj", 3), None);
        assert_eq!(object_header_before(b"0 obj", 2), None);
    }
}
