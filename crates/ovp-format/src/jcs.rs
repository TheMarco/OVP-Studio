//! RFC 8785 JSON Canonicalization Scheme (JCS) + SHA-256 digest + pretty printer.
//! Verified byte-for-byte against Node.js and OVP Python `tools/digest.py`.

use crate::error::{ErrorCode, OvpError, OvpResult};
use chrono::Utc;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub fn now_utc_iso() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
}

pub fn canonical_json(value: &Value) -> OvpResult<String> {
    let mut out = String::new();
    write_jcs(value, &mut out)?;
    Ok(out)
}

pub fn canonical_serialize<T: Serialize>(value: &T) -> OvpResult<String> {
    let v = serde_json::to_value(value)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("serialize error: {e}")))?;
    canonical_json(&v)
}

pub fn digest_json(value: &Value) -> OvpResult<String> {
    let bytes = canonical_json(value)?;
    Ok(sha256_hex(bytes.as_bytes()))
}

pub fn digest_serialize<T: Serialize>(value: &T) -> OvpResult<String> {
    let bytes = canonical_serialize(value)?;
    Ok(sha256_hex(bytes.as_bytes()))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Pretty-print with 2-space indentation, sorted keys, normalized integral floats,
/// and a single terminating newline per V4 §3.3.
pub fn to_pretty_json<T: Serialize>(value: &T) -> OvpResult<String> {
    let mut v = serde_json::to_value(value)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("serialize error: {e}")))?;
    normalize_for_pretty(&mut v);
    v.sort_all_objects();
    let mut s = serde_json::to_string_pretty(&v)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("pretty error: {e}")))?;
    s.push('\n');
    Ok(s)
}

fn normalize_for_pretty(v: &mut Value) {
    match v {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            for (_, val) in &mut entries {
                normalize_for_pretty(val);
            }
            for (k, val) in entries {
                map.insert(k, val);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                normalize_for_pretty(item);
            }
        }
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f.is_finite() && f.fract() == 0.0 && f.abs() <= ovp_time::MAX_SAFE_INT as f64 {
                    let i = f as i64;
                    *n = serde_json::Number::from(i);
                }
            }
        }
        _ => {}
    }
}

fn write_jcs(value: &Value, out: &mut String) -> OvpResult<()> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::String(s) => write_jcs_string(s, out),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else if let Some(f) = n.as_f64() {
                write_jcs_f64(f, out)?;
            } else {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    "unrepresentable JSON number",
                ));
            }
        }
        Value::Array(arr) => {
            out.push('[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_jcs(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&String> = map.keys().collect();
            // RFC 8785 §3.2.3: sort by UTF-16 code units.
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_jcs_string(k, out);
                out.push(':');
                write_jcs(&map[k], out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

fn write_jcs_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Exact ECMAScript §6.1.6.1.20 / RFC 8785 §3.2.2.3 IEEE-754 f64 serialization.
pub fn write_jcs_f64(v: f64, out: &mut String) -> OvpResult<()> {
    if !v.is_finite() {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            "non-finite float in JCS",
        ));
    }
    if v == 0.0 {
        out.push('0');
        return Ok(());
    }
    if v.is_sign_negative() {
        out.push('-');
    }
    let abs = v.abs();
    // Rust's {:e} uses the exact shortest round-trip decimal representation.
    let raw = format!("{abs:e}");
    let (mantissa, exp_str) = raw.split_once('e').unwrap();
    let exp: i32 = exp_str.parse().unwrap();
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();
    let k = digits.len() as i32;
    let n = exp + 1;

    if k <= n && n <= 21 {
        out.push_str(&digits);
        for _ in 0..(n - k) {
            out.push('0');
        }
    } else if 0 < n && n <= 21 {
        let split = n as usize;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        for _ in 0..(-n) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let mut chars = digits.chars();
        out.push(chars.next().unwrap());
        let rest: String = chars.collect();
        if !rest.is_empty() {
            out.push('.');
            out.push_str(&rest);
        }
        out.push('e');
        let e = n - 1;
        if e >= 0 {
            out.push('+');
            out.push_str(&e.to_string());
        } else {
            out.push('-');
            out.push_str(&e.abs().to_string());
        }
    }
    Ok(())
}
