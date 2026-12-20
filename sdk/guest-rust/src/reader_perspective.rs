//! Opt-in, value-only point-of-view rendering of caller-owned structured segments.
//!
//! Supply only records the reader actually witnessed, as determined by caller code.
//! This helper neither checks nor grants membership/authorization and never reads a
//! store, parses prose, infers names, or inserts output into a prompt. In particular,
//! `QuotedLiteral` is already delimited by the caller; no quote scanner runs here.
//!
//! IDs compare as exact UTF-8 bytes (no normalization/case folding). Names are
//! opaque, may be empty, and are never reparsed. Duplicate binding IDs refuse even
//! for identical names or the reader itself; different IDs may share a display
//! name. Unlike the adapter text scanner, an unmapped structured subject refuses
//! rather than falling back to its ID. No cross-language scanner parity is claimed.
//!
//! ```
//! use coglet_guest_rust::reader_perspective::{render, Name, Segment, MAX_OUTPUT_BYTES};
//! let names = [Name { id: "friend", display_name: "Jo" }];
//! let segments = [Segment::Subject("reader"), Segment::Text(" met "),
//!     Segment::Subject("friend"), Segment::QuotedLiteral(". \"{reader}\"")];
//! let text = render("reader", &names, &segments, MAX_OUTPUT_BYTES)?;
//! assert_eq!(text, "You met Jo. \"{reader}\"");
//! # Ok::<(), coglet_guest_rust::reader_perspective::Error>(())
//! ```

/// Inclusive identity byte ceiling, shared with the existing Swift renderer.
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_NAME_BYTES: usize = 256;
pub const MAX_BINDINGS: usize = 256;
pub const MAX_SEGMENTS: usize = 1024;
/// Sum of segment payload UTF-8 bytes, including every subject-ID occurrence.
pub const MAX_INPUT_BYTES: usize = 16_384;
pub const MAX_OUTPUT_BYTES: usize = 65_536;

/// One explicitly supplied reader-local alias. Identity is `id`, not the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Name<'a> {
    pub id: &'a str,
    pub display_name: &'a str,
}

/// Only `Subject` is substituted. Literal text, including quotes and braces,
/// is copied byte-for-byte, with no escaping, punctuation or whitespace added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment<'a> {
    Text(&'a str),
    QuotedLiteral(&'a str),
    Subject(&'a str),
}

/// Whole-operation refusal; no partial output or caller mutation is exposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidReader,
    InvalidId,
    NameTooLarge,
    TooManyBindings,
    DuplicateId,
    TooManySegments,
    InputTooLarge,
    InvalidOutputLimit,
    MissingName,
    OutputTooLarge,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES
}

fn resolve<'a>(segment: Segment<'a>, reader: &str, names: &[Name<'a>]) -> Result<&'a str, Error> {
    match segment {
        Segment::Text(text) | Segment::QuotedLiteral(text) => Ok(text),
        // Self capitalization depends on the rendered prefix and is handled later.
        Segment::Subject(id) if id == reader => Ok("you"),
        Segment::Subject(id) => names
            .iter()
            .find(|name| name.id == id)
            .map(|name| name.display_name)
            .ok_or(Error::MissingName),
    }
}

/// Render a complete caller-owned value, or refuse it without returning output.
///
/// All ceilings are inclusive. `output_limit` may lower the hard output ceiling,
/// including to zero; a larger limit refuses. Rust `str` guarantees valid UTF-8;
/// all byte accounting uses `str::len`, not scalar/grapheme counts. Callers with
/// raw bytes must decode them with `str::from_utf8`, never lossy conversion.
///
/// Validation order is deterministic: reader, binding count, each binding's ID,
/// name size and duplicate ID (in array order), segment count, each segment's ID
/// and cumulative input bytes, output limit, then subject resolution/output size
/// in segment order. Every supplied binding is validated, even if unused.
///
/// Self is `You` at the start of the rendered output or after exactly `. `, `! `
/// or `? `, otherwise `you`, matching the existing renderer's prefix rule.
/// Quoted literals remain unchanged, but their bytes still form the prefix for
/// later subjects. All passes use the same immutable input; no host is involved.
pub fn render(
    reader: &str,
    names: &[Name<'_>],
    segments: &[Segment<'_>],
    output_limit: usize,
) -> Result<String, Error> {
    if !valid_id(reader) {
        return Err(Error::InvalidReader);
    }
    if names.len() > MAX_BINDINGS {
        return Err(Error::TooManyBindings);
    }
    for (index, name) in names.iter().enumerate() {
        if !valid_id(name.id) {
            return Err(Error::InvalidId);
        }
        if name.display_name.len() > MAX_NAME_BYTES {
            return Err(Error::NameTooLarge);
        }
        if names[..index].iter().any(|prior| prior.id == name.id) {
            return Err(Error::DuplicateId);
        }
    }
    if segments.len() > MAX_SEGMENTS {
        return Err(Error::TooManySegments);
    }
    let mut input_bytes = 0usize;
    for segment in segments {
        let payload = match segment {
            Segment::Text(text) | Segment::QuotedLiteral(text) => text,
            Segment::Subject(id) => {
                if !valid_id(id) {
                    return Err(Error::InvalidId);
                }
                id
            }
        };
        // Subtraction is safe: previous iterations maintained the bound.
        if payload.len() > MAX_INPUT_BYTES - input_bytes {
            return Err(Error::InputTooLarge);
        }
        input_bytes += payload.len();
    }
    if output_limit > MAX_OUTPUT_BYTES {
        return Err(Error::InvalidOutputLimit);
    }
    // Preflight the entire output before allocating. Self's two spellings have
    // the same byte length; no capitalization state is needed in this pass.
    let mut output_bytes = 0usize;
    for &segment in segments {
        let replacement = resolve(segment, reader, names)?;
        if replacement.len() > output_limit - output_bytes {
            return Err(Error::OutputTooLarge);
        }
        output_bytes += replacement.len();
    }
    let mut output = String::with_capacity(output_bytes);
    for &segment in segments {
        if matches!(segment, Segment::Subject(id) if id == reader) {
            let bytes = output.as_bytes();
            let boundary = bytes.is_empty()
                || (bytes.len() >= 2
                    && bytes[bytes.len() - 1] == b' '
                    && matches!(bytes[bytes.len() - 2], b'.' | b'!' | b'?'));
            output.push_str(if boundary { "You" } else { "you" });
        } else {
            output.push_str(resolve(segment, reader, names)?);
        }
    }
    Ok(output)
}
