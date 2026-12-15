//! Pure validation of caller-owned decoded/recorded Box geometry.
//!
//! Coordinates are exact integer pixel edges: top-left origin, x right, y down,
//! half-open `[left, right) × [top, bottom)`. Right/bottom may equal the supplied
//! image dimensions. Empty or inverted rectangles reject. No normalized units,
//! center/size conversion, clamping, image access or provider calls are offered.
//! This follows the host's nonempty pixel-region convention; the host typed
//! decision API itself does not yet expose a Box wire primitive.
//!
//! These are local views, not a decoder or wire contract. Callers must map
//! missing fields, wrong kinds, fractional/overflowing numbers, NaN/infinity and
//! ambiguous conventions to `AnswerError::Malformed`, never coerce them to zero.
//! Confidence and thresholds use existing integer millionths. Reported confidence
//! is not a calibration or grounding guarantee. Floating-point values cannot
//! enter this exact-integer API (including NaN/infinity):
//! ```compile_fail
//! use coglet_surface_rust::decision::Probability;
//! let invalid_threshold = Probability::new(f64::NAN);
//! ```
//! ```compile_fail
//! use coglet_surface_rust::box_decision::BoxAnswer;
//! let invalid_edges = BoxAnswer { edges: [0.0, 0.0, f64::INFINITY, 1.0], confidence: 0 };
//! ```
//! The caller retains correlation,
//! freshness, image identity, grants, legality and approval checks before effects.
//!
//! ```
//! use coglet_surface_rust::{box_decision::{BoxAnswer, BoxQuestion, Coordinates},
//!     decision::{Probability, Route}};
//! let question = BoxQuestion::new(640, 480, Coordinates::TopLeftHalfOpenPixels).unwrap();
//! let recorded = BoxAnswer { edges: [10, 20, 110, 80], confidence: 900_000 };
//! match question.select(Ok(&recorded), Probability::new(900_000).unwrap()) {
//!     Route::Ready(answer) => assert!(std::ptr::eq(answer, &recorded)),
//!     Route::Escalate(_) => { /* caller chooses fallback; nothing is executed */ }
//! }
//! ```

pub use coglet_decision_core::surface::box_decision::*;
