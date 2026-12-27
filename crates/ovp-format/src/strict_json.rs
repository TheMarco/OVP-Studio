//! Strict UTF-8 JSON parser enforcing OVP lexical rules before building maps:
//! - Rejects UTF-8 BOM, comments, trailing tokens, NaN/Infinity constants
//! - Rejects duplicate object keys at any nesting depth (DUPLICATE_KEY)
//! - Rejects integers outside ±9,007,199,254,740,991 and non-finite floats (NUMBER_RANGE)
//! - Preserves integer vs float lexical token distinction so integer wire fields reject `1.0`.

use crate::error::{ErrorCode, OvpError, OvpResult};
use ovp_time::MAX_SAFE_INT;
use serde_json::{Map, Number, Value};
use std::collections::HashSet;

const MAX_DEPTH: usize = 128;

pub fn parse_strict_json(input: &str) -> OvpResult<Value> {
    if input.starts_with('\u{feff}') {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "UTF-8 BOM is forbidden",
        ));
    }
    let mut parser = Parser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    parser.skip_ws();
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "trailing characters after JSON value",
        ));
    }
    Ok(val)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> OvpResult<Value> {
        if depth > MAX_DEPTH {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "JSON nesting depth exceeded",
            ));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'"') => self.parse_string().map(Value::String),
            Some(b't') => self.expect_lit(b"true", Value::Bool(true)),
            Some(b'f') => self.expect_lit(b"false", Value::Bool(false)),
            Some(b'n') => self.expect_lit(b"null", Value::Null),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(b'N') | Some(b'I') => {
                // Explicitly map NaN / Infinity to NUMBER_RANGE per conformance vector test_03_duplicate
                if self.bytes[self.pos..].starts_with(b"NaN")
                    || self.bytes[self.pos..].starts_with(b"Infinity")
                {
                    Err(OvpError::new(ErrorCode::NumberRange, "non-finite constant"))
                } else {
                    Err(OvpError::new(ErrorCode::SchemaInvalid, "unexpected token"))
                }
            }
            _ => Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "unexpected end of input or invalid token",
            )),
        }
    }

    fn expect_lit(&mut self, lit: &[u8], val: Value) -> OvpResult<Value> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(OvpError::new(ErrorCode::SchemaInvalid, "invalid literal"))
        }
    }

    fn parse_object(&mut self, depth: usize) -> OvpResult<Value> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut map = Map::new();
        let mut seen = HashSet::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "expected object key string",
                ));
            }
            let key = self.parse_string()?;
            if !seen.insert(key.clone()) {
                return Err(OvpError::new(
                    ErrorCode::DuplicateKey,
                    format!("duplicate key '{key}'"),
                )
                .with_path(key));
            }
            self.skip_ws();
            if self.bump() != Some(b':') {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "expected ':' after key",
                ));
            }
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b'}') => return Ok(Value::Object(map)),
                _ => {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "expected ',' or '}' in object",
                    ))
                }
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> OvpResult<Value> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut arr = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Value::Array(arr));
        }
        loop {
            let val = self.parse_value(depth)?;
            arr.push(val);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b']') => return Ok(Value::Array(arr)),
                _ => {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "expected ',' or ']' in array",
                    ))
                }
            }
        }
    }

    fn parse_string(&mut self) -> OvpResult<String> {
        let start = self.pos;
        self.pos += 1; // '"'
        while let Some(b) = self.bump() {
            match b {
                b'"' => {
                    let slice =
                        std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| {
                            OvpError::new(ErrorCode::SchemaInvalid, "invalid UTF-8 string")
                        })?;
                    return serde_json::from_str::<String>(slice).map_err(|e| {
                        OvpError::new(ErrorCode::SchemaInvalid, format!("invalid string: {e}"))
                    });
                }
                b'\\' => {
                    if self.bump().is_none() {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            "unterminated escape",
                        ));
                    }
                }
                0x00..=0x1f => {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "unescaped control character in string",
                    ));
                }
                _ => {}
            }
        }
        Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "unterminated string",
        ))
    }

    fn parse_number(&mut self) -> OvpResult<Value> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
            if self.bytes[self.pos..].starts_with(b"Infinity") {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    "non-finite constant -Infinity",
                ));
            }
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(OvpError::new(ErrorCode::SchemaInvalid, "invalid number")),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "expected digit after decimal point",
                ));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "expected digit in exponent",
                ));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let token = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| OvpError::new(ErrorCode::SchemaInvalid, "invalid number utf8"))?;

        if !is_float {
            if token.len() > 17 {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    format!("integer out of safe range: {token}"),
                ));
            }
            let n: i64 = token.parse().map_err(|_| {
                OvpError::new(
                    ErrorCode::NumberRange,
                    format!("integer out of safe range: {token}"),
                )
            })?;
            if n.abs() > MAX_SAFE_INT {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    format!("integer {n} exceeds safe range"),
                ));
            }
            Ok(Value::Number(Number::from(n)))
        } else {
            let x: f64 = token.parse().map_err(|_| {
                OvpError::new(ErrorCode::NumberRange, format!("invalid float: {token}"))
            })?;
            if !x.is_finite() {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    format!("non-finite number: {token}"),
                ));
            }
            if x.fract() == 0.0 && x.abs() > MAX_SAFE_INT as f64 {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    format!("integral float out of safe range: {token}"),
                ));
            }
            let num = Number::from_f64(x)
                .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "non-finite float"))?;
            Ok(Value::Number(num))
        }
    }
}
