//! Opt-in metadata-only retention planning, adapted from Memory's `diary::select_cut`.
//! No transcript access, summaries, persistence, or live wiring.
use std::collections::BTreeSet;

pub const MAX_BATCHES: usize = 8192;
pub const MAX_ID_BYTES: usize = 128;

/// One caller-owned batch, ordered oldest first by slice position.
/// `seq` is opaque metadata, not an ordering key. Cost uses caller-chosen units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub run_id: String,
    pub seq: u64,
    pub cost: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidRunsKept,
    BatchLimit,
    InvalidId,
    Interleaved,
}

/// Return the first retained batch index; `[0, cut)` may be summarized by the caller.
/// Retain up to `runs_kept` contiguous whole runs newest first, within `budget`.
/// Always retain the newest run, even over budget. Never skip an intervening run.
/// Validate the entire input, including discarded history. Empty input returns 0.
/// IDs are nonempty UTF-8, <=128 bytes, with no Unicode control characters.
/// This pure selector never mutates or retains the input.
pub fn select_cut(batches: &[Batch], runs_kept: usize, budget: u64) -> Result<usize, Error> {
    if runs_kept == 0 {
        return Err(Error::InvalidRunsKept);
    }
    if batches.len() > MAX_BATCHES {
        return Err(Error::BatchLimit);
    }
    let mut seen = BTreeSet::new();
    let mut starts = Vec::new();
    for (i, batch) in batches.iter().enumerate() {
        if batch.run_id.is_empty()
            || batch.run_id.len() > MAX_ID_BYTES
            || batch.run_id.chars().any(char::is_control)
        {
            return Err(Error::InvalidId);
        }
        if i == 0 || batches[i - 1].run_id != batch.run_id {
            if !seen.insert(batch.run_id.as_str()) {
                return Err(Error::Interleaved);
            }
            starts.push(i);
        }
    }
    let (mut end, mut cut, mut kept, mut cost) = (batches.len(), 0, 0usize, 0u64);
    for &start in starts.iter().rev() {
        // MAX_BATCHES * u32::MAX < u64::MAX: all accepted sums are exact.
        let group: u64 = batches[start..end].iter().map(|b| u64::from(b.cost)).sum();
        if kept == runs_kept || (kept > 0 && cost + group > budget) {
            return Ok(end);
        }
        kept += 1;
        cost += group;
        end = start;
        cut = start;
    }
    Ok(cut)
}
