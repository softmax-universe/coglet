pub use crate::guest::decision::{AnswerError, InvalidProbability, MenuError, Probability};

/// Projection of a caller-supplied answer, not a new provider/wire answer type.
/// `probabilities` is the complete distribution over exactly the offered labels,
/// in integer millionths (each 0..=1_000_000, total exactly 1_000_000, any order).
/// It is required: `select` escalates as `Malformed` if it is missing a label,
/// has an extra or duplicate label, has an out-of-range entry, or does not sum to
/// 1_000_000. Raw confidence is checked on every selection. Wrong-kind/undecodable
/// answers must still be mapped to `Err(AnswerError::Malformed)` by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChoiceAnswer<'a> {
    pub choice: &'a str,
    pub confidence: u32,
    pub probabilities: &'a [(&'a str, u32)],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Escalation {
    Malformed,
    Backend,
    UnofferedChoice,
    LowConfidence,
}

/// Explicit local routing only. Ready is neither approval nor effect authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route<T> {
    Ready(T),
    Escalate(Escalation),
}

fn error_route<T>(error: AnswerError) -> Route<T> {
    Route::Escalate(match error {
        AnswerError::Malformed => Escalation::Malformed,
        AnswerError::Backend => Escalation::Backend,
    })
}

/// Immutable borrowed menu: labels and candidates cannot change while borrowed.
/// Candidate values need not implement Clone, Eq, or any callback trait.
#[derive(Debug)]
pub struct LegalMenu<'a, T> {
    candidates: &'a [(&'a str, T)],
}

impl<'a, T> LegalMenu<'a, T> {
    pub fn new(candidates: &'a [(&'a str, T)]) -> Result<Self, MenuError> {
        crate::math::valid_labels(candidates.iter().map(|(label, _)| *label))?;
        Ok(Self { candidates })
    }

    /// The distribution must name every offered label exactly once and no other,
    /// each entry within 0..=1_000_000, summing to exactly 1_000_000. The sum is
    /// accumulated in u64, so it cannot overflow for any slice length.
    fn distribution_is_valid(&self, probabilities: &[(&str, u32)]) -> bool {
        crate::math::valid_distribution(
            self.candidates.iter().map(|(label, _)| *label),
            probabilities,
        )
    }

    /// Return the exact caller-owned candidate, never a reconstructed action.
    /// Equality with the threshold is sufficient; all failures only escalate.
    /// The answer's full distribution is validated against this menu first.
    /// This checks selection membership, not current world legality or grants.
    pub fn select(
        &self,
        answer: Result<ChoiceAnswer<'_>, AnswerError>,
        threshold: Probability,
    ) -> Route<&'a T> {
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => return error_route(error),
        };
        let Ok(confidence) = Probability::new(answer.confidence) else {
            return Route::Escalate(Escalation::Malformed);
        };
        let Some((_, candidate)) = self
            .candidates
            .iter()
            .find(|(label, _)| *label == answer.choice)
        else {
            return Route::Escalate(Escalation::UnofferedChoice);
        };
        if !self.distribution_is_valid(answer.probabilities) {
            return Route::Escalate(Escalation::Malformed);
        }
        if confidence < threshold {
            Route::Escalate(Escalation::LowConfidence)
        } else {
            Route::Ready(candidate)
        }
    }
}

/// Route a local Noul P(true) in integer millionths. Like the host convention,
/// certainty is max(P(true), P(false)); unlike a bare "Act" routing flag, Ready
/// carries the truth classification, so a confident false remains false.
/// An exact 500_000 tie carries no classification, so it always escalates as
/// `LowConfidence`, even with a threshold of 0..=500_000. This is never
/// authorization.
/// The caller maps absent/wrong-kind/undecodable results to Malformed.
pub fn route_noul(answer: Result<u32, AnswerError>, threshold: Probability) -> Route<bool> {
    let probability = match answer {
        Ok(raw) => match Probability::new(raw) {
            Ok(probability) => probability.millionths(),
            Err(_) => return Route::Escalate(Escalation::Malformed),
        },
        Err(error) => return error_route(error),
    };
    match crate::math::classify_noul(probability, threshold.millionths()) {
        Some(value) => Route::Ready(value),
        None => Route::Escalate(Escalation::LowConfidence),
    }
}
