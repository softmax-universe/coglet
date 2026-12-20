//! Bounded JSONL reads independent of the append-only inbox's total size.
use coglet_guest_rust::{Context, Host, HostError};
use serde_json::Value;

/// Validate an announced range before callers stage effects. Offsets refer to
/// immutable runtime-owned bytes. Each row is capped, not the lifetime history
/// or a batch of individually valid rows. Returns each row's ending offset.
pub fn read_rows<H: Host>(
    ctx: &mut Context<'_, H>,
    offset: u64,
    index: u64,
    upto: u64,
) -> Result<Vec<(Value, u64)>, HostError> {
    let mut rows = Vec::new();
    visit_rows(ctx, offset, index, upto, |row, end| rows.push((row, end)))?;
    Ok(rows)
}

/// Find a legacy cursor without retaining acknowledged message bodies.
pub fn checkpoint<H: Host>(ctx: &mut Context<'_, H>, next_index: u64) -> Result<u64, HostError> {
    if next_index == 0 {
        return Ok(0);
    }
    let mut end = 0;
    visit_rows(ctx, 0, 0, next_index - 1, |_, offset| end = offset)?;
    Ok(end)
}

fn visit_rows<H: Host>(
    ctx: &mut Context<'_, H>,
    mut offset: u64,
    mut index: u64,
    upto: u64,
    mut visit: impl FnMut(Value, u64),
) -> Result<(), HostError> {
    let mut pending = Vec::new();
    while index <= upto {
        let bytes = ctx
            .read_file_range("/data/inbox.jsonl", offset, 64 * 1024)?
            .ok_or(HostError::InvalidArgument)?;
        if bytes.is_empty() {
            return Err(HostError::InvalidArgument);
        }
        for segment in bytes.split_inclusive(|b| *b == b'\n') {
            offset = offset
                .checked_add(segment.len() as u64)
                .ok_or(HostError::ResourceExhausted)?;
            if pending.len() + segment.len() > crate::MAX_INBOX_BYTES {
                return Err(HostError::ResourceExhausted);
            }
            pending.extend_from_slice(segment);
            if segment.last() != Some(&b'\n') {
                continue;
            }
            let line = std::str::from_utf8(&pending[..pending.len() - 1])
                .map_err(|_| HostError::InvalidArgument)?;
            let row = serde_json::from_str(line).map_err(|_| HostError::InvalidArgument)?;
            crate::validate_row(&row, line, index)?;
            visit(row, offset);
            if index == upto {
                return Ok(());
            }
            index = index.checked_add(1).ok_or(HostError::ResourceExhausted)?;
            pending.clear();
        }
    }
    Ok(())
}
