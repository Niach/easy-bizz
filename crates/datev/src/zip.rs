//! A small ZIP writer and reader, enough for DATEV document packages.
//!
//! DATEV caps a package at 465 MB and a file at 20 MB, so ZIP64 is never
//! needed; entries are deflated (stored when deflating does not help).
//! The reader takes stored and deflated entries without encryption or
//! ZIP64, which is what packaging tools write for packages of that size.
//! `zip` is not in the workspace; `flate2` and `crc32fast` already are.

use std::io::{Read, Write};

use chrono::{Datelike, NaiveDateTime, Timelike};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

/// Builds a ZIP archive in memory.
pub struct ZipWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    entries: u16,
    time: u16,
    date: u16,
}

impl ZipWriter {
    /// A new archive whose entries carry `modified` as their time stamp.
    pub fn new(modified: NaiveDateTime) -> Self {
        let year = modified.year().clamp(1980, 2107) as u16;
        ZipWriter {
            out: Vec::new(),
            central: Vec::new(),
            entries: 0,
            time: ((modified.hour() as u16) << 11)
                | ((modified.minute() as u16) << 5)
                | (modified.second() as u16 / 2),
            date: ((year - 1980) << 9) | ((modified.month() as u16) << 5) | modified.day() as u16,
        }
    }

    /// Adds a file. Names are ASCII; sizes stay below 4 GiB.
    pub fn add(&mut self, name: &str, data: &[u8]) {
        assert!(name.is_ascii() && name.len() <= u16::MAX as usize);
        assert!(u32::try_from(data.len()).is_ok() && self.entries < u16::MAX);
        let crc = crc32fast::hash(data);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data).expect("in-memory write");
        let deflated = enc.finish().expect("in-memory write");
        let (method, body) = if deflated.len() < data.len() {
            (DEFLATED, deflated.as_slice())
        } else {
            (STORED, data)
        };
        let offset = u32::try_from(self.out.len()).expect("archive below 4 GiB");
        let mut local = Vec::new();
        put32(&mut local, LOCAL);
        put16(&mut local, 20); // version needed: 2.0 (deflate)
        put16(&mut local, 0); // flags
        put16(&mut local, method);
        put16(&mut local, self.time);
        put16(&mut local, self.date);
        put32(&mut local, crc);
        put32(&mut local, body.len() as u32);
        put32(&mut local, data.len() as u32);
        put16(&mut local, name.len() as u16);
        put16(&mut local, 0); // extra
        local.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(&local);
        self.out.extend_from_slice(body);

        let c = &mut self.central;
        put32(c, CENTRAL);
        put16(c, 20); // version made by: 2.0, MS-DOS
        put16(c, 20);
        put16(c, 0);
        put16(c, method);
        put16(c, self.time);
        put16(c, self.date);
        put32(c, crc);
        put32(c, body.len() as u32);
        put32(c, data.len() as u32);
        put16(c, name.len() as u16);
        put16(c, 0); // extra
        put16(c, 0); // comment
        put16(c, 0); // disk
        put16(c, 0); // internal attributes
        put32(c, 0); // external attributes
        put32(c, offset);
        c.extend_from_slice(name.as_bytes());
        self.entries += 1;
    }

    /// The finished archive.
    pub fn finish(mut self) -> Vec<u8> {
        let offset = u32::try_from(self.out.len()).expect("archive below 4 GiB");
        let size = self.central.len() as u32;
        self.out.extend_from_slice(&self.central);
        let o = &mut self.out;
        put32(o, END);
        put16(o, 0);
        put16(o, 0);
        put16(o, self.entries);
        put16(o, self.entries);
        put32(o, size);
        put32(o, offset);
        put16(o, 0); // comment
        self.out
    }
}

fn put16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn put32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// One file read from an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name as stored (bytes as Latin-1 when not UTF-8).
    pub name: String,
    /// The uncompressed contents.
    pub data: Vec<u8>,
}

