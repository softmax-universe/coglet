//! Pure local ranking of caller-owned candidates by weighted ordered Scores.
//!
//! No IO, provider, decoding, retry, credentials or effects. Selection is not
//! authority: the caller retains legality, freshness, grants and approval checks.
//! Confidence is source-reported, not calibrated, and is checked independently
//! for every term, including zero-weight terms and losing candidates.
//!
//! Higher ordinals mean better. On L levels ordinal o is normalized to exactly
//! o/(L-1). This caller-chosen linear convention is neither a probability nor an
//! expected value of the distribution. A candidate's score is its weighted mean,
//! not a sum. No rounding or floating point is used. Exact ties retain the first
//! candidate in caller order; answer order has no effect on successful results.

use crate::decision::{AnswerError, Escalation, Probability, Route};
use crate::score::{Score, ScoreAnswer};

pub const MAX_CANDIDATES: usize = 255;
pub const MAX_TERMS: usize = 255;
/// Inclusive weight and arithmetic ceiling. Weights are relative integer units.
pub const MAX_WEIGHT: u64 = i64::MAX as u64;

/// A globally unique question ID, validated ordered scale and nonnegative weight.
/// Zero weight does not exempt an answer from coverage/validation/confidence.
#[derive(Debug)]
pub struct WeightedTerm<'a> {
    pub id: &'a str,
    pub scale: Score<'a>,
    pub weight: u64,
}

#[derive(Debug)]
pub struct WeightedCandidate<'a, T> {
    pub value: T,
    pub terms: &'a [WeightedTerm<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    CandidateCount,
    TermCount,
    Name,
    DuplicateId,
    Weight,
    ZeroTotalWeight,
    ArithmeticOverflow,
}

/// Refusals expose no partial ranking, candidate, labels or backend text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightedError {
    AnswerCount,
    Name,
    DuplicateAnswer,
    Coverage,
    Answer(Escalation),
    BelowScoreThreshold,
    ArithmeticOverflow,
}

#[derive(Clone, Copy, Debug)]
pub struct WeightedRecord<'a> {
    pub id: &'a str,
    /// Missing/wrong-kind/undecodable data must be projected as Malformed.
    pub answer: Result<ScoreAnswer<'a>, AnswerError>,
}

/// Exact fraction (not necessarily reduced) and borrowed caller-owned winner.
/// Even success grants no permission to execute anything.
#[derive(Debug)]
pub struct WeightedSelection<'a, T> {
    pub candidate: &'a T,
    pub index: usize,
    pub numerator: u64,
    pub denominator: u64,
}

#[derive(Debug)]
pub struct WeightedScoreMenu<'a, T> {
    candidates: &'a [WeightedCandidate<'a, T>],
    // (LCM of scale denominators, total weight * LCM), one per candidate.
    bounds: Vec<(u64, u64)>,
    term_count: usize,
}

