//! Caller-owned, allocation-free weighted atomic Noul scoring.
//!
//! Probabilities are integer millionths, not confidence. No float, boolean, JSON
//! coercion, provider calls, host imports, or action execution is provided. Callers
//! must reject wrong-kind/decoding failures before constructing these local views.
//! Labels are byte-exact; weights are nonnegative integers; orientation is explicit.

pub use coglet_decision_core::guest::composite_score::*;
