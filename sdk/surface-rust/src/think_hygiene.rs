//! Opt-in, caller-owned hygiene for ONE think; no dispatch, provider, clock,
//! persistence, ABI or wire involvement.
//!
//! Keep the same [`Think`] across tool and repair turns; only constructing a new
//! one starts over. Call [`Think::admit_tool`] BEFORE dispatch: an admitted call
//! stays reserved even if dispatch later fails, and a refused call must never be
//! dispatched. Withhold accumulated replies until [`Think::check_reply`] accepts
//! them; [`ReplyDecision::Stop`] is a successful, latched terminal decision.
//!
//! JSON profile (identical to the Python/Go/Swift helpers): null, bool, string,
//! array, object, and integers in `[-2^63, 2^64-1]`. Floats (including `1.0`),
//! fractions, exponents, non-integer numbers and arbitrary-precision numbers are
//! refused; no numeric coercion occurs. [`Think::admit_tool_json`] additionally
//! refuses duplicate object keys, lone surrogate escapes and every decimal or
//! exponent token (`1e0`, `-0.0`) before conversion. Integer `-0` is the integer
//! `0`. Objects sort recursively, arrays keep order, Unicode is neither
//! normalized nor case-folded, and bool/int/string stay distinct.
//!
//! This is a serialized caller helper (`&mut self`), not an authority or
//! security gate. Inputs are only borrowed; refusals never mutate them or any
//! budget/history, and parsing and validation are bounded independently of the
//! caller's allocation.

mod args;
mod canonical;
mod limits;
mod outcome;
mod reply;
mod think;

pub use limits::{
    MAX_CALL_BYTES, MAX_CALLS, MAX_DEPTH, MAX_HISTORY_BYTES, MAX_NODES, MAX_REPEAT_BYTES,
    MAX_REPLY_BYTES, REPEAT_COUNT,
};
pub use outcome::{Recall, Refusal, ReplyDecision};
pub use think::Think;
