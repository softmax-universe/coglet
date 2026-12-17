//! Value-only validation and routing of caller-owned recorded Box answers.
//!
//! Only exact integer pixel edges are supported: origin at the top left, x to
//! the right, y down, and half-open `[left, right) × [top, bottom)`. No normalized
//! coordinates, center/size tuples, inclusive edges, rotation, or unit inference.
//! Callers must map decoding, wrong-kind, negative/fractional/out-of-range integer
//! inputs and unknown coordinate conventions to `AnswerError::Malformed` (or
//! `CoordinateConvention::Unsupported`). These are local views, not wire types.
//!
//! Confidence/thresholds use `decision::Probability` millionths. Floats, NaN,
//! infinity and booleans cannot enter this API; parsers must reject, not coerce:
//! ```compile_fail
//! use coglet_guest_rust::decision::Probability;
//! let threshold = Probability::new(f64::NAN);
//! ```
//! No provider, host, effect, retry, or authority is implied. This validates local
//! geometry and reported confidence, not grounding accuracy or calibration.
//!
//! ```
//! use coglet_guest_rust::{decision::Probability, r#box::{
//!     route_box, Binding, BoxAnswer, CoordinateConvention, Image, Selection,
//! }};
//! let image = Image::new(640, 480).unwrap();
//! let binding = Binding { request_id: Some("recorded-request"), question_id: Some("target") };
//! let recorded = BoxAnswer { edges: [10, 20, 110, 80], confidence: 900_000, binding };
//! let selected = route_box(image, CoordinateConvention::TopLeftHalfOpenPixels,
//!     binding, Ok(Some(recorded)), Probability::new(900_000).unwrap());
//! match selected {
//!     Selection::Selected(rect) => assert_eq!(rect.edges(), [10, 20, 110, 80]),
//!     Selection::Escalate(_reason) => { /* caller explicitly decides what next */ }
//! }
//! // No action was executed. The caller must recheck grants/current state before effects.
//! ```

pub use coglet_decision_core::guest::r#box::*;
