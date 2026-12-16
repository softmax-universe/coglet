//! Opt-in, caller-owned hygiene for ONE think; no dispatch, provider, clock,
//! persistence, ABI or wire involvement.
//!
//! Keep the same [`Think`] across tool and repair turns; only constructing a new
//! one starts over. Call [`Think::admit_tool`] BEFORE dispatch: an admitted call
//! stays reserved even if dispatch later fails, and a refused call must never be
//! dispatched. Withhold accumulated replies until [`Think::check_reply`] accepts
//! them; [`ReplyDecision::Stop`] is a successful, latched terminal decision.
//!
//! JSON profile (identical to the Python/Go/Swift helpers): null, bool, string,
//! array, object, and integers in `[-2^63, 2^64-1]`. Floats (including `1.0`),
//! fractions, exponents, non-integer numbers and arbitrary-precision numbers are
//! refused; no numeric coercion occurs. [`Think::admit_tool_json`] additionally
//! refuses duplicate object keys, lone surrogate escapes and every decimal or
//! exponent token (`1e0`, `-0.0`) before conversion. Integer `-0` is the integer
//! `0`. Objects sort recursively, arrays keep order, Unicode is neither
//! normalized nor case-folded, and bool/int/string stay distinct.
//!
//! This is a serialized caller helper (`&mut self`), not an authority or
//! security gate. Inputs are only borrowed; refusals never mutate them or any
//! budget/history, and parsing and validation are bounded independently of the
//! caller's allocation.

use std::collections::HashSet;
use std::fmt;

use serde_json::{Map, Value};

/// Complete canonical `[tool,args]` tuple bytes, and raw argument bytes.
pub const MAX_CALL_BYTES: usize = 4096;
/// Distinct admitted calls per think.
pub const MAX_CALLS: usize = 64;
/// Total retained canonical key bytes per think.
pub const MAX_HISTORY_BYTES: usize = 32 * 1024;
/// Accumulated reply bytes inspected at once.
pub const MAX_REPLY_BYTES: usize = 4096;
/// Argument root is depth zero.
pub const MAX_DEPTH: usize = 16;
/// Argument values, including containers; object keys are not nodes.
pub const MAX_NODES: usize = 512;
/// Longest repeated reply run, in UTF-8 bytes.
pub const MAX_REPEAT_BYTES: usize = 32;
/// Contiguous identical runs that stop a reply.
pub const REPEAT_COUNT: usize = 3;
const MIN_INTEGER: i128 = i64::MIN as i128;
const MAX_INTEGER: i128 = u64::MAX as i128;

/// Stable refusal reasons. Every refusal leaves budget, history and stop state
/// unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The exact canonical tool call was already admitted in this think.
    DuplicateTool,
    /// A size, depth, node, call-count, history or reply bound was exceeded.
    Limit,
    /// Unsupported or ambiguous input.
    InvalidCall,
    /// The shared work budget cannot cover the operation.
    Budget,
    /// A reply stop has latched; all further operations refuse.
    Stopped,
}

impl Refusal {
    /// Same stable strings as the Python helper's `Refused.reason`.
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::DuplicateTool => "duplicate_tool",
            Refusal::Limit => "limit",
            Refusal::InvalidCall => "invalid_call",
            Refusal::Budget => "budget",
            Refusal::Stopped => "stopped",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "think refused: {}", self.reason())
    }
}

impl std::error::Error for Refusal {}

/// Successful reply inspection (a stop is not a refusal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyDecision {
    Continue,
    Stop,
}

/// Explicit recall feedback, so an empty recall is never silence. Result items
/// stay caller-owned and are only borrowed.
#[derive(Debug, PartialEq, Eq)]
pub struct Recall<'a, T> {
    pub results: &'a [T],
}

impl<T> Recall<'_, T> {
    pub fn found_nothing(&self) -> bool {
        self.results.is_empty()
    }

    /// `Some("Recall found nothing.")` for an empty recall; forward it.
    pub fn message(&self) -> Option<&'static str> {
        self.found_nothing().then_some("Recall found nothing.")
    }
}

