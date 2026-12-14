//! Helpers that run inside the worker and need no permission: CSV, JSON,
//! XML, ZIP, text, SHA-256, decimals, dates.

use std::io::{Cursor, Read};

use chrono::{DateTime, NaiveDate, NaiveDateTime, SecondsFormat};
use rhai::{Array, Blob, Dynamic, Engine, EvalAltResult, INT, Map};
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::Limits;
use crate::convert::{from_json, to_json};
use crate::engine::throw;
use crate::error::{ErrorKind, HostError};

type R<T> = Result<T, Box<EvalAltResult>>;

fn parse_err(what: &str, e: impl std::fmt::Display) -> Box<EvalAltResult> {
    throw(HostError::parse(format!("{what}: {e}")))
}

/// Parses CSV (RFC 4180 quoting, CRLF or LF) into records.
pub(crate) fn csv_records(
    text: &str,
    delimiter: char,
    quote: char,
) -> Result<Vec<Vec<String>>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    let mut chars = text.chars().peekable();
    let mut line = 1;
    while let Some(c) = chars.next() {
        if quoted {
            if c == quote {
                if chars.peek() == Some(&quote) {
                    field.push(quote);
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                if c == '\n' {
                    line += 1;
                }
                field.push(c);
            }
            continue;
        }
        match c {
            c if c == quote && field.is_empty() && !was_quoted => {
                quoted = true;
                was_quoted = true;
            }
            c if c == delimiter => {
                record.push(std::mem::take(&mut field));
                was_quoted = false;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                record.push(std::mem::take(&mut field));
                was_quoted = false;
                if !(record.len() == 1 && record[0].is_empty()) {
                    records.push(std::mem::take(&mut record));
                }
                record.clear();
                line += 1;
            }
            c => field.push(c),
        }
    }
    if quoted {
        return Err(format!("unterminated quote (line {line})"));
    }
    if !field.is_empty() || !record.is_empty() || was_quoted {
        record.push(field);
        records.push(record);
    }
    Ok(records)
}

fn opt_char(opts: &Map, key: &str, default: char) -> R<char> {
    match opts.get(key) {
        None => Ok(default),
        Some(v) => {
            let s = v.to_string();
            let mut cs = s.chars();
            match (cs.next(), cs.next()) {
                (Some(c), None) => Ok(c),
                _ => Err(throw(HostError::invalid(format!(
                    "csv_parse: {key} must be one character"
                )))),
            }
        }
    }
}

fn csv_parse(text: &str, opts: &Map) -> R<Array> {
    let delimiter = opt_char(opts, "delimiter", ',')?;
    let quote = opt_char(opts, "quote", '"')?;
    let header = match opts.get("header") {
        None => true,
        Some(v) => v
            .as_bool()
            .map_err(|_| throw(HostError::invalid("csv_parse: header must be a boolean")))?,
    };
    let records = csv_records(text, delimiter, quote).map_err(|e| parse_err("csv_parse", e))?;
    if !header {
        return Ok(records
            .into_iter()
            .map(|r| Dynamic::from_array(r.into_iter().map(Dynamic::from).collect()))
            .collect());
    }
    let mut it = records.into_iter();
    let Some(names) = it.next() else {
        return Ok(Array::new());
    };
    let mut out = Array::new();
    for (i, r) in it.enumerate() {
        if r.len() > names.len() {
            return Err(parse_err(
                "csv_parse",
                format!(
                    "record {} has {} values, the header {}",
                    i + 2,
                    r.len(),
                    names.len()
                ),
            ));
        }
        let mut m = Map::new();
        for (k, name) in names.iter().enumerate() {
            m.insert(
                name.as_str().into(),
                Dynamic::from(r.get(k).cloned().unwrap_or_default()),
            );
        }
        out.push(Dynamic::from_map(m));
    }
    Ok(out)
}

