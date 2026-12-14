//! Deterministic scheduling primitives. No policy installation or provider calls.
//! The host feeds committed steps, supplies a logical millisecond clock, and
//! executes scheduled work through `coglet_llm::Gateway` with the admitted ceiling.
pub mod orchestrator;
pub mod scanner;
pub mod stall;
