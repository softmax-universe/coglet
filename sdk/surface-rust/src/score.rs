//! Pure local ordered Score validation and confidence routing.
//!
//! The caller supplies decoded or recorded answers; this module has no provider,
//! serialization, retry or effect integration. Ready is a selection, not authority.
//! Confidence is source-reported, not a calibration guarantee.

use crate::decision::{AnswerError, Escalation, MenuError, Probability, Route};

const SCALE: u32 = 1_000_000;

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
        if !(2..=255).contains(&levels.len()) {
            return Err(MenuError::Size);
        }
        for (index, label) in levels.iter().enumerate() {
            if label.is_empty() || label.len() > 1024 {
                return Err(MenuError::Label);
            }
            if levels[..index].contains(label) {
                return Err(MenuError::DuplicateLabel);
            }
        }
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
        let mut seen = [false; 255];
        let mut total = 0_u32;
        for (label, mass) in answer.distribution {
            if label.len() > 1024 || *mass > SCALE {
                return Route::Escalate(Escalation::Malformed);
            }
            let Some(index) = self.levels.iter().position(|level| level == label) else {
                return Route::Escalate(Escalation::Malformed);
            };
            if seen[index] {
                return Route::Escalate(Escalation::Malformed);
            }
            seen[index] = true;
            total = match total.checked_add(*mass) {
                Some(sum) if sum <= SCALE => sum,
                _ => return Route::Escalate(Escalation::Malformed),
            };
        }
        // Equal lengths, unique membership, and exact mass imply completeness.
        if total != SCALE || answer.selected.len() > 1024 {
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
