//! Pure, bounded point-of-view rendering of caller-owned text and name pairs.
//!
//! This is not recall, storage, membership, authorization, or prompt injection.
//! Reader IDs and names are supplied labels, not verified identities. No I/O,
//! clock, global state, normalization, markup escaping, or automatic hook is used.
//!
//! ```
//! use coglet_surface_rust::reader_perspective::{render, Name};
//! let names = [Name { id: "ann", display_name: "Annie" }];
//! let text = "{ann} met {bob}. {bob} thanked {ann}.";
//! assert_eq!(render(text, "ann", &names)?, "You met bob. bob thanked you.");
//! assert_eq!(render(text, "bob", &names)?, "Annie met you. You thanked Annie.");
//! # Ok::<(), coglet_surface_rust::reader_perspective::Error>(())
//! ```

use std::collections::BTreeMap;
use std::fmt;

/// Inclusive UTF-8 byte bound for a nonempty reader or reference ID.
pub const MAX_ID_BYTES: usize = 128;
/// Inclusive UTF-8 byte bound for a name (empty names are accepted).
pub const MAX_NAME_BYTES: usize = 256;
/// Inclusive caller-supplied pair count bound, including unused bindings.
pub const MAX_BINDINGS: usize = 256;
/// Inclusive input UTF-8 byte bound.
pub const MAX_INPUT_BYTES: usize = 16384;
/// Inclusive rendered UTF-8 byte bound.
pub const MAX_OUTPUT_BYTES: usize = 65536;

/// One borrowed caller-supplied name. A slice preserves duplicate IDs so they
/// can be refused, rather than silently overwritten by a caller-built map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Name<'a> {
    pub id: &'a str,
    pub display_name: &'a str,
}

/// Explicit refusal. The renderer never returns partial output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidReader,
    InvalidId,
    NameTooLarge,
    TooManyBindings,
    DuplicateId,
    InputTooLarge,
    OutputTooLarge,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidReader => "reader perspective: invalid reader ID",
            Self::InvalidId => "reader perspective: invalid ID",
            Self::NameTooLarge => "reader perspective: name byte limit exceeded",
            Self::TooManyBindings => "reader perspective: binding count exceeded",
            Self::DuplicateId => "reader perspective: duplicate ID",
            Self::InputTooLarge => "reader perspective: input byte limit exceeded",
            Self::OutputTooLarge => "reader perspective: output byte limit exceeded",
        })
    }
}

impl std::error::Error for Error {}

/// Render explicit `{id}` references with exact byte matching, no case folding
/// or Unicode normalization. Unknown IDs render as the ID without braces; self
/// takes precedence over a supplied name. All limits are inclusive.
///
/// A reference ends at the next `}` and must be nonempty and contain neither
/// `{` nor `"`. Malformed openers are copied and scanning resumes at the next
/// byte, so an inner valid opener can render. Unescaped double quotes protect
/// bytes through their closing quote or end of input. A quote is escaped iff
/// preceded by an odd backslash run. Valid unquoted IDs obey `MAX_ID_BYTES`;
/// quoted and malformed text is literal, not an ID to validate.
///
/// Names are opaque and never rescanned, including quotes, braces and slashes.
/// Self becomes `You` only at the start of rendered output or immediately after
/// `. `, `! ` or `? `, otherwise `you`. Validation order is reader, input size,
/// binding count, then each pair's ID, name size and duplicate status, then scan.
pub fn render(text: &str, reader: &str, names: &[Name<'_>]) -> Result<String, Error> {
    if reader.is_empty() || reader.len() > MAX_ID_BYTES {
        return Err(Error::InvalidReader);
    }
    if text.len() > MAX_INPUT_BYTES {
        return Err(Error::InputTooLarge);
    }
    if names.len() > MAX_BINDINGS {
        return Err(Error::TooManyBindings);
    }
    let mut lookup = BTreeMap::new();
    for name in names {
        if name.id.is_empty() || name.id.len() > MAX_ID_BYTES {
            return Err(Error::InvalidId);
        }
        if name.display_name.len() > MAX_NAME_BYTES {
            return Err(Error::NameTooLarge);
        }
        if lookup.insert(name.id, name.display_name).is_some() {
            return Err(Error::DuplicateId);
        }
    }

    let input = text.as_bytes();
    let mut output = Vec::new();
    let mut position = 0;
    let mut quoted = false;
    let mut odd_slashes = false;
    while position < input.len() {
        let byte = input[position];
        if byte == b'"' && !odd_slashes {
            quoted = !quoted;
        }
        odd_slashes = byte == b'\\' && !odd_slashes;
        if byte == b'{' && !quoted {
            let mut end = position + 1;
            let mut valid = true;
            while end < input.len() && input[end] != b'}' {
                if matches!(input[end], b'{' | b'"') {
                    valid = false;
                }
                end += 1;
            }
            if end < input.len() && end > position + 1 && valid {
                if end - position - 1 > MAX_ID_BYTES {
                    return Err(Error::InvalidId);
                }
                // ASCII delimiters cannot split UTF-8 scalars.
                let id = &text[position + 1..end];
                let replacement = if id == reader {
                    let boundary = output.is_empty()
                        || (output.len() >= 2
                            && output.last() == Some(&b' ')
                            && matches!(output[output.len() - 2], b'.' | b'!' | b'?'));
                    if boundary {
                        "You"
                    } else {
                        "you"
                    }
                } else {
                    lookup.get(id).copied().unwrap_or(id)
                };
                if replacement.len() > MAX_OUTPUT_BYTES - output.len() {
                    return Err(Error::OutputTooLarge);
                }
                output.extend_from_slice(replacement.as_bytes());
                position = end + 1;
                odd_slashes = false;
                continue;
            }
        }
        if output.len() == MAX_OUTPUT_BYTES {
            return Err(Error::OutputTooLarge);
        }
        output.push(byte);
        position += 1;
    }
    // Copied ranges and opaque replacements all originate in valid UTF-8.
    Ok(String::from_utf8(output).expect("ASCII reference delimiters preserve UTF-8"))
}
