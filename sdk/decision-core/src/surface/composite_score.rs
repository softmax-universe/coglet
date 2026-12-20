use crate::surface::decision::{AnswerError, Probability};

/// Local resource bound, independent of any provider's question-count limit.
pub const MAX_TERMS: usize = 255;
/// Inclusive per-term weight ceiling. Zero is never a valid weight.
pub const MAX_WEIGHT: u64 = 1_000_000_000_000;

/// Rejection reasons contain no caller names, recorded data or backend text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompositeError {
    TermCount,
    Name,
    DuplicateName,
    Weight,
    ZeroTotalWeight,
    Coverage,
    Malformed,
    Backend,
    /// Checked intermediates failed; no wrapped or saturated score is returned.
    ArithmeticOverflow,
}

use crate::math::valid_name;

/// Compute `sum(weight * P(true)) / sum(weight)` with exact named coverage.
///
/// Empty inputs reject as zero total weight; either nonempty slice exceeding
/// `MAX_TERMS` rejects before scanning. The bounded O(n²) name scans allocate no
/// memory. Accumulation uses checked u128, not floating point or per-term
/// rounding. At the public maxima the numerator is at most
/// `255 * 10^12 * 10^6`, far below u128::MAX (but above u64::MAX).
pub fn composite_score(
    weights: &[(&str, u64)],
    recorded: &[(&str, Result<u32, AnswerError>)],
) -> Result<Probability, CompositeError> {
    if weights.len() > MAX_TERMS || recorded.len() > MAX_TERMS {
        return Err(CompositeError::TermCount);
    }
    if weights.is_empty() {
        return Err(if recorded.is_empty() {
            CompositeError::ZeroTotalWeight
        } else {
            CompositeError::Coverage
        });
    }
    for (index, (name, weight)) in weights.iter().enumerate() {
        if !valid_name(name) {
            return Err(CompositeError::Name);
        }
        if weights[..index].iter().any(|(other, _)| other == name) {
            return Err(CompositeError::DuplicateName);
        }
        if !(1..=MAX_WEIGHT).contains(weight) {
            return Err(CompositeError::Weight);
        }
    }
    for (index, (name, _)) in recorded.iter().enumerate() {
        if !valid_name(name) {
            return Err(CompositeError::Name);
        }
        if recorded[..index].iter().any(|(other, _)| other == name) {
            return Err(CompositeError::DuplicateName);
        }
    }
    if weights.len() != recorded.len() {
        return Err(CompositeError::Coverage);
    }

    let mut numerator = 0u128;
    let mut denominator = 0u128;
    for (name, weight) in weights {
        let (_, answer) = recorded
            .iter()
            .find(|(other, _)| other == name)
            .ok_or(CompositeError::Coverage)?;
        let raw = match answer {
            Ok(raw) => *raw,
            Err(AnswerError::Malformed) => return Err(CompositeError::Malformed),
            Err(AnswerError::Backend) => return Err(CompositeError::Backend),
        };
        let probability = Probability::new(raw).map_err(|_| CompositeError::Malformed)?;
        let weight = u128::from(*weight);
        let product = weight
            .checked_mul(u128::from(probability.millionths()))
            .ok_or(CompositeError::ArithmeticOverflow)?;
        numerator = numerator
            .checked_add(product)
            .ok_or(CompositeError::ArithmeticOverflow)?;
        denominator = denominator
            .checked_add(weight)
            .ok_or(CompositeError::ArithmeticOverflow)?;
    }
    if denominator == 0 {
        return Err(CompositeError::ZeroTotalWeight);
    }
    let rounded = numerator
        .checked_add(denominator / 2)
        .ok_or(CompositeError::ArithmeticOverflow)?
        / denominator;
    let raw = u32::try_from(rounded).map_err(|_| CompositeError::ArithmeticOverflow)?;
    Probability::new(raw).map_err(|_| CompositeError::ArithmeticOverflow)
}
