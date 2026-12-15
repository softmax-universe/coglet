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

use crate::decision::{AnswerError, Escalation, Probability, Route};

/// Only this explicit convention is accepted; no units are inferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coordinates {
    TopLeftHalfOpenPixels,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionError {
    Dimensions,
    Coordinates,
}

/// Caller-supplied value, with signed edges so negative input is refused rather
/// than wrapped. All fields are revalidated on every selection. Missing answers
/// must be represented as `Err(AnswerError::Malformed)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoxAnswer {
    /// `[left, top, right, bottom]` in the question's exact pixel convention.
    pub edges: [i64; 4],
    pub confidence: u32,
}

/// Bounded dimensions only, not an image handle or a dispatched question.
/// Private fields prevent unchecked construction. No allocation or IO occurs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoxQuestion {
    width: u32,
    height: u32,
}

impl BoxQuestion {
    /// Dimensions must be in 1..=u32::MAX. Reject before narrowing; even an
    /// eventual full-image area fits u64. No area arithmetic is needed here.
    pub fn new(width: i64, height: i64, coordinates: Coordinates) -> Result<Self, QuestionError> {
        if coordinates != Coordinates::TopLeftHalfOpenPixels {
            return Err(QuestionError::Coordinates);
        }
        if !(1..=i64::from(u32::MAX)).contains(&width)
            || !(1..=i64::from(u32::MAX)).contains(&height)
        {
            return Err(QuestionError::Dimensions);
        }
        Ok(Self {
            width: width as u32,
            height: height as u32,
        })
    }

    /// Validate geometry and raw confidence before routing. Equality at the
    /// threshold is Ready; malformed/backend answers never become Ready even
    /// at threshold zero. Ready borrows the exact caller-owned answer, not a
    /// replacement or action target. No fallback callback is invoked.
    pub fn select<'a>(
        &self,
        answer: Result<&'a BoxAnswer, AnswerError>,
        threshold: Probability,
    ) -> Route<&'a BoxAnswer> {
        let answer = match answer {
            Ok(answer) => answer,
            Err(AnswerError::Malformed) => return Route::Escalate(Escalation::Malformed),
            Err(AnswerError::Backend) => return Route::Escalate(Escalation::Backend),
        };
        let Ok(confidence) = Probability::new(answer.confidence) else {
            return Route::Escalate(Escalation::Malformed);
        };
        let [left, top, right, bottom] = answer.edges;
        if left < 0
            || top < 0
            || left >= right
            || top >= bottom
            || right > i64::from(self.width)
            || bottom > i64::from(self.height)
        {
            return Route::Escalate(Escalation::Malformed);
        }
        if confidence < threshold {
            return Route::Escalate(Escalation::LowConfidence);
        }
        Route::Ready(answer)
    }
}
