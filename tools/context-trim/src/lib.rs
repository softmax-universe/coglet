//! Offline, single-scope rendering of bounded recorded cold tails.
use coglet_common::hash::{folded_tail_sha256, sha256_hex};
use coglet_common::{FoldedMessage, FoldedOutput, RecordedMessage, fold_tool_outputs};
use std::fmt::Write as _;

pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_MESSAGES: usize = 64;
pub const MAX_FIELD_BYTES: usize = 64 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 16 * 1024;
pub const MAX_TAIL_BYTES: usize = 1024 * 1024;
const RECORD: &str = "context-recording-v1";
const ARTIFACT: &str = "context-trim-v1";
const INSTRUCTIONS: &str = "Resolution: message indices are zero-based within the cold tail only. A reference retains its own metadata and uses exactly the first byte_len bytes of the indexed inline tool output, even when that output occurs later. References never target references or warm-prefix bytes. Lengths count bytes, not characters; read each frame by length, not by payload text. Expand with context-trim expand before treating this artifact as the original recording.";

type Result<T> = std::result::Result<T, String>;

#[derive(Debug)]
pub struct Report {
    pub input_bytes: usize,
    pub candidate_bytes: usize,
    pub output_bytes: usize,
}
impl Report {
    pub fn saved_bytes(&self) -> usize {
        self.input_bytes - self.output_bytes
    }
}

struct Recording<'a> {
    scope: &'a str,
    warm: &'a [u8],
    messages: Vec<RecordedMessage<'a>>,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err("file byte limit exceeded".into());
        }
        Ok(Self { bytes, pos: 0 })
    }
    fn line(&mut self) -> Result<&'a str> {
        let remaining = &self.bytes[self.pos..];
        let n = remaining
            .iter()
            .take(1025)
            .position(|b| *b == b'\n')
            .ok_or("missing or oversized framing line")?;
        let value = std::str::from_utf8(&remaining[..n]).map_err(|_| "non-UTF8 framing")?;
        self.pos += n + 1;
        Ok(value)
    }
    fn field(&mut self, key: &str) -> Result<&'a str> {
        self.line()?
            .strip_prefix(key)
            .ok_or_else(|| "unexpected framing field".into())
    }
    fn number(&mut self, key: &str) -> Result<usize> {
        number(self.field(key)?)
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.bytes.len())
            .ok_or("truncated byte field")?;
        let result = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(result)
    }
    fn finish(self) -> Result<()> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err("trailing bytes".into())
        }
    }
}
fn number(text: &str) -> Result<usize> {
    if text.is_empty()
        || (text.len() > 1 && text.starts_with('0'))
        || !text.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("noncanonical byte count or index".into());
    }
    text.parse().map_err(|_| "byte count overflow".into())
}
fn check_scope(scope: &str) -> Result<()> {
    if scope.is_empty()
        || scope.len() > 128
        || !scope
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("scope must be 1..128 ASCII letters, digits, dot, underscore or dash".into());
    }
    Ok(())
}
fn envelope<'a>(cursor: &mut Cursor<'a>, authorized: &str) -> Result<(&'a str, usize, usize)> {
    check_scope(authorized)?;
    let scope = cursor.field("scope ")?;
    if scope != authorized {
        return Err("recording is not in the authorized scope".into());
    }
    let warm = cursor.number("warm-bytes ")?;
    let count = cursor.number("messages ")?;
    if warm > MAX_FILE_BYTES || count > MAX_MESSAGES {
        return Err("envelope limit exceeded".into());
    }
    Ok((scope, warm, count))
}
fn frame_header<'a>(cursor: &mut Cursor<'a>) -> Result<Vec<&'a str>> {
    Ok(cursor.line()?.split(' ').collect())
}
fn read_field<'a>(cursor: &mut Cursor<'a>, text: &str, max: usize) -> Result<&'a [u8]> {
    let n = number(text)?;
    if n > max {
        return Err("message field limit exceeded".into());
    }
    cursor.bytes(n)
}
fn check_tail(cursor: &Cursor<'_>, start: usize) -> Result<()> {
    if cursor.pos - start > MAX_TAIL_BYTES {
        Err("cold tail byte limit exceeded".into())
    } else {
        Ok(())
    }
}
fn parse_recording<'a>(bytes: &'a [u8], authorized: &str) -> Result<Recording<'a>> {
    let mut c = Cursor::new(bytes)?;
    if c.line()? != RECORD {
        return Err("unsupported recording version".into());
    }
    let (scope, warm_len, count) = envelope(&mut c, authorized)?;
    let warm = c.bytes(warm_len)?;
    let start = c.pos;
    let mut messages = Vec::with_capacity(count);
    for _ in 0..count {
        let h = frame_header(&mut c)?;
        messages.push(match h.as_slice() {
            ["other", n] => RecordedMessage::Other(read_field(&mut c, n, MAX_FIELD_BYTES)?),
            ["tool", m, n] => RecordedMessage::ToolOutput {
                metadata: read_field(&mut c, m, MAX_FIELD_BYTES)?,
                output: read_field(&mut c, n, MAX_OUTPUT_BYTES)?,
            },
            _ => return Err("invalid recording frame".into()),
        });
        check_tail(&c, start)?;
    }
    c.finish()?;
    Ok(Recording {
        scope,
        warm,
        messages,
    })
}
fn header(kind: &str, scope: &str, warm: usize, count: usize) -> Vec<u8> {
    format!("{kind}\nscope {scope}\nwarm-bytes {warm}\nmessages {count}\n").into_bytes()
}
fn inline(out: &mut Vec<u8>, message: RecordedMessage<'_>) {
    match message {
        RecordedMessage::Other(bytes) => {
            out.extend_from_slice(format!("other {}\n", bytes.len()).as_bytes());
            out.extend_from_slice(bytes);
        }
        RecordedMessage::ToolOutput { metadata, output } => {
            out.extend_from_slice(format!("tool {} {}\n", metadata.len(), output.len()).as_bytes());
            out.extend_from_slice(metadata);
            out.extend_from_slice(output);
        }
    }
}
fn original(record: &Recording<'_>) -> Vec<u8> {
    let mut out = header(
        RECORD,
        record.scope,
        record.warm.len(),
        record.messages.len(),
    );
    out.extend_from_slice(record.warm);
    for message in &record.messages {
        inline(&mut out, *message);
    }
    out
}