/// Compact JSON with sorted keys.
pub(crate) fn canonical_json(v: &Value, out: &mut String) {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                canonical_json(&o[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical_json(x, out);
            }
            out.push(']');
        }
        v => out.push_str(&v.to_string()),
    }
}

fn xml_node(n: roxmltree::Node<'_, '_>) -> Dynamic {
    let mut m = Map::new();
    m.insert(
        "name".into(),
        Dynamic::from(n.tag_name().name().to_string()),
    );
    m.insert(
        "ns".into(),
        Dynamic::from(n.tag_name().namespace().unwrap_or_default().to_string()),
    );
    let mut attrs = Map::new();
    for a in n.attributes() {
        attrs.insert(a.name().into(), Dynamic::from(a.value().to_string()));
    }
    m.insert("attrs".into(), Dynamic::from_map(attrs));
    let text: String = n
        .children()
        .filter(roxmltree::Node::is_text)
        .filter_map(|t| t.text())
        .collect();
    m.insert("text".into(), Dynamic::from(text.trim().to_string()));
    let children: Array = n
        .children()
        .filter(roxmltree::Node::is_element)
        .map(xml_node)
        .collect();
    m.insert("children".into(), Dynamic::from_array(children));
    Dynamic::from_map(m)
}

fn xml_children(node: &Map) -> R<Array> {
    node.get("children")
        .and_then(|c| c.read_lock::<Array>().map(|a| a.clone()))
        .ok_or_else(|| throw(HostError::invalid("not an xml_parse node")))
}

fn xml_find_all(node: &Map, path: &str) -> R<Array> {
    let mut current = vec![Dynamic::from_map(node.clone())];
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        let mut next = Vec::new();
        for n in &current {
            let Some(m) = n.read_lock::<Map>() else {
                continue;
            };
            for c in xml_children(&m)? {
                let hit = c
                    .read_lock::<Map>()
                    .is_some_and(|cm| cm.get("name").is_some_and(|x| x.to_string() == seg));
                if hit {
                    next.push(c);
                }
            }
        }
        current = next;
    }
    Ok(current)
}

fn zip_archive(bytes: &[u8]) -> R<zip::ZipArchive<Cursor<&[u8]>>> {
    zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| parse_err("zip", e))
}

fn zip_read(bytes: &[u8], name: &str, max: usize) -> R<Blob> {
    let mut a = zip_archive(bytes)?;
    let mut f = match a.by_name(name) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => {
            return Err(throw(HostError::new(
                ErrorKind::NotFound,
                format!("no entry {name} in the ZIP"),
            )));
        }
        Err(e) => return Err(parse_err("zip_read", e)),
    };
    let too_large = || {
        throw(HostError::new(
            ErrorKind::TooLarge,
            format!("{name} is larger than {max} bytes"),
        ))
    };
    if f.size() > max as u64 {
        return Err(too_large());
    }
    let mut out = Vec::new();
    (&mut f)
        .take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| parse_err("zip_read", e))?;
    if out.len() > max {
        return Err(too_large());
    }
    Ok(out)
}

/// Parses a decimal with `.` or `,` as the separator (the last one when
/// both appear; the other groups digits).
pub(crate) fn parse_decimal(s: &str) -> Result<Decimal, String> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let t = t.strip_prefix('+').unwrap_or(&t);
    let normal = match (t.rfind('.'), t.rfind(',')) {
        (Some(d), Some(c)) if c > d => t.replace('.', "").replace(',', "."),
        (Some(_), Some(_)) => t.replace(',', ""),
        (None, Some(_)) => t.replace(',', "."),
        _ => t.to_string(),
    };
    normal
        .parse::<Decimal>()
        .map_err(|_| format!("{s:?} is not a number"))
}

fn places(p: INT) -> R<u32> {
    u32::try_from(p)
        .ok()
        .filter(|p| *p <= 28)
        .ok_or_else(|| throw(HostError::invalid(format!("places {p} is not 0 to 28"))))
}

fn round(d: Decimal, p: u32) -> Decimal {
    d.round_dp_with_strategy(p, RoundingStrategy::MidpointAwayFromZero)
}

