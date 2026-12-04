//! Bounded archive response framing. Headers are discarded, never evidence/logs.
use super::{QualificationError, Result};
use std::time::Duration;

pub(super) type RetryAfter = std::result::Result<Option<Duration>, ()>;

pub(super) fn archive_response(bytes: &[u8]) -> Result<(&[u8], RetryAfter)> {
    // gh --include emits a LF status line, CRLF headers, CRLF blank line.
    // Accept either normal line ending but never an unbounded header section.
    let headers = &bytes[..bytes.len().min(16 * 1024)];
    let mut cursor = 0;
    let end = loop {
        let length = headers[cursor..]
            .iter()
            .position(|b| *b == b'\n')
            .ok_or(QualificationError::Transport)?;
        let line = &headers[cursor..cursor + length];
        let next = cursor + length + 1;
        if line.is_empty() || line == b"\r" {
            break (cursor.saturating_sub(1), next);
        }
        cursor = next;
    };
    let mut lines = bytes[..end.0].split(|b| *b == b'\n');
    let status = lines.next().ok_or(QualificationError::Transport)?;
    let status = status.strip_suffix(b"\r").unwrap_or(status);
    let mut fields = status.split(|b| *b == b' ');
    if !matches!(
        fields.next(),
        Some(b"HTTP/1.0" | b"HTTP/1.1" | b"HTTP/2.0" | b"HTTP/2")
    ) {
        return Err(QualificationError::Transport);
    }
    let code = fields.next().ok_or(QualificationError::Transport)?;
    if code.len() != 3 || !code.iter().all(u8::is_ascii_digit) {
        return Err(QualificationError::Transport);
    }
    let mut retry_after = Ok(None);
    let mut seen = false;
    for line in lines {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let split = line
            .iter()
            .position(|b| *b == b':')
            .ok_or(QualificationError::Transport)?;
        let (name, value) = line.split_at(split);
        if name.eq_ignore_ascii_case(b"retry-after") {
            if seen {
                retry_after = Err(());
                continue;
            }
            seen = true;
            let value = value[1..].trim_ascii();
            // Refuse unsupported HTTP dates, malformed/duplicate or over-budget
            // delays instead of silently retrying earlier than Retry-After.
            retry_after = if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
                Err(())
            } else {
                std::str::from_utf8(value)
                    .ok()
                    .and_then(|v| v.parse::<u64>().ok())
                    .filter(|seconds| *seconds <= 30)
                    .map(|seconds| Some(Duration::from_secs(seconds)))
                    .ok_or(())
            };
        }
    }
    Ok((&bytes[end.1..], retry_after))
}
