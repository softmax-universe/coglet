//! Bounded scan of immutable inbox bytes. Retain only this batch's named rows.
//! No ABI migration: position remains the lifetime zero-based line index.
use coglet_guest_rust::{Context, Event, Host, HostError};
use std::collections::{BTreeMap, BTreeSet};

pub fn announced_rows<H: Host>(
    ctx: &mut Context<'_, H>,
    events: &[Event],
) -> Result<(u64, BTreeMap<u64, Vec<u8>>), HostError> {
    let named: BTreeSet<u64> = events
        .iter()
        .filter(|e| e.kind == "runtime.inbox")
        .filter_map(|e| e.payload.get("index")?.as_integer()?.try_into().ok())
        .collect();
    let mut rows = BTreeMap::new();
    let mut pending = Vec::new();
    let mut offset = 0u64;
    let mut index = 0u64;
    loop {
        let bytes = ctx
            .read_file_range("/data/inbox.jsonl", offset, 64 * 1024)?
            .unwrap_or_default();
        if bytes.is_empty() {
            break;
        }
        offset = offset
            .checked_add(bytes.len() as u64)
            .ok_or(HostError::ResourceExhausted)?;
        for segment in bytes.split_inclusive(|b| *b == b'\n') {
            if pending.len() + segment.len() > crate::MAX_COMMAND_BYTES + 1 {
                return Err(HostError::ResourceExhausted);
            }
            pending.extend_from_slice(segment);
            if segment.last() == Some(&b'\n') {
                pending.pop();
                if named.contains(&index) {
                    rows.insert(index, std::mem::take(&mut pending));
                }
                pending.clear();
                index = index.checked_add(1).ok_or(HostError::ResourceExhausted)?;
            }
        }
    }
    if !pending.is_empty() {
        return Err(HostError::InvalidArgument);
    }
    Ok((index, rows))
}
