use crate::surface::decision::{AnswerError, Escalation, Probability, Route};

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
        if width < 0 || height < 0 || !crate::math::valid_dimensions(width as u64, height as u64) {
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
        if answer.edges.iter().any(|edge| *edge < 0)
            || !crate::math::valid_edges(
                answer.edges.map(|edge| edge as u64),
                self.width,
                self.height,
            )
        {
            return Route::Escalate(Escalation::Malformed);
        }
        if confidence < threshold {
            return Route::Escalate(Escalation::LowConfidence);
        }
        Route::Ready(answer)
    }
}