/// One finite work budget and a non-evicting call history for an entire think.
///
/// Tool charge = canonical `[tool,args]` UTF-8 bytes + 1. Recall charge = item
/// count + 1. Reply charge = UTF-8 bytes * 32 * 3 + 1 (scan bound), charged
/// before scanning. [`Think::charge_thinking`] accounts caller-supplied work,
/// including repair turns. There is no refund, reset, restore or mutable
/// budget/history API.
#[derive(Debug)]
pub struct Think {
    budget: u64,
    used: u64,
    calls: HashSet<Vec<u8>>,
    history_bytes: usize,
    stopped: bool,
}

impl Think {
    /// Start a genuinely new think with a deterministic work budget (local work
    /// units, not tokens, time or spend).
    pub fn new(work_budget: u64) -> Self {
        Self {
            budget: work_budget,
            used: 0,
            calls: HashSet::new(),
            history_bytes: 0,
            stopped: false,
        }
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn remaining(&self) -> u64 {
        self.budget - self.used
    }

    pub fn call_count(&self) -> usize {
        self.calls.len()
    }

    pub fn history_bytes(&self) -> usize {
        self.history_bytes
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    fn running(&self) -> Result<(), Refusal> {
        if self.stopped {
            Err(Refusal::Stopped)
        } else {
            Ok(())
        }
    }

    fn charge(&mut self, units: u64) -> Result<(), Refusal> {
        if units > self.remaining() {
            return Err(Refusal::Budget);
        }
        self.used += units;
        Ok(())
    }

    /// Charge caller-defined work against the SAME budget as tool, recall and
    /// reply work, including repair turns.
    pub fn charge_thinking(&mut self, units: u64) -> Result<(), Refusal> {
        self.running()?;
        self.charge(units)
    }

    /// Reserve an exact tool-name/canonical-arguments pair once per think.
    /// Validation, duplicate and capacity checks all precede any state change.
    pub fn admit_tool(&mut self, tool: &str, args: &Value) -> Result<(), Refusal> {
        self.running()?;
        let key = canonical_key(tool, args)?;
        if self.calls.contains(&key) {
            return Err(Refusal::DuplicateTool);
        }
        if self.calls.len() >= MAX_CALLS || key.len() > MAX_HISTORY_BYTES - self.history_bytes {
            return Err(Refusal::Limit);
        }
        self.charge(key.len() as u64 + 1)?;
        self.history_bytes += key.len();
        self.calls.insert(key);
        Ok(())
    }

    /// Strict bounded raw-JSON entry point; the tool name is an ordinary string.
    pub fn admit_tool_json(&mut self, tool: &str, arguments_json: &str) -> Result<(), Refusal> {
        self.running()?;
        let args = parse_args(arguments_json)?;
        self.admit_tool(tool, &args)
    }

    /// Charge `results.len() + 1` and return explicit feedback. Always forward
    /// [`Recall::message`], especially for empty results.
    pub fn recall<'a, T>(&mut self, results: &'a [T]) -> Result<Recall<'a, T>, Refusal> {
        self.running()?;
        if results.len() > MAX_NODES {
            return Err(Refusal::Limit);
        }
        self.charge(results.len() as u64 + 1)?;
        Ok(Recall { results })
    }

    /// Inspect the WHOLE accumulated reply, never just the latest chunk. Hold all
    /// chunks until the final check. Three contiguous identical runs of 1..=32
    /// UTF-8 bytes (whole scalars only) anywhere latch [`ReplyDecision::Stop`].
    /// Limits never truncate text; discard the reply on stop or refusal.
    pub fn check_reply(&mut self, accumulated_reply: &str) -> Result<ReplyDecision, Refusal> {
        self.running()?;
        let data = accumulated_reply.as_bytes();
        if data.len() > MAX_REPLY_BYTES {
            return Err(Refusal::Limit);
        }
        self.charge((data.len() * MAX_REPEAT_BYTES * REPEAT_COUNT) as u64 + 1)?;
        for start in (0..=data.len()).filter(|&i| accumulated_reply.is_char_boundary(i)) {
            let widest = MAX_REPEAT_BYTES.min((data.len() - start) / REPEAT_COUNT);
            for width in 1..=widest {
                if !accumulated_reply.is_char_boundary(start + width) {
                    continue;
                }
                let run = &data[start..start + width];
                if (1..REPEAT_COUNT)
                    .all(|n| &data[start + n * width..start + (n + 1) * width] == run)
                {
                    self.stopped = true;
                    return Ok(ReplyDecision::Stop);
                }
            }
        }
        Ok(ReplyDecision::Continue)
    }
}

