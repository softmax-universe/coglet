//! Pure local queries over archive bytes already authorized by the caller.
//!
//! This module never fetches, grants access, executes a guest, or opens a store.
//! Every call validates the entire archive through `Runtime::import_trace`, even
//! when no records match. Results refer to the original JSON record tokens (not
//! reserialized JSON or the ABI 1.1 CBOR blobs). Archive order is retained.
//! Queries cover the `records` array, not header fields, attachments or the
//! separate `trailing_boundary` header. Those are still validated on every call.
use crate::Runtime;
use serde_json::Value;
use std::{error::Error as StdError, fmt};

/// All ceilings apply to one complete query; exhaustion never returns a prefix.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Entire input length, including headers, blobs and whitespace, before parsing.
    pub scan_bytes: usize,
    /// All archive records, including nonmatching records and boundary records.
    pub scan_records: usize,
    /// Sum of returned JSON token bytes, or decimal digit bytes for a count.
    pub output_bytes: usize,
}

/// Predicates are ANDed. `None` means no restriction.
#[derive(Clone, Copy, Debug, Default)]
pub struct Query<'a> {
    /// Inclusive runtime step bounds. Records without a step do not match this filter.
    pub step_range: Option<(u64, u64)>,
    /// Exact, case-sensitive kind of any input event in a record's `events` array.
    pub event_kind: Option<&'a str>,
    /// Exact, case-sensitive source identity in an input event's envelope.
    /// If kind is also specified, the same event must satisfy both predicates.
    /// This is a filter over already authorized bytes, not an authorization check.
    pub event_source: Option<&'a str>,
    /// Literal UTF-8 substring of the original JSON record token, including keys.
    /// Escapes are not decoded; an empty string matches every record. No regex.
    pub literal: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidBounds,
    ScanByteLimit,
    ScanRecordLimit,
    OutputByteLimit,
    InvalidArchive(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBounds => f.write_str("invalid query bounds"),
            Self::ScanByteLimit => f.write_str("archive scan byte limit exceeded"),
            Self::ScanRecordLimit => f.write_str("archive scan record limit exceeded"),
            Self::OutputByteLimit => f.write_str("query output byte limit exceeded"),
            Self::InvalidArchive(reason) => write!(f, "invalid archive: {reason}"),
        }
    }
}
impl StdError for Error {}

/// Return complete matching records as borrowed slices of the original input.
pub fn records<'a>(
    bytes: &'a [u8],
    query: Query<'_>,
    limits: Limits,
) -> Result<Vec<&'a [u8]>, Error> {
    let mut result = Vec::new();
    let mut output = 0usize;
    visit(bytes, query, limits, |raw| {
        output = output
            .checked_add(raw.len())
            .ok_or(Error::OutputByteLimit)?;
        if output > limits.output_bytes {
            return Err(Error::OutputByteLimit);
        }
        result.push(raw);
        Ok(())
    })?;
    Ok(result)
}

/// Count matching records, not events. Output is charged as decimal digit bytes
/// (including one byte for zero), with no record-output materialization.
pub fn count(bytes: &[u8], query: Query<'_>, limits: Limits) -> Result<usize, Error> {
    let mut count = 0usize;
    visit(bytes, query, limits, |_| {
        count += 1; // bounded by the already allocated records array
        Ok(())
    })?;
    if count.to_string().len() > limits.output_bytes {
        return Err(Error::OutputByteLimit);
    }
    Ok(count)
}

fn visit<'a>(
    bytes: &'a [u8],
    query: Query<'_>,
    limits: Limits,
    mut emit: impl FnMut(&'a [u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    if limits.scan_bytes == 0
        || limits.scan_records == 0
        || query.step_range.is_some_and(|(start, end)| start > end)
    {
        return Err(Error::InvalidBounds);
    }
    if bytes.len() > limits.scan_bytes {
        return Err(Error::ScanByteLimit);
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| Error::InvalidArchive(e.to_string()))?;
    let records = value["records"]
        .as_array()
        .ok_or_else(|| Error::InvalidArchive("missing records array".into()))?;
    if records.len() > limits.scan_records {
        return Err(Error::ScanRecordLimit);
    }
    // Import is the authority for hash chains, blobs, versions and host replay.
    Runtime::import_trace(&value).map_err(Error::InvalidArchive)?;
    let raw_records = record_array(bytes)?;
    let mut pos = 1; // opening '['
    for record in records {
        whitespace(raw_records, &mut pos);
        let end = token_end(raw_records, pos);
        let raw = &raw_records[pos..end];
        pos = end;
        whitespace(raw_records, &mut pos);
        if raw_records.get(pos) == Some(&b',') {
            pos += 1;
        }
        if query.step_range.is_some_and(|(start, end)| {
            !record["step"]
                .as_u64()
                .is_some_and(|s| s >= start && s <= end)
        }) {
            continue;
        }
        if (query.event_kind.is_some() || query.event_source.is_some())
            && !record["events"].as_array().is_some_and(|events| {
                events.iter().any(|event| {
                    query
                        .event_kind
                        .is_none_or(|kind| event["kind"].as_str() == Some(kind))
                        && query
                            .event_source
                            .is_none_or(|source| event["source"].as_str() == Some(source))
                })
            })
        {
            continue;
        }
        if query.literal.is_some_and(|literal| {
            !literal.is_empty() && !raw.windows(literal.len()).any(|w| w == literal.as_bytes())
        }) {
            continue;
        }
        emit(raw)?;
    }
    Ok(())
}

// Only called on syntactically valid JSON. Locate original spans without a new
// dependency or reserialization. Duplicate top-level records keys are rejected
// so serde_json's last-key-wins behavior cannot select a different raw array.
fn record_array(bytes: &[u8]) -> Result<&[u8], Error> {
    let mut pos = 0;
    whitespace(bytes, &mut pos);
    pos += 1; // '{', guaranteed by validated trace schema
    let mut found = None;
    loop {
        whitespace(bytes, &mut pos);
        if bytes[pos] == b'}' {
            break;
        }
        let end = token_end(bytes, pos);
        let key: String = serde_json::from_slice(&bytes[pos..end])
            .map_err(|e| Error::InvalidArchive(e.to_string()))?;
        pos = end;
        whitespace(bytes, &mut pos);
        pos += 1; // ':'
        whitespace(bytes, &mut pos);
        let end = token_end(bytes, pos);
        if key == "records" && found.replace(&bytes[pos..end]).is_some() {
            return Err(Error::InvalidArchive("duplicate records key".into()));
        }
        pos = end;
        whitespace(bytes, &mut pos);
        if bytes[pos] == b',' {
            pos += 1;
        }
    }
    found.ok_or_else(|| Error::InvalidArchive("missing records".into()))
}

fn whitespace(bytes: &[u8], pos: &mut usize) {
    while bytes.get(*pos).is_some_and(u8::is_ascii_whitespace) {
        *pos += 1;
    }
}

fn token_end(bytes: &[u8], start: usize) -> usize {
    let mut pos = start;
    let mut depth = 0usize;
    let mut string = false;
    while let Some(&b) = bytes.get(pos) {
        if string {
            if b == b'\\' {
                pos += 2;
                continue;
            }
            if b == b'"' {
                string = false;
                if depth == 0 {
                    return pos + 1;
                }
            }
        } else {
            match b {
                b'"' => string = true,
                b'[' | b'{' => depth += 1,
                b']' | b'}' if depth > 0 => {
                    depth -= 1;
                    if depth == 0 {
                        return pos + 1;
                    }
                }
                b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n' if depth == 0 => break,
                _ => {}
            }
        }
        pos += 1;
    }
    pos
}
