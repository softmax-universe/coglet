//! Deterministic local policy helpers, not a provider binding or wire protocol.
//!
//! Inputs must be supplied by the caller from a recorded answer. Nothing here
//! calls a host, executes candidates, retries, or grants authority. The caller
//! owns legality, result/request binding, grants, recording and effect execution.
#![doc = include_str!("../README.md")]

pub use coglet_decision_core::guest::decision::*;