fn valid_name(id: &str) -> bool {
    !id.is_empty() && id.len() <= 1024
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn bounded_mul(a: u64, b: u64) -> Result<u64, ConfigError> {
    a.checked_mul(b)
        .filter(|v| *v <= MAX_WEIGHT)
        .ok_or(ConfigError::ArithmeticOverflow)
}

impl<'a, T> WeightedScoreMenu<'a, T> {
    /// Borrow an immutable menu with 1..=255 candidates and 1..=255 total terms.
    /// IDs are globally unique exact UTF-8 strings of 1..=1024 bytes.
    /// Each candidate needs positive total weight. Its scale-denominator LCM D,
    /// weight sum W, and W*D must fit 1..=MAX_WEIGHT, regardless of answers.
    /// This explicit conservative bound makes exact cross-products fit u128.
    /// Memory is O(candidates); validation uses bounded O(terms²) ID scans.
    pub fn new(candidates: &'a [WeightedCandidate<'a, T>]) -> Result<Self, ConfigError> {
        if candidates.is_empty() || candidates.len() > MAX_CANDIDATES {
            return Err(ConfigError::CandidateCount);
        }
        let mut ids = Vec::new();
        let mut bounds = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            if candidate.terms.is_empty() || candidate.terms.len() > MAX_TERMS - ids.len() {
                return Err(ConfigError::TermCount);
            }
            let (mut weight, mut lcm) = (0_u64, 1_u64);
            for term in candidate.terms {
                if !valid_name(term.id) {
                    return Err(ConfigError::Name);
                }
                if ids.contains(&term.id) {
                    return Err(ConfigError::DuplicateId);
                }
                ids.push(term.id);
                if term.weight > MAX_WEIGHT {
                    return Err(ConfigError::Weight);
                }
                weight = weight
                    .checked_add(term.weight)
                    .filter(|v| *v <= MAX_WEIGHT)
                    .ok_or(ConfigError::ArithmeticOverflow)?;
                let divisor = (term.scale.levels().len() - 1) as u64;
                lcm = bounded_mul(lcm, divisor / gcd(lcm, divisor))?;
            }
            if weight == 0 {
                return Err(ConfigError::ZeroTotalWeight);
            }
            bounds.push((lcm, bounded_mul(weight, lcm)?));
        }
        Ok(Self {
            candidates,
            bounds,
            term_count: ids.len(),
        })
    }

    /// Require exactly one answer per global ID (any record order). Structural
    /// record errors precede answer routing. Answer errors are encountered in
    /// caller candidate/term order; all outrank low confidence. No failed/missing
    /// term is dropped or renormalized. Both thresholds accept exact equality.
    /// Every answer is validated via Score::select before confidence routing.
    pub fn select(
        &self,
        records: &[WeightedRecord<'_>],
        confidence_threshold: Probability,
        minimum_score: Probability,
    ) -> Result<WeightedSelection<'a, T>, WeightedError> {
        if records.len() != self.term_count {
            return Err(WeightedError::AnswerCount);
        }
        for (i, record) in records.iter().enumerate() {
            if !valid_name(record.id) {
                return Err(WeightedError::Name);
            }
            if records[..i].iter().any(|r| r.id == record.id) {
                return Err(WeightedError::DuplicateAnswer);
            }
            if !self
                .candidates
                .iter()
                .any(|c| c.terms.iter().any(|t| t.id == record.id))
            {
                return Err(WeightedError::Coverage);
            }
        }
        let mut low_confidence = false;
        let (mut best_index, mut best_n, mut best_d) = (0, 0_u64, 1_u64);
        let zero = Probability::new(0).expect("zero is a valid probability");
        for (i, candidate) in self.candidates.iter().enumerate() {
            let (lcm, denominator) = self.bounds[i];
            let mut numerator = 0_u64;
            for term in candidate.terms {
                let record = records
                    .iter()
                    .find(|r| r.id == term.id)
                    .ok_or(WeightedError::Coverage)?;
                let selection = match term.scale.select(record.answer, zero) {
                    Route::Ready(selection) => selection,
                    Route::Escalate(reason) => return Err(WeightedError::Answer(reason)),
                };
                // Ready proves the answer and raw confidence were validated.
                let answer = record
                    .answer
                    .map_err(|_| WeightedError::ArithmeticOverflow)?;
                low_confidence |= answer.confidence < confidence_threshold.millionths();
                let divisor = (term.scale.levels().len() - 1) as u64;
                let contribution = term
                    .weight
                    .checked_mul(u64::from(selection.ordinal))
                    .and_then(|v| v.checked_mul(lcm / divisor))
                    .ok_or(WeightedError::ArithmeticOverflow)?;
                numerator = numerator
                    .checked_add(contribution)
                    .ok_or(WeightedError::ArithmeticOverflow)?;
            }
            // Strictly greater only: ties preserve caller candidate order.
            if i == 0
                || u128::from(numerator) * u128::from(best_d)
                    > u128::from(best_n) * u128::from(denominator)
            {
                (best_index, best_n, best_d) = (i, numerator, denominator);
            }
        }
        if low_confidence {
            return Err(WeightedError::Answer(Escalation::LowConfidence));
        }
        if u128::from(best_n) * 1_000_000
            < u128::from(best_d) * u128::from(minimum_score.millionths())
        {
            return Err(WeightedError::BelowScoreThreshold);
        }
        Ok(WeightedSelection {
            candidate: &self.candidates[best_index].value,
            index: best_index,
            numerator: best_n,
            denominator: best_d,
        })
    }
}
