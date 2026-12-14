//! Deterministic local ordered Score validation and confidence routing.
//!
//! Inputs must be supplied by the caller from a recorded answer. Nothing here
//! calls a host, executes candidates, retries, or grants authority. The caller
//! owns legality, result/request binding, grants, recording and effect execution.
//!
//! Matches host decide Score: caller order is the zero-based ordinal, 2..=255
//! levels, byte-exact labels and integer millionths. This is not a provider,
//! wire type or capability.

use crate::decision::{AnswerError, Probability, SCALE};

/// Borrowed caller-owned ordered levels. No Clone bound or action callback.
/// Construction validates labels, not candidate legality or current grants.
/// Caller order defines the ordinal; levels are never sorted or inferred.
#[derive(Debug)]
pub struct OrderedScore<'a, T> {
    levels: &'a [(&'a str, T)],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScoreError {
    /// Like host Score questions, scales require 2..=255 levels.
    Size,
    /// Labels must be nonempty and at most 1024 UTF-8 bytes.
    Label,
    DuplicateLabel,
}

impl<'a, T> OrderedScore<'a, T> {
    pub fn new(levels: &'a [(&'a str, T)]) -> Result<Self, ScoreError> {
        if !(2..=255).contains(&levels.len()) {
            return Err(ScoreError::Size);
        }
        for (index, (label, _)) in levels.iter().enumerate() {
            if label.is_empty() || label.len() > 1024 {
                return Err(ScoreError::Label);
            }
            if levels[..index].iter().any(|(prior, _)| *prior == *label) {
                return Err(ScoreError::DuplicateLabel);
            }
        }
        Ok(Self { levels })
    }

    /// Labels in caller order; can be used to prepare a question externally.
    pub fn labels(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.levels.iter().map(|(label, _)| *label)
    }

    /// Validate the entire local answer before applying the inclusive threshold.
    /// Distribution keys must exactly match the offered levels, once each, and
    /// sum to SCALE. The selected ordinal must be an offered level. Selection
    /// only returns a reference; even a function candidate is not called.
    pub fn select(
        &self,
        answer: Result<ScoreAnswer<'_>, AnswerError>,
        threshold: Probability,
    ) -> ScoreRoute<'a, T> {
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => return ScoreRoute::Fallback(error.into()),
        };
        let Ok(confidence) = Probability::new(answer.confidence) else {
            return ScoreRoute::Fallback(ScoreFallback::Malformed);
        };
        // Length is checked first so even oversized input is bounded.
        if answer.ordinal >= self.levels.len() || answer.probabilities.len() != self.levels.len() {
            return ScoreRoute::Fallback(ScoreFallback::Malformed);
        }
        let mut seen = [false; 255];
        let mut total = 0u32;
        for (label, mass) in answer.probabilities {
            if label.len() > 1024 || *mass > SCALE {
                return ScoreRoute::Fallback(ScoreFallback::Malformed);
            }
            let Some(index) = self
                .levels
                .iter()
                .position(|(offered, _)| *offered == *label)
            else {
                return ScoreRoute::Fallback(ScoreFallback::Malformed);
            };
            if seen[index] {
                return ScoreRoute::Fallback(ScoreFallback::Malformed);
            }
            seen[index] = true;
            total = match total.checked_add(*mass) {
                Some(sum) if sum <= SCALE => sum,
                _ => return ScoreRoute::Fallback(ScoreFallback::Malformed),
            };
        }
        // Equal lengths, unique membership, and exact mass imply completeness.
        if total != SCALE {
            return ScoreRoute::Fallback(ScoreFallback::Malformed);
        }
        if confidence < threshold {
            return ScoreRoute::Fallback(ScoreFallback::LowConfidence);
        }
        let Ok(ordinal) = u8::try_from(answer.ordinal) else {
            return ScoreRoute::Fallback(ScoreFallback::Malformed);
        };
        ScoreRoute::Selected(ScoreSelection {
            ordinal,
            value: &self.levels[answer.ordinal].1,
        })
    }
}

/// Local borrowed view, deliberately not a serializable/public wire type.
/// Caller parses the recorded result and maps decoding/wrong-kind failures to
/// AnswerError::Malformed. Raw millionths are checked, not clamped or rounded.
/// `ordinal` is the host Score: a zero-based index, not a probability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScoreAnswer<'a> {
    pub ordinal: usize,
    pub probabilities: &'a [(&'a str, u32)],
    pub confidence: u32,
}

/// Selected caller-owned value and its original ordinal. Not an expected value,
/// an argmax, or permission to execute an action.
#[derive(Debug, PartialEq, Eq)]
pub struct ScoreSelection<'a, T> {
    pub ordinal: u8,
    pub value: &'a T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScoreFallback {
    Malformed,
    Backend,
    LowConfidence,
}

impl From<AnswerError> for ScoreFallback {
    fn from(error: AnswerError) -> Self {
        match error {
            AnswerError::Malformed => Self::Malformed,
            AnswerError::Backend => Self::Backend,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScoreRoute<'a, T> {
    Selected(ScoreSelection<'a, T>),
    /// The caller must explicitly choose a baseline or escalation policy.
    Fallback(ScoreFallback),
}