fn get16(b: &[u8], at: usize) -> Result<u16, String> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| "truncated archive".to_owned())
}

fn get32(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| "truncated archive".to_owned())
}

/// Reads every entry of an archive; no entry may unpack to more than
/// `max_entry` bytes.
pub fn read(zip: &[u8], max_entry: usize) -> Result<Vec<Entry>, String> {
    let search_from = zip.len().saturating_sub(22 + u16::MAX as usize);
    let end = (search_from..zip.len().saturating_sub(21))
        .rev()
        .find(|&i| get32(zip, i) == Ok(END))
        .ok_or("not a ZIP archive (no end of central directory)")?;
    if get16(zip, end + 4)? != 0 || get16(zip, end + 6)? != 0 {
        return Err("multi-disk archives are not supported".into());
    }
    let count = get16(zip, end + 10)? as usize;
    let mut at = get32(zip, end + 16)? as usize;
    if count == u16::MAX as usize || at == u32::MAX as usize {
        return Err("ZIP64 archives are not supported (DATEV packages stay below 465 MB)".into());
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if get32(zip, at)? != CENTRAL {
            return Err("broken central directory".into());
        }
        let flags = get16(zip, at + 8)?;
        let method = get16(zip, at + 10)?;
        let crc = get32(zip, at + 16)?;
        let csize = get32(zip, at + 20)? as usize;
        let usize_ = get32(zip, at + 24)? as usize;
        let name_len = get16(zip, at + 28)? as usize;
        let extra_len = get16(zip, at + 30)? as usize;
        let comment_len = get16(zip, at + 32)? as usize;
        let local = get32(zip, at + 42)? as usize;
        let raw_name = zip
            .get(at + 46..at + 46 + name_len)
            .ok_or("truncated archive")?;
        let name = match std::str::from_utf8(raw_name) {
            Ok(s) => s.to_owned(),
            Err(_) => raw_name.iter().map(|&b| char::from(b)).collect(),
        };
        at += 46 + name_len + extra_len + comment_len;
        if flags & 1 != 0 {
            return Err(format!("{name}: encrypted entries are not supported"));
        }
        if usize_ > max_entry {
            return Err(format!(
                "{name}: unpacks to {usize_} bytes, more than {max_entry}"
            ));
        }
        if get32(zip, local)? != LOCAL {
            return Err(format!("{name}: broken local header"));
        }
        let data_at =
            local + 30 + get16(zip, local + 26)? as usize + get16(zip, local + 28)? as usize;
        let body = zip
            .get(data_at..data_at + csize)
            .ok_or_else(|| format!("{name}: truncated data"))?;
        let data = match method {
            STORED => body.to_vec(),
            DEFLATED => {
                let mut out = Vec::with_capacity(usize_);
                DeflateDecoder::new(body)
                    .take(usize_ as u64 + 1)
                    .read_to_end(&mut out)
                    .map_err(|e| format!("{name}: {e}"))?;
                out
            }
            m => return Err(format!("{name}: compression method {m} is not supported")),
        };
        if data.len() != usize_ || crc32fast::hash(&data) != crc {
            return Err(format!("{name}: size or CRC does not match"));
        }
        entries.push(Entry { name, data });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 7)
            .unwrap()
            .and_hms_opt(9, 30, 0)
            .unwrap();
        let mut w = ZipWriter::new(at);
        let xml = "<a>".repeat(1000);
        w.add("document.xml", xml.as_bytes());
        w.add("x.pdf", b"%PDF");
        w.add("empty.txt", b"");
        let zip = w.finish();
        let e = read(&zip, 1 << 20).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].name, "document.xml");
        assert_eq!(e[0].data, xml.as_bytes());
        assert_eq!(e[1].data, b"%PDF");
        assert!(e[2].data.is_empty());
        assert!(read(&zip, 10).is_err(), "size limit");
        assert!(read(b"no zip", 10).is_err());
    }
}
