//! Stream filters: the ones an attachment, object stream or
//! cross-reference stream can use.

use flate2::{Decompress, FlushDecompress, Status};

use crate::Error;
use crate::reader::hex;

type Result<T> = std::result::Result<T, Error>;

/// The most a single stream may decode to.
const MAX_DECODED: usize = 128 << 20;

/// `DecodeParms` of the Flate and LZW filters.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Predictor {
    pub(crate) kind: i64,
    pub(crate) colors: i64,
    pub(crate) bits: i64,
    pub(crate) columns: i64,
    pub(crate) early_change: bool,
}

impl Default for Predictor {
    fn default() -> Self {
        Predictor {
            kind: 1,
            colors: 1,
            bits: 8,
            columns: 1,
            early_change: true,
        }
    }
}

/// Applies one filter. The flag is false if the data was damaged and only
/// the part before the damage is returned.
pub(crate) fn decode(name: &[u8], data: &[u8], parms: &Predictor) -> Result<(Vec<u8>, bool)> {
    match name {
        b"FlateDecode" | b"Fl" => {
            let (out, ok) = inflate(data)?;
            Ok((undo_predictor(out, parms)?, ok))
        }
        b"LZWDecode" | b"LZW" => {
            let (out, ok) = lzw(data, parms.early_change)?;
            Ok((undo_predictor(out, parms)?, ok))
        }
        b"ASCIIHexDecode" | b"AHx" => Ok(ascii_hex(data)),
        b"ASCII85Decode" | b"A85" => Ok(ascii85(data)),
        b"RunLengthDecode" | b"RL" => run_length(data),
        other => Err(Error::UnsupportedFilter(
            String::from_utf8_lossy(other).into_owned(),
        )),
    }
}

fn inflate(data: &[u8]) -> Result<(Vec<u8>, bool)> {
    let (out, ok) = inflate_with(data, true)?;
    if ok || !out.is_empty() {
        return Ok((out, ok));
    }
    // A damaged zlib header: try the deflate data behind it.
    let raw = inflate_with(data.get(2..).unwrap_or_default(), false)?;
    Ok(if raw.0.is_empty() { (out, ok) } else { raw })
}

fn inflate_with(data: &[u8], zlib: bool) -> Result<(Vec<u8>, bool)> {
    let mut inflater = Decompress::new(zlib);
    let mut out = Vec::with_capacity(data.len().saturating_mul(4).clamp(1024, 1 << 20));
    loop {
        if out.len() == out.capacity() {
            out.reserve(out.len().max(1024));
        }
        let (read, written) = (inflater.total_in(), inflater.total_out());
        let rest = &data[usize::try_from(read).unwrap_or(data.len()).min(data.len())..];
        let status = inflater.decompress_vec(rest, &mut out, FlushDecompress::None);
        if out.len() > MAX_DECODED {
            return Err(Error::LimitExceeded);
        }
        match status {
            Ok(Status::StreamEnd) => return Ok((out, true)),
            Err(_) => return Ok((out, false)),
            Ok(_) => {
                let stalled = inflater.total_in() == read && inflater.total_out() == written;
                if stalled && out.len() < out.capacity() {
                    return Ok((out, false));
                }
            }
        }
    }
}

fn lzw(data: &[u8], early_change: bool) -> Result<(Vec<u8>, bool)> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let early = usize::from(early_change);
    // Each code is (start, length) of a run in the output: a code's string
    // is the previous string plus the byte after it.
    let mut table: Vec<(usize, usize)> = Vec::with_capacity(4096);
    let mut out: Vec<u8> = Vec::new();
    let mut previous: Option<(usize, usize)> = None;
    let (mut bits, mut filled, mut input) = (0u32, 0u32, data.iter());
    loop {
        let next = 258 + table.len() + usize::from(previous.is_some()) + early;
        let width = match next {
            0..=511 => 9,
            512..=1023 => 10,
            1024..=2047 => 11,
            _ => 12,
        };
        while filled < width {
            let Some(b) = input.next() else {
                return Ok((out, true));
            };
            bits = bits << 8 | u32::from(*b);
            filled += 8;
        }
        filled -= width;
        let code = (bits >> filled) as usize & ((1 << width) - 1);
        bits &= (1 << filled) - 1;
        if code == CLEAR {
            table.clear();
            previous = None;
            continue;
        }
        if code == END {
            return Ok((out, true));
        }
        if let Some((start, len)) = previous
            && table.len() < 4096 - 258
        {
            table.push((start, len + 1));
        }
        let start = out.len();
        if code < CLEAR {
            out.push(code as u8);
        } else {
            let Some(&(from, len)) = table.get(code - 258) else {
                return Ok((out, false));
            };
            // May overlap the bytes being written, so copy one by one.
            for i in from..from + len {
                let b = out[i];
                out.push(b);
            }
        }
        if out.len() > MAX_DECODED {
            return Err(Error::LimitExceeded);
        }
        previous = Some((start, out.len() - start));
    }
}

fn ascii_hex(data: &[u8]) -> (Vec<u8>, bool) {
    let end = data.iter().position(|b| *b == b'>').unwrap_or(data.len());
    let mut digits: Vec<u8> = data[..end].iter().filter_map(|b| hex(*b)).collect();
    if digits.len() % 2 == 1 {
        digits.push(0);
    }
    let out = digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| p[0] << 4 | p[1])
        .collect();
    (out, true)
}

