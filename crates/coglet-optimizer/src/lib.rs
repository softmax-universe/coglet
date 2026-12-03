//! Deterministic cognitive-loop decisions, not a policy installation authority.
//! The host feeds committed trace summaries, persists state, and executes admitted
//! turns through Factory and Gate. This crate never calls a model or manage port.
pub mod metacog;
pub mod orchestrator;
pub mod scanner;
pub mod stall;
