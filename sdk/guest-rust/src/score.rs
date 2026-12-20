//! Deterministic local ordered Score validation and confidence routing.
//!
//! Inputs must be supplied by the caller from a recorded answer. Nothing here
//! calls a host, executes candidates, retries, or grants authority. The caller
//! owns legality, result/request binding, grants, recording and effect execution.
//!
//! Matches host decide Score: caller order is the zero-based ordinal, 2..=255
//! levels, byte-exact labels and integer millionths. This is not a provider,
//! wire type or capability.

pub use coglet_decision_core::guest::score::*;