fn iso_date(s: &str) -> R<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|e| parse_err(&format!("date {s:?}"), e))
}

fn datetime_parse(text: &str, format: &str) -> R<String> {
    let bad = |e: &dyn std::fmt::Display| parse_err(&format!("datetime {text:?}"), e);
    if format == "rfc3339" {
        if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
            return Ok(dt.to_rfc3339_opts(SecondsFormat::AutoSi, true));
        }
        return NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
            .map(|n| n.format("%Y-%m-%dT%H:%M:%S%.f").to_string())
            .map_err(|e| bad(&e));
    }
    if let Ok(dt) = DateTime::parse_from_str(text, format) {
        return Ok(dt.to_rfc3339_opts(SecondsFormat::AutoSi, true));
    }
    NaiveDateTime::parse_from_str(text, format)
        .map(|n| n.format("%Y-%m-%dT%H:%M:%S%.f").to_string())
        .map_err(|e| bad(&e))
}

/// Registers the helpers.
pub(crate) fn register(engine: &mut Engine, limits: &Limits) {
    engine.register_fn("csv_parse", |text: &str| csv_parse(text, &Map::new()));
    engine.register_fn("csv_parse", |text: &str, opts: Map| csv_parse(text, &opts));

    engine.register_fn("json_parse", |text: &str| -> R<Dynamic> {
        let v: Value = serde_json::from_str(text).map_err(|e| parse_err("json_parse", e))?;
        Ok(from_json(&v))
    });
    engine.register_fn("json_encode", |value: Dynamic| -> R<String> {
        let v = to_json(&value).map_err(throw)?;
        let mut s = String::new();
        canonical_json(&v, &mut s);
        Ok(s)
    });

    engine.register_fn("xml_parse", |text: &str| -> R<Dynamic> {
        let opts = roxmltree::ParsingOptions {
            allow_dtd: true,
            ..roxmltree::ParsingOptions::default()
        };
        let doc = roxmltree::Document::parse_with_options(text, opts)
            .map_err(|e| parse_err("xml_parse", e))?;
        Ok(xml_node(doc.root_element()))
    });
    engine.register_fn("xml_find_all", |node: Map, path: &str| {
        xml_find_all(&node, path)
    });
    engine.register_fn("xml_text", |node: Map, path: &str| -> R<String> {
        Ok(xml_find_all(&node, path)?
            .first()
            .and_then(|n| {
                n.read_lock::<Map>()
                    .and_then(|m| m.get("text").map(ToString::to_string))
            })
            .unwrap_or_default())
    });

    engine.register_fn("zip_list", |archive: &mut Blob| -> R<Array> {
        let mut a = zip_archive(archive)?;
        let mut out = Array::new();
        for i in 0..a.len() {
            let f = a.by_index_raw(i).map_err(|e| parse_err("zip_list", e))?;
            if f.is_file() {
                let mut m = Map::new();
                let name = f.name().map_err(|e| parse_err("zip_list", e))?.to_string();
                m.insert("name".into(), Dynamic::from(name));
                m.insert(
                    "size".into(),
                    Dynamic::from_int(INT::try_from(f.size()).unwrap_or(INT::MAX)),
                );
                out.push(Dynamic::from_map(m));
            }
        }
        Ok(out)
    });
    let max = limits.max_zip_entry_bytes;
    engine.register_fn("zip_read", move |archive: &mut Blob, name: &str| {
        zip_read(archive, name, max)
    });

    engine.register_fn("text_utf8", |bytes: &mut Blob| -> R<String> {
        let b = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        String::from_utf8(b.to_vec()).map_err(|e| parse_err("text_utf8", e))
    });
    engine.register_fn("text_latin1", |bytes: &mut Blob| -> String {
        bytes.iter().map(|&b| char::from(b)).collect()
    });
    engine.register_fn("utf8_bytes", |text: &str| -> Blob {
        text.as_bytes().to_vec()
    });
    engine.register_fn("sha256_hex", |data: &mut Blob| -> String {
        hex(&Sha256::digest(data.as_slice()))
    });
    engine.register_fn("sha256_hex", |data: &str| -> String {
        hex(&Sha256::digest(data.as_bytes()))
    });

    engine.register_fn("dec", |v: &str| -> R<Decimal> {
        parse_decimal(v).map_err(|e| parse_err("dec", e))
    });
    engine.register_fn("dec", |v: INT| -> Decimal { Decimal::from(v) });
    engine.register_fn("dec", |v: Decimal| -> Decimal { v });
    engine.register_fn("dec_round", |v: Decimal, p: INT| -> R<Decimal> {
        Ok(round(v, places(p)?))
    });
    engine.register_fn("dec_str", |v: Decimal, p: INT| -> R<String> {
        let p = places(p)?;
        let mut r = round(v, p);
        r.rescale(p);
        Ok(r.to_string())
    });

    engine.register_fn("date_parse", |text: &str, format: &str| -> R<String> {
        NaiveDate::parse_and_remainder(text, format)
            .map(|(d, _)| d.format("%Y-%m-%d").to_string())
            .map_err(|e| parse_err(&format!("date {text:?}"), e))
    });
    engine.register_fn("datetime_parse", datetime_parse);
    engine.register_fn("date_add_days", |date: &str, days: INT| -> R<String> {
        iso_date(date)?
            .checked_add_signed(chrono::Duration::days(days))
            .map(|d| d.format("%Y-%m-%d").to_string())
            .ok_or_else(|| throw(HostError::invalid("date out of range")))
    });
    engine.register_fn("date_diff_days", |from: &str, to: &str| -> R<INT> {
        Ok((iso_date(to)? - iso_date(from)?).num_days())
    });
    engine.register_fn("date_format", |date: &str, format: &str| -> R<String> {
        use std::fmt::Write as _;
        let d = iso_date(date)?;
        let mut s = String::new();
        write!(s, "{}", d.format(format)).map_err(|_| parse_err("date_format", format))?;
        Ok(s)
    });
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_newlines_and_crlf() {
        let r = csv_records(
            "a;b\r\n\"x;\"\"y\"\"\";2\r\n\"multi\nline\";3\r\n",
            ';',
            '"',
        )
        .unwrap();
        assert_eq!(
            r,
            vec![
                vec!["a".to_string(), "b".into()],
                vec!["x;\"y\"".into(), "2".into()],
                vec!["multi\nline".into(), "3".into()],
            ]
        );
        assert!(csv_records("\"open", ',', '"').is_err());
        assert_eq!(
            csv_records("", ',', '"').unwrap(),
            Vec::<Vec<String>>::new()
        );
        assert_eq!(
            csv_records("\u{feff}a\n", ',', '"').unwrap(),
            vec![vec!["a".to_string()]]
        );
    }

    #[test]
    fn decimals_take_a_comma_or_a_point() {
        let d = |s| parse_decimal(s).unwrap().to_string();
        assert_eq!(d("12,50"), "12.50");
        assert_eq!(d("12.50"), "12.50");
        assert_eq!(d("1.234,56"), "1234.56");
        assert_eq!(d("1,234.56"), "1234.56");
        assert_eq!(d("-0,5"), "-0.5");
        assert!(parse_decimal("zwölf").is_err());
        assert_eq!(round("2.345".parse().unwrap(), 2).to_string(), "2.35");
        assert_eq!(round("-2.345".parse().unwrap(), 2).to_string(), "-2.35");
    }

    #[test]
    fn json_is_canonical() {
        let v: Value = serde_json::from_str(r#"{"b":[1,{"d":2,"c":3}],"a":"x"}"#).unwrap();
        let mut s = String::new();
        canonical_json(&v, &mut s);
        assert_eq!(s, r#"{"a":"x","b":[1,{"c":3,"d":2}]}"#);
    }
}
