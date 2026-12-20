/// Fixed-point scale shared with the host's decision conventions.
pub const SCALE: u32 = crate::math::SCALE;

/// Exact probability or threshold in inclusive integer millionths [0, 1_000_000].
/// Reported confidence is not a claim of measured calibration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Probability(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidProbability;

impl Probability {
    pub fn new(millionths: u32) -> Result<Self, InvalidProbability> {
        if millionths <= SCALE {
            Ok(Self(millionths))
        } else {
            Err(InvalidProbability)
        }
    }

    pub fn millionths(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuError {
    /// Like host Choice questions, menus require 2..=255 entries.
    Size,
    /// Labels must be nonempty and at most 1024 UTF-8 bytes.
    Label,
    DuplicateLabel,
}

/// Borrowed caller-owned complete candidates. No Clone bound or action callback.
/// Construction validates labels, not candidate legality or current grants.
#[derive(Debug)]
pub struct LegalMenu<'a, T> {
    entries: &'a [(&'a str, T)],
}

impl<'a, T> LegalMenu<'a, T> {
    pub fn new(entries: &'a [(&'a str, T)]) -> Result<Self, MenuError> {
        crate::math::valid_labels(entries.iter().map(|(label, _)| *label))?;
        Ok(Self { entries })
    }

    /// Labels in caller order; can be used to prepare a question externally.
    pub fn labels(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.entries.iter().map(|(label, _)| *label)
    }

    /// Validate the entire local answer before applying the inclusive threshold.
    /// Distribution keys must exactly match the menu, once each, and sum to SCALE.
    /// Selection only returns a reference; even a function candidate is not called.
    pub fn select(
        &self,
        answer: Result<ChoiceAnswer<'_>, AnswerError>,
        threshold: Probability,
    ) -> Selection<'a, T> {
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => return Selection::Fallback(error.into()),
        };
        let Ok(confidence) = Probability::new(answer.confidence) else {
            return Selection::Fallback(Fallback::Malformed);
        };
        if !crate::math::valid_distribution(
            self.entries.iter().map(|(label, _)| *label),
            answer.probabilities,
        ) {
            return Selection::Fallback(Fallback::Malformed);
        }
        let Some((_, candidate)) = self
            .entries
            .iter()
            .find(|(label, _)| *label == answer.choice)
        else {
            return Selection::Fallback(Fallback::UnofferedChoice);
        };
        if confidence < threshold {
            Selection::Fallback(Fallback::LowConfidence)
        } else {
            Selection::Selected(candidate)
        }
    }
}

/// Local borrowed view, deliberately not a serializable/public wire type.
/// Caller parses the recorded result and maps decoding/wrong-kind failures to
/// AnswerError::Malformed. Raw millionths are checked, not clamped or rounded.
#[derive(Clone, Copy, Debug)]
pub struct ChoiceAnswer<'a> {
    pub choice: &'a str,
    pub probabilities: &'a [(&'a str, u32)],
    pub confidence: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerError {
    Malformed,
    Backend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    Malformed,
    Backend,
    UnofferedChoice,
    LowConfidence,
}

impl From<AnswerError> for Fallback {
    fn from(error: AnswerError) -> Self {
        match error {
            AnswerError::Malformed => Self::Malformed,
            AnswerError::Backend => Self::Backend,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Selection<'a, T> {
    Selected(&'a T),
    /// The caller must explicitly choose a baseline or escalation policy.
    Fallback(Fallback),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoulSelection {
    /// A confident truth value, NOT authorization or approval.
    Confident(bool),
    Fallback(Fallback),
}

/// Route a recorded P(true) using certainty max(P(true), P(false)), preserving
/// the truth value. Unlike the host's generic confidence-only route, this helper
/// applies a stricter tie policy: exactly 500_000 always escalates, even at a
/// threshold of 500_000 or below. A confident false never becomes true/approval.
pub fn route_noul(answer: Result<u32, AnswerError>, threshold: Probability) -> NoulSelection {
    let probability = match answer {
        Ok(raw) => match Probability::new(raw) {
            Ok(probability) => probability.0,
            Err(_) => return NoulSelection::Fallback(Fallback::Malformed),
        },
        Err(error) => return NoulSelection::Fallback(error.into()),
    };
    match crate::math::classify_noul(probability, threshold.millionths()) {
        Some(value) => NoulSelection::Confident(value),
        None => NoulSelection::Fallback(Fallback::LowConfidence),
    }
}