fn integer_of(number: &serde_json::Number) -> Option<i128> {
    number
        .as_i64()
        .map(i128::from)
        .or_else(|| number.as_u64().map(i128::from))
}

struct Bounds {
    nodes: usize,
    raw_bytes: usize,
}

impl Bounds {
    fn text(&mut self, text: &str) -> Result<(), Refusal> {
        if text.len() > MAX_CALL_BYTES {
            return Err(Refusal::Limit);
        }
        self.raw_bytes += text.len();
        Ok(())
    }

    fn visit(&mut self, value: &Value, depth: usize) -> Result<(), Refusal> {
        self.nodes += 1;
        if depth > MAX_DEPTH || self.nodes > MAX_NODES {
            return Err(Refusal::Limit);
        }
        match value {
            Value::String(text) => self.text(text)?,
            Value::Number(number) => match integer_of(number) {
                Some(n) if (MIN_INTEGER..=MAX_INTEGER).contains(&n) => {}
                _ => return Err(Refusal::InvalidCall),
            },
            Value::Null | Value::Bool(_) => {}
            Value::Array(items) => {
                if items.len() > MAX_NODES {
                    return Err(Refusal::Limit);
                }
                for item in items {
                    self.visit(item, depth + 1)?;
                }
            }
            Value::Object(fields) => {
                if fields.len() > MAX_NODES {
                    return Err(Refusal::Limit);
                }
                for (key, item) in fields {
                    self.text(key)?;
                    if self.raw_bytes > MAX_CALL_BYTES {
                        return Err(Refusal::Limit);
                    }
                    self.visit(item, depth + 1)?;
                }
            }
        }
        if self.raw_bytes > MAX_CALL_BYTES {
            return Err(Refusal::Limit);
        }
        Ok(())
    }
}

fn push_string(out: &mut Vec<u8>, text: &str) {
    out.push(b'"');
    for ch in text.chars() {
        match ch {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            c if (c as u32) < 0x20 => {
                out.extend_from_slice(format!("\\u{:04x}", c as u32).as_bytes())
            }
            c => {
                let mut buffer = [0; 4];
                out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
            }
        }
    }
    out.push(b'"');
}

fn push_value(out: &mut Vec<u8>, value: &Value) -> Result<(), Refusal> {
    if out.len() > MAX_CALL_BYTES {
        return Err(Refusal::Limit);
    }
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(number) => {
            let n = integer_of(number).ok_or(Refusal::InvalidCall)?;
            out.extend_from_slice(n.to_string().as_bytes());
        }
        Value::String(text) => push_string(out, text),
        Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                push_value(out, item)?;
            }
            out.push(b']');
        }
        Value::Object(fields) => {
            let mut sorted: Vec<(&String, &Value)> = fields.iter().collect();
            sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            out.push(b'{');
            for (index, (key, item)) in sorted.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                push_string(out, key);
                out.push(b':');
                push_value(out, item)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

/// Compact canonical `[tool,args]` UTF-8 JSON; validation precedes allocation.
fn canonical_key(tool: &str, args: &Value) -> Result<Vec<u8>, Refusal> {
    if tool.len() > MAX_CALL_BYTES {
        return Err(Refusal::Limit);
    }
    if tool.is_empty() {
        return Err(Refusal::InvalidCall);
    }
    let mut bounds = Bounds {
        nodes: 0,
        raw_bytes: tool.len(),
    };
    bounds.visit(args, 0)?;
    let mut key = Vec::with_capacity(64);
    key.push(b'[');
    push_string(&mut key, tool);
    key.push(b',');
    push_value(&mut key, args)?;
    key.push(b']');
    if key.len() > MAX_CALL_BYTES {
        return Err(Refusal::Limit);
    }
    Ok(key)
}

/// Strict raw-JSON decoder: bounded input, bounded nesting, no float tokens,
/// no duplicate keys, no lone surrogates, no trailing data.
fn parse_args(text: &str) -> Result<Value, Refusal> {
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
