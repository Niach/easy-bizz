//! What may leave for the bank: messages that read, and nothing else.
//!
//! The protocol library can do more than easy-bizz ever wants to. So the
//! last station before the network takes every message apart and lets it pass
//! only if each segment is on the list below. What it does not understand it
//! holds back.

/// The segments of a message that reads: its envelope and signature, the
/// login, the TAN dialogue, balance and transactions, the goodbye.
const READING: [&str; 14] = [
    "HNHBK", "HNVSK", "HNVSD", "HNHBS", "HNSHK", "HNSHA", "HKIDN", "HKVVB", "HKSYN", "HKTAN",
    "HKSAL", "HKCAZ", "HKKAZ", "HKEND",
];

/// The message is held back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Held;

struct Segment<'a> {
    code: &'a [u8],
    texts: Vec<&'a [u8]>,
    binaries: Vec<&'a [u8]>,
}

/// Whether `message` only reads.
pub(crate) fn only_reads(message: &[u8]) -> Result<(), Held> {
    let segments_of = |bytes| segments(bytes).ok_or(Held);
    let outside = segments_of(message)?;
    let is = |s: Option<&Segment<'_>>, code: &[u8]| s.is_some_and(|s| s.code == code);
    if !is(outside.first(), b"HNHBK") || !is(outside.last(), b"HNHBS") {
        return Err(Held);
    }
    let mut inside = 0;
    for segment in outside {
        check(&segment)?;
        if segment.code == b"HNVSD" {
            let [content] = segment.binaries[..] else {
                return Err(Held);
            };
            inside += 1;
            for segment in segments_of(content)? {
                check(&segment)?;
                // One envelope, not one in the other.
                if segment.code == b"HNVSD" {
                    return Err(Held);
                }
            }
        }
    }
    (inside == 1).then_some(()).ok_or(Held)
}

fn check(segment: &Segment<'_>) -> Result<(), Held> {
    let reads = |code: &[u8]| READING.iter().any(|r| r.as_bytes() == code);
    if !reads(segment.code) {
        return Err(Held);
    }
    // A TAN is for a segment, and that one has to read too.
    let order = |t: &&&[u8]| t.len() == 5 && t.starts_with(b"HK");
    let tan = segment.code == b"HKTAN";
    if tan && !segment.texts.iter().filter(order).all(|t| reads(t)) {
        return Err(Held);
    }
    Ok(())
}

/// The segments of a message: elements between `+` and `:`, `'` at the end,
/// `?` before a sign that is meant as such, `@4@....` for bytes.
fn segments(message: &[u8]) -> Option<Vec<Segment<'_>>> {
    let mut all = Vec::new();
    let mut rest = message;
    while !rest.is_empty() {
        let mut texts = Vec::new();
        let mut binaries = Vec::new();
        loop {
            let end = if let Some(bytes) = rest.strip_prefix(b"@") {
                let digits = bytes.iter().position(|b| *b == b'@')?;
                let length = std::str::from_utf8(&bytes[..digits]).ok()?;
                if !length.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let bytes = &bytes[digits + 1..];
                let length: usize = length.parse().ok()?;
                binaries.push(bytes.get(..length)?);
                rest = &bytes[length..];
                0
            } else {
                let end = text_end(rest)?;
                texts.push(&rest[..end]);
                end
            };
            let sign = *rest.get(end)?;
            rest = &rest[end + 1..];
            match sign {
                b'\'' => break,
                b'+' | b':' => {}
                _ => return None,
            }
        }
        let code = *texts.first()?;
        all.push(Segment {
            code,
            texts,
            binaries,
        });
    }
    Some(all)
}

fn text_end(text: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        match text.get(at)? {
            b'?' => at += 2,
            b'+' | b':' | b'\'' => return Some(at),
            b'@' => return None,
            _ => at += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(inside: &str) -> Vec<u8> {
        format!(
            "HNHBK:1:3+000000000123+300+0+1'HNVSK:998:3+PIN:1+@8@\0'+:?@\0\0:5'HNVSD:999:1+@{}@{inside}'HNHBS:5:1+1'",
            inside.len()
        )
        .into_bytes()
    }

    #[test]
    fn reading_passes() {
        for inside in [
            "HNSHK:2:4+PIN:1'HKIDN:3:2+280:12345678+user?+?'?@1+0'HKVVB:4:3+0+0+0+X+1'HKTAN:5:7+4+HKIDN'HNSHA:6:2+1++pin?:'",
            "HNSHK:2:4+1'HKCAZ:3:1+DE1::::+urn?:iso+N'HKTAN:4:7+4+HKCAZ'HNSHA:5:2+1'",
            "HKKAZ:3:7+1'",
            "HKSAL:3:7+1'",
            "HKEND:3:1+1'",
        ] {
            assert_eq!(only_reads(&message(inside)), Ok(()), "{inside}");
        }
    }

    #[test]
    fn orders_are_held_back() {
        // Transfers, collected and instant ones, direct debits, standing
        // orders and scheduled transfers, and whatever comes next.
        for order in [
            "HKCCS", "HKCCM", "HKIPZ", "HKIPM", "HKCSE", "HKCSA", "HKCSL", "HKCDE", "HKCDN",
            "HKCDL", "HKDSE", "HKDME", "HKBSE", "HKVPP", "HKVPA", "HKAOM", "HKPAE", "HKXYZ",
            "hkccs", "",
        ] {
            let inside = format!("HNSHK:2:4+1'{order}:3:1+DE1+@3@abc'HNSHA:4:2+1'");
            assert_eq!(only_reads(&message(&inside)), Err(Held), "{order}");
            let bare = format!("{order}:3:1+DE1'");
            let outside = [message("HKSAL:3:7+1'"), bare.into_bytes()].concat();
            assert_eq!(only_reads(&outside), Err(Held), "{order} outside");
        }
        let tan = message("HKTAN:3:7+4+HKCCS'");
        assert_eq!(only_reads(&tan), Err(Held));
    }

    #[test]
    fn what_is_not_understood_is_held_back() {
        let whole = message("HKSAL:3:7+1'");
        for cut in 0..whole.len() {
            assert_eq!(only_reads(&whole[..cut]), Err(Held), "cut at {cut}");
        }
        for inside in [
            "HKSAL:3:7+@9@1'",
            "HKSAL:3:7+1@2'",
            "HKSAL:3:7+@+1@a'",
            "HKSAL",
        ] {
            assert_eq!(only_reads(&message(inside)), Err(Held), "{inside}");
        }
        let nested = String::from_utf8(message("HKCCS:3:1+1'")).unwrap();
        assert_eq!(only_reads(&message(&nested)), Err(Held));
        assert_eq!(only_reads(b"HKSAL:3:7+1'"), Err(Held), "no envelope");
    }
}