fn ascii85(data: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(data.len() / 5 * 4);
    let mut group = [0u8; 5];
    let mut n = 0;
    for &b in data {
        match b {
            b'z' if n == 0 => out.extend([0; 4]),
            b'!'..=b'u' => {
                group[n] = b - b'!';
                n += 1;
                if n == 5 {
                    out.extend(ascii85_group(group));
                    n = 0;
                }
            }
            b'~' => break,
            _ if b.is_ascii_whitespace() || b == 0 => {}
            _ => return (out, false),
        }
    }
    if n > 1 {
        group[n..].fill(84);
        out.extend(&ascii85_group(group)[..n - 1]);
    }
    (out, true)
}

fn ascii85_group(group: [u8; 5]) -> [u8; 4] {
    group
        .iter()
        .fold(0u32, |acc, d| {
            acc.wrapping_mul(85).wrapping_add(u32::from(*d))
        })
        .to_be_bytes()
}

fn run_length(data: &[u8]) -> Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut rest = data;
    while let [length, tail @ ..] = rest {
        match *length {
            128 => return Ok((out, true)),
            n @ 0..=127 => {
                let n = usize::from(n) + 1;
                if tail.len() < n {
                    out.extend(tail);
                    return Ok((out, false));
                }
                out.extend(&tail[..n]);
                rest = &tail[n..];
            }
            n => {
                let [b, tail @ ..] = tail else {
                    return Ok((out, false));
                };
                out.extend(std::iter::repeat_n(*b, 257 - usize::from(n)));
                rest = tail;
            }
        }
        if out.len() > MAX_DECODED {
            return Err(Error::LimitExceeded);
        }
    }
    Ok((out, true))
}

/// Undoes the PNG predictors (10 to 15).
fn undo_predictor(data: Vec<u8>, parms: &Predictor) -> Result<Vec<u8>> {
    if parms.kind <= 1 {
        return Ok(data);
    }
    if parms.kind < 10 {
        return Err(Error::UnsupportedFilter("predictor 2 (TIFF)".into()));
    }
    let bits = parms
        .colors
        .checked_mul(parms.bits)
        .filter(|b| (1..=1024).contains(b));
    let row = bits
        .and_then(|b| parms.columns.checked_mul(b))
        .and_then(|b| usize::try_from(b).ok())
        .filter(|b| *b > 0)
        .map(|b| b.div_ceil(8));
    let (Some(bits), Some(row)) = (bits, row) else {
        return Err(Error::broken("bad predictor parameters"));
    };
    let pixel = usize::try_from(bits).unwrap_or(8).div_ceil(8);
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut previous: Option<usize> = None;
    let mut rest = &data[..];
    while let [kind, tail @ ..] = rest {
        let (line, next) = tail.split_at(row.min(tail.len()));
        rest = next;
        let start = out.len();
        for (i, b) in line.iter().enumerate() {
            let left = if i >= pixel {
                out[start + i - pixel]
            } else {
                0
            };
            let up = previous.map_or(0, |p| out[p + i]);
            let corner = match previous {
                Some(p) if i >= pixel => out[p + i - pixel],
                _ => 0,
            };
            let guess = match kind {
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => 0,
            };
            out.push(b.wrapping_add(guess));
        }
        previous = Some(start);
    }
    Ok(out)
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(corner));
    let p = a + b - c;
    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
    if pa <= pb && pa <= pc {
        left
    } else if pb <= pc {
        up
    } else {
        corner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(name: &[u8], data: &[u8]) -> Vec<u8> {
        let (out, ok) = decode(name, data, &Predictor::default()).unwrap();
        assert!(ok);
        out
    }

    #[test]
    fn decodes_text_filters() {
        assert_eq!(plain(b"ASCIIHexDecode", b"48 65 6C6c 6F>"), b"Hello");
        assert_eq!(
            plain(b"ASCII85Decode", b"87cURD]i,\"Ebo80~>"),
            b"Hello World!"
        );
        assert_eq!(
            plain(b"RunLengthDecode", &[1, b'a', b'b', 254, b'c', 128]),
            b"abccc"
        );
        assert!(decode(b"DCTDecode", b"", &Predictor::default()).is_err());
    }

    /// The example of ISO 32000-1, 7.4.4.2.
    #[test]
    fn decodes_lzw() {
        let coded = [0x80, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01];
        assert_eq!(
            plain(b"LZWDecode", &coded),
            [45, 45, 45, 45, 45, 65, 45, 45, 45, 66]
        );
    }

    #[test]
    fn undoes_png_predictors() {
        let parms = Predictor {
            kind: 12,
            columns: 3,
            ..Predictor::default()
        };
        let coded = vec![2, 1, 2, 3, 2, 1, 1, 1, 1, 5, 1, 1];
        assert_eq!(
            undo_predictor(coded, &parms).unwrap(),
            [1, 2, 3, 2, 3, 4, 5, 6, 7]
        );
        let huge = Predictor {
            columns: i64::MAX,
            ..parms
        };
        assert!(undo_predictor(vec![2, 1], &huge).is_err());
    }
}
