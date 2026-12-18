//! Per-think size, count and scan bounds plus the accepted integer range.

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
pub(super) const MIN_INTEGER: i128 = i64::MIN as i128;
pub(super) const MAX_INTEGER: i128 = u64::MAX as i128;