/// Return a versioned reference artifact only if its entire framing is smaller.
/// Otherwise return the original recording verbatim (also accepted by expand).
pub fn render(bytes: &[u8], authorized_scope: &str) -> Result<(Vec<u8>, Report)> {
    let record = parse_recording(bytes, authorized_scope)?;
    let mut out = header(
        ARTIFACT,
        record.scope,
        record.warm.len(),
        record.messages.len(),
    );
    let mut pins = String::new();
    writeln!(pins, "original-bytes {}", bytes.len()).unwrap();
    writeln!(pins, "original-sha256 {}", sha256_hex(bytes)).unwrap();
    writeln!(
        pins,
        "folded-sha256 {}",
        folded_tail_sha256(&record.messages)
    )
    .unwrap();
    writeln!(pins, "{INSTRUCTIONS}").unwrap();
    out.extend_from_slice(pins.as_bytes());
    out.extend_from_slice(record.warm);
    let folded = fold_tool_outputs(&record.messages);
    for message in folded.messages() {
        match *message {
            FoldedMessage::Other(bytes) => inline(&mut out, RecordedMessage::Other(bytes)),
            FoldedMessage::ToolOutput {
                metadata,
                output: FoldedOutput::Bytes(output),
            } => {
                inline(&mut out, RecordedMessage::ToolOutput { metadata, output });
            }
            FoldedMessage::ToolOutput {
                metadata,
                output:
                    FoldedOutput::Reference {
                        message_index,
                        byte_len,
                    },
            } => {
                out.extend_from_slice(
                    format!("reference {} {message_index} {byte_len}\n", metadata.len()).as_bytes(),
                );
                out.extend_from_slice(metadata);
            }
        }
    }
    let candidate_bytes = out.len();
    if candidate_bytes >= bytes.len() {
        out = bytes.to_vec();
    }
    let report = Report {
        input_bytes: bytes.len(),
        candidate_bytes,
        output_bytes: out.len(),
    };
    Ok((out, report))
}

