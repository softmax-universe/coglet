//! Repeated-run detection over an accumulated reply.

use super::limits::{MAX_REPEAT_BYTES, REPEAT_COUNT};

/// True when three contiguous identical runs of 1..=32 UTF-8 bytes (whole
/// scalars only) appear anywhere in `accumulated_reply`.
pub(super) fn has_repeated_run(accumulated_reply: &str) -> bool {
    let data = accumulated_reply.as_bytes();
    for start in (0..=data.len()).filter(|&i| accumulated_reply.is_char_boundary(i)) {
        let widest = MAX_REPEAT_BYTES.min((data.len() - start) / REPEAT_COUNT);
        for width in 1..=widest {
            if !accumulated_reply.is_char_boundary(start + width) {
                continue;
            }
            let run = &data[start..start + width];
            if (1..REPEAT_COUNT).all(|n| &data[start + n * width..start + (n + 1) * width] == run) {
                return true;
            }
        }
    }
    false
}
