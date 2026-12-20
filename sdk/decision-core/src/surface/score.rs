use crate::surface::decision::{AnswerError, Escalation, MenuError, Probability, Route};

/// A caller-supplied Score projection. Missing/wrong-kind/undecodable data must
/// be supplied as `Err(AnswerError::Malformed)`. Distribution entries may be in
/// any order but must name every offered level exactly once, including zeros.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScoreAnswer<'a> {
    pub selected: &'a str,
    pub distribution: &'a [(&'a str, u32)],
    pub confidence: u32,
}

/// Selected caller-owned label and its zero-based ordinal in the original order.
/// This is not an expected value, an argmax, or permission to execute an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScoreSelection<'a> {
    pub label: &'a str,
    pub ordinal: u8,
}

/// Immutable ordered levels: 2..=255 unique labels of 1..=1024 UTF-8 bytes.
/// Labels use exact Rust string equality, without Unicode normalization.
#[derive(Debug)]
pub struct Score<'a> {
    levels: &'a [&'a str],
}

impl<'a> Score<'a> {
    pub fn new(levels: &'a [&'a str]) -> Result<Self, MenuError> {
        crate::math::valid_labels(levels.iter().copied())?;
        Ok(Self { levels })
    }

    pub fn levels(&self) -> &'a [&'a str] {
        self.levels
    }

    /// Validate the complete answer before selection or confidence routing.
    /// Mass and confidence are integer millionths in 0..=1_000_000, and mass
    /// must sum exactly to 1_000_000. No clamping, normalization or fallback is
    /// performed. An offered selected label need not be the distribution mode.
    /// Equality with the validated threshold is sufficient for Ready.
    pub fn select(
        &self,
        answer: Result<ScoreAnswer<'_>, AnswerError>,
        threshold: Probability,
    ) -> Route<ScoreSelection<'a>> {
        let answer = match answer {
            Ok(answer) => answer,
            Err(AnswerError::Malformed) => return Route::Escalate(Escalation::Malformed),
            Err(AnswerError::Backend) => return Route::Escalate(Escalation::Backend),
        };
        let Ok(confidence) = Probability::new(answer.confidence) else {
            return Route::Escalate(Escalation::Malformed);
        };
        // Check length before iterating, so even oversized input is bounded.
        if answer.distribution.len() != self.levels.len() {
            return Route::Escalate(Escalation::Malformed);
        }
        if !crate::math::valid_distribution(self.levels.iter().copied(), answer.distribution)
            || answer.selected.len() > 1024
        {
            return Route::Escalate(Escalation::Malformed);
        }
        let Some(ordinal) = self
            .levels
            .iter()
            .position(|level| *level == answer.selected)
        else {
            return Route::Escalate(Escalation::UnofferedChoice);
        };
        if confidence < threshold {
            return Route::Escalate(Escalation::LowConfidence);
        }
        // Constructor bounds ordinal to 0..=254; retain a checked conversion.
        let Ok(ordinal) = u8::try_from(ordinal) else {
            return Route::Escalate(Escalation::Malformed);
        };
        Route::Ready(ScoreSelection {
            label: self.levels[usize::from(ordinal)],
            ordinal,
        })
    }
}