enum Frame<'a> {
    Inline(RecordedMessage<'a>),
    Reference {
        metadata: &'a [u8],
        index: usize,
        len: usize,
    },
}
fn pin(text: &str) -> Result<&str> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid SHA-256 pin".into());
    }
    Ok(text)
}

/// Independently parse and resolve direct references, including forward ones.
/// No original file, process-local folder state, or external store is needed.
pub fn expand(bytes: &[u8], authorized_scope: &str) -> Result<Vec<u8>> {
    if bytes.starts_with(format!("{RECORD}\n").as_bytes()) {
        parse_recording(bytes, authorized_scope)?;
        return Ok(bytes.to_vec());
    }
    let mut c = Cursor::new(bytes)?;
    if c.line()? != ARTIFACT {
        return Err("unsupported artifact version".into());
    }
    let (scope, warm_len, count) = envelope(&mut c, authorized_scope)?;
    let original_len = c.number("original-bytes ")?;
    if original_len > MAX_FILE_BYTES {
        return Err("expanded file byte limit exceeded".into());
    }
    let original_pin = pin(c.field("original-sha256 ")?)?;
    let folded_pin = pin(c.field("folded-sha256 ")?)?;
    if c.line()? != INSTRUCTIONS {
        return Err("unknown reference instructions".into());
    }
    let warm = c.bytes(warm_len)?;
    let start = c.pos;
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        let h = frame_header(&mut c)?;
        frames.push(match h.as_slice() {
            ["other", n] => Frame::Inline(RecordedMessage::Other(read_field(
                &mut c,
                n,
                MAX_FIELD_BYTES,
            )?)),
            ["tool", m, n] => Frame::Inline(RecordedMessage::ToolOutput {
                metadata: read_field(&mut c, m, MAX_FIELD_BYTES)?,
                output: read_field(&mut c, n, MAX_OUTPUT_BYTES)?,
            }),
            ["reference", m, index, len] => Frame::Reference {
                metadata: read_field(&mut c, m, MAX_FIELD_BYTES)?,
                index: number(index)?,
                len: number(len)?,
            },
            _ => return Err("invalid artifact frame".into()),
        });
        check_tail(&c, start)?;
    }
    c.finish()?;
    let mut messages = Vec::with_capacity(count);
    let mut tail_size = 0usize;
    for frame in &frames {
        let message = match frame {
            Frame::Inline(message) => *message,
            Frame::Reference {
                metadata,
                index,
                len,
            } => {
                let output = match frames.get(*index) {
                    Some(Frame::Inline(RecordedMessage::ToolOutput { output, .. })) => output,
                    _ => return Err("reference must target a cold inline tool output".into()),
                };
                let output = output
                    .get(..*len)
                    .ok_or("reference exceeds anchor output")?;
                RecordedMessage::ToolOutput { metadata, output }
            }
        };
        // Include reconstructed frame overhead before allocating the full output.
        let mut frame_bytes = Vec::new();
        inline(&mut frame_bytes, message);
        tail_size = tail_size
            .checked_add(frame_bytes.len())
            .ok_or("expanded size overflow")?;
        if tail_size > MAX_TAIL_BYTES {
            return Err("expanded cold tail byte limit exceeded".into());
        }
        messages.push(message);
    }
    let record = Recording {
        scope,
        warm,
        messages,
    };
    let out = original(&record);
    if out.len() != original_len
        || sha256_hex(&out) != original_pin
        || folded_tail_sha256(&record.messages) != folded_pin
    {
        return Err("artifact does not reconstruct its pinned recording".into());
    }
    // Re-parse enforces all recording budgets and canonical framing on expansion.
    parse_recording(&out, authorized_scope)?;
    Ok(out)
}
