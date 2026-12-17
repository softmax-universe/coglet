//! Strict bounded raw-JSON argument decoder.

use serde_json::{Map, Value};

use super::limits::{MAX_CALL_BYTES, MAX_DEPTH, MAX_INTEGER, MIN_INTEGER};
use super::outcome::Refusal;

/// Strict raw-JSON decoder: bounded input, bounded nesting, no float tokens,
/// no duplicate keys, no lone surrogates, no trailing data.
pub(super) fn parse_args(text: &str) -> Result<Value, Refusal> {
    if text.len() > MAX_CALL_BYTES {
        return Err(Refusal::Limit);
    }
    // Bound nesting before decoding. Delimiters inside strings are ignored;
    // syntax validity is decided by the decoder below.
    let (mut nesting, mut in_string, mut escaped) = (0i64, false, false);
    for &byte in text.as_bytes() {
        if in_string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
        } else {
            match byte {
                b'"' => in_string = true,
                b'[' | b'{' => {
                    nesting += 1;
                    if nesting > MAX_DEPTH as i64 + 1 {
                        return Err(Refusal::Limit);
                    }
                }
                b']' | b'}' => nesting -= 1,
                _ => {}
            }
        }
    }
    let mut parser = Parser {
        bytes: text.as_bytes(),
        at: 0,
    };
    let value = parser.value(0)?;
    parser.whitespace();
    if parser.at != parser.bytes.len() {
        return Err(Refusal::InvalidCall);
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn whitespace(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> Result<(), Refusal> {
        if self.bytes.get(self.at) == Some(&byte) {
            self.at += 1;
            Ok(())
        } else {
            Err(Refusal::InvalidCall)
        }
    }

    fn literal(&mut self, word: &[u8], value: Value) -> Result<Value, Refusal> {
        if self.bytes[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(Refusal::InvalidCall)
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, Refusal> {
        if depth > MAX_DEPTH + 1 {
            return Err(Refusal::Limit);
        }
        self.whitespace();
        match self.bytes.get(self.at) {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b't') => self.literal(b"true", Value::Bool(true)),
            Some(b'f') => self.literal(b"false", Value::Bool(false)),
            Some(b'n') => self.literal(b"null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(Refusal::InvalidCall),
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, Refusal> {
        self.eat(b'[')?;
        let mut items = Vec::new();
        self.whitespace();
        if self.bytes.get(self.at) == Some(&b']') {
            self.at += 1;
            return Ok(Value::Array(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.whitespace();
            match self.bytes.get(self.at) {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err(Refusal::InvalidCall),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, Refusal> {
        self.eat(b'{')?;
        let mut fields = Map::new();
        self.whitespace();
        if self.bytes.get(self.at) == Some(&b'}') {
            self.at += 1;
            return Ok(Value::Object(fields));
        }
        loop {
            self.whitespace();
            let key = self.string()?;
            self.whitespace();
            self.eat(b':')?;
            let item = self.value(depth + 1)?;
            if fields.contains_key(&key) {
                return Err(Refusal::InvalidCall);
            }
            fields.insert(key, item);
            self.whitespace();
            match self.bytes.get(self.at) {
                Some(b',') => self.at += 1,
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Value::Object(fields));
                }
                _ => return Err(Refusal::InvalidCall),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, Refusal> {
        let digits = self
            .bytes
            .get(self.at..self.at + 4)
            .ok_or(Refusal::InvalidCall)?;
        let mut unit = 0;
        for &digit in digits {
            unit = unit * 16 + (digit as char).to_digit(16).ok_or(Refusal::InvalidCall)?;
        }
        self.at += 4;
        Ok(unit)
    }

    fn string(&mut self) -> Result<String, Refusal> {
        self.eat(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let byte = *self.bytes.get(self.at).ok_or(Refusal::InvalidCall)?;
            self.at += 1;
            match byte {
                b'"' => return String::from_utf8(out).map_err(|_| Refusal::InvalidCall),
                0..=0x1f => return Err(Refusal::InvalidCall),
                b'\\' => {
                    let escape = *self.bytes.get(self.at).ok_or(Refusal::InvalidCall)?;
                    self.at += 1;
                    let ch = match escape {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let unit = self.hex4()?;
                            let scalar = match unit {
                                0xd800..=0xdbff => {
                                    self.eat(b'\\')?;
                                    self.eat(b'u')?;
                                    let low = self.hex4()?;
                                    if !(0xdc00..=0xdfff).contains(&low) {
                                        return Err(Refusal::InvalidCall);
                                    }
                                    0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00)
                                }
                                0xdc00..=0xdfff => return Err(Refusal::InvalidCall),
                                other => other,
                            };
                            char::from_u32(scalar).ok_or(Refusal::InvalidCall)?
                        }
                        _ => return Err(Refusal::InvalidCall),
                    };
                    let mut buffer = [0; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
                }
                other => out.push(other),
            }
        }
    }

    fn number(&mut self) -> Result<Value, Refusal> {
        let negative = self.bytes.get(self.at) == Some(&b'-');
        if negative {
            self.at += 1;
        }
        let start = self.at;
        match self.bytes.get(self.at) {
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
                    self.at += 1;
                }
            }
            _ => return Err(Refusal::InvalidCall),
        }
        // Every decimal/exponent spelling is ambiguous with an integer: refuse.
        if matches!(self.bytes.get(self.at), Some(b'.' | b'e' | b'E')) {
            return Err(Refusal::InvalidCall);
        }
        let digits = &self.bytes[start..self.at];
        if digits.len() > 20 {
            return Err(Refusal::InvalidCall);
        }
        let magnitude: i128 = digits
            .iter()
            .fold(0, |sum, d| sum * 10 + i128::from(d - b'0'));
        let n = if negative { -magnitude } else { magnitude };
        if !(MIN_INTEGER..=MAX_INTEGER).contains(&n) {
            return Err(Refusal::InvalidCall);
        }
        Ok(match i64::try_from(n) {
            Ok(small) if n < 0 => Value::from(small),
            _ => Value::from(n as u64),
        })
    }
}
