//! Rhai values ⇄ JSON: maps, arrays, strings, numbers, booleans, `()`;
//! a blob is `{"$bytes": base64}`, a decimal its string.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use rhai::{Array, Blob, Dynamic, Map};
use serde_json::{Map as JsonMap, Value};

use crate::error::HostError;

/// The JSON key of an encoded blob.
pub const BYTES: &str = "$bytes";

/// A blob as JSON.
pub fn bytes_to_json(bytes: &[u8]) -> Value {
    let mut m = JsonMap::new();
    m.insert(BYTES.into(), Value::String(B64.encode(bytes)));
    Value::Object(m)
}

/// The bytes of `{"$bytes": base64}`, if it is one.
pub fn json_to_bytes(v: &Value) -> Option<Result<Vec<u8>, HostError>> {
    let o = v.as_object()?;
    if o.len() != 1 {
        return None;
    }
    let s = o.get(BYTES)?.as_str()?;
    Some(
        B64.decode(s)
            .map_err(|e| HostError::invalid(format!("bad $bytes: {e}"))),
    )
}

/// A Rhai value as JSON.
pub fn to_json(d: &Dynamic) -> Result<Value, HostError> {
    if d.is_unit() {
        return Ok(Value::Null);
    }
    if let Ok(b) = d.as_bool() {
        return Ok(Value::Bool(b));
    }
    if let Ok(i) = d.as_int() {
        return Ok(Value::from(i));
    }
    if let Ok(f) = d.as_float() {
        return serde_json::Number::from_f64(f)
            .map(Value::Number)
            .ok_or_else(|| HostError::invalid("NaN or infinity cannot be JSON"));
    }
    if let Ok(x) = d.as_decimal() {
        return Ok(Value::String(x.to_string()));
    }
    if let Ok(c) = d.as_char() {
        return Ok(Value::String(c.to_string()));
    }
    if d.is_string() {
        return Ok(Value::String(d.clone().into_string().unwrap_or_default()));
    }
    if d.is_blob() {
        let b = d.read_lock::<Blob>().map(|b| b.clone()).unwrap_or_default();
        return Ok(bytes_to_json(&b));
    }
    if d.is_array() {
        let a = d
            .read_lock::<Array>()
            .map(|a| a.clone())
            .unwrap_or_default();
        return a
            .iter()
            .map(to_json)
            .collect::<Result<_, _>>()
            .map(Value::Array);
    }
    if d.is_map() {
        let m = d.read_lock::<Map>().map(|m| m.clone()).unwrap_or_default();
        let mut o = JsonMap::new();
        for (k, v) in &m {
            o.insert(k.to_string(), to_json(v)?);
        }
        return Ok(Value::Object(o));
    }
    Err(HostError::invalid(format!(
        "a {} cannot cross to the host",
        d.type_name()
    )))
}

/// JSON as a Rhai value.
pub fn from_json(v: &Value) -> Dynamic {
    match v {
        Value::Null => Dynamic::UNIT,
        Value::Bool(b) => Dynamic::from_bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Dynamic::from_int(i),
            None => Dynamic::from_float(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => Dynamic::from(s.clone()),
        Value::Array(a) => Dynamic::from_array(a.iter().map(from_json).collect()),
        Value::Object(_) => {
            if let Some(Ok(b)) = json_to_bytes(v) {
                return Dynamic::from_blob(b);
            }
            let mut m = Map::new();
            for (k, x) in v.as_object().into_iter().flatten() {
                m.insert(k.as_str().into(), from_json(x));
            }
            Dynamic::from_map(m)
        }
    }
}
