//! Pure weighted mean of caller-supplied recorded atomic Noul P(true) values.
//!
//! This is an optional local SDK helper, not a provider/wire contract. It does
//! not fetch or decode answers, verify their provenance/calibration, execute
//! effects, or infer authority. The caller retains legality, freshness, grant
//! and approval checks. Wrong-kind, missing or undecodable source values must
//! be projected to `AnswerError::Malformed`, not silently substituted with zero.
//!
//! Names are exact, case-sensitive UTF-8 strings (no normalization), each
//! nonempty and at most 1024 bytes. Both slices must contain exactly the same
//! unique names. Weights are positive integers with arbitrary common units;
//! probabilities and the result are integer millionths in 0..=1_000_000.
//! The mean is rounded once, to nearest millionth, with exact halves rounded up.
//! Input order has no effect on a successful result. Errors never return a
//! partial score or renormalize around failed/missing answers.
//!
//! ```
//! use coglet_surface_rust::composite_score::composite_score;
//! let weights = [("useful", 3), ("safe", 1)];
//! let recorded = [("safe", Ok(1_000_000)), ("useful", Ok(800_000))];
//! assert_eq!(composite_score(&weights, &recorded).unwrap().millionths(), 850_000);
//! // A high mean is not evidence that every component is true, nor permission
//! // to act. In particular it is not a replacement for an independent gate.
//! ```

pub use coglet_decision_core::surface::composite_score::*;
