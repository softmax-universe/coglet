//! Bounded local composition of recorded ordered Score answers, not Noul atoms.
//!
//! Caller order defines each scale. Normalize its selected ordinal to integer
//! millionths as floor(ordinal * SCALE / (levels - 1)), then optionally reverse
//! that value. The distribution is validated but is NOT an expected utility;
//! confidence gates an answer and is never its utility. Weighted sums remain
//! exact ratios of these explicitly quantized values until presentation.
//!
//! No allocation, host calls, retries, grants or execution. The caller owns
//! request/result binding, candidate legality, recording and fallback policy.
use crate::decision::{AnswerError, Probability, SCALE};
use crate::score::{OrderedScore, ScoreAnswer, ScoreFallback, ScoreRoute};
use std::cmp::Ordering;

pub const MAX_COMPONENTS: usize = 255;
pub const MAX_CANDIDATES: usize = 255;
pub const MAX_NAME_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Higher,
    Lower,
}

/// A named caller-owned scale; zero weights still require a valid answer.
#[derive(Debug)]
pub struct Term<'a, T> {
    pub name: &'a str,
    pub scale: &'a OrderedScore<'a, T>,
    pub weight: u64,
    pub direction: Direction,
    pub threshold: Probability,
}

#[derive(Clone, Copy, Debug)]
pub struct Answer<'a> {
    pub name: &'a str,
    pub answer: Result<ScoreAnswer<'a>, AnswerError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Count,
    Name,
    Duplicate,
    Coverage,
    ZeroWeights,
    Overflow,
    Refused(ScoreFallback),
}

/// Exact weighted ratio of normalized millionths; fields cannot be forged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Score {
    numerator: u64,
    weight_sum: u64,
}

impl Score {
    pub fn numerator(self) -> u64 {
        self.numerator
    }

    pub fn weight_sum(self) -> u64 {
        self.weight_sum
    }

    /// Presentation only. Ranking never compares rounded display values.
    pub fn millionths_floor(self) -> u32 {
        (self.numerator / self.weight_sum) as u32
    }

    pub fn compare(self, other: Self) -> Ordering {
        // Products of two u64 values fit in u128.
        (u128::from(self.numerator) * u128::from(other.weight_sum))
            .cmp(&(u128::from(other.numerator) * u128::from(self.weight_sum)))
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME_BYTES
}

/// Require exact named coverage and validate every answer, even zero-weight ones.
/// Products and sums use checked u64 arithmetic: overflow refuses, never clamps.
/// Bounds are checked before traversal; at most 255 terms, each 2..=255 levels.
/// Malformed/backend/low-confidence input returns no partial score.
pub fn compose<T>(terms: &[Term<'_, T>], answers: &[Answer<'_>]) -> Result<Score, Error> {
    if terms.is_empty() || terms.len() > MAX_COMPONENTS || answers.len() > MAX_COMPONENTS {
        return Err(Error::Count);
    }
    if terms.len() != answers.len() {
        return Err(Error::Coverage);
    }
    let mut weight_sum = 0u64;
    for (i, term) in terms.iter().enumerate() {
        if !valid_name(term.name) {
            return Err(Error::Name);
        }
        if terms[..i].iter().any(|prior| prior.name == term.name) {
            return Err(Error::Duplicate);
        }
        weight_sum = weight_sum.checked_add(term.weight).ok_or(Error::Overflow)?;
    }
    if weight_sum == 0 {
        return Err(Error::ZeroWeights);
    }
    let mut numerator = 0u64;
    for (i, answer) in answers.iter().enumerate() {
        if !valid_name(answer.name) {
            return Err(Error::Name);
        }
        if answers[..i].iter().any(|prior| prior.name == answer.name) {
            return Err(Error::Duplicate);
        }
        let term = terms
            .iter()
            .find(|term| term.name == answer.name)
            .ok_or(Error::Coverage)?;
        let ordinal = match term.scale.select(answer.answer, term.threshold) {
            ScoreRoute::Selected(selected) => u64::from(selected.ordinal),
            ScoreRoute::Fallback(reason) => return Err(Error::Refused(reason)),
        };
        // OrderedScore construction guarantees denominator 1..=254.
        let denominator = (term.scale.labels().count() - 1) as u64;
        let normalized = ordinal
            .checked_mul(u64::from(SCALE))
            .ok_or(Error::Overflow)?
            / denominator;
        let value = match term.direction {
            Direction::Higher => normalized,
            Direction::Lower => u64::from(SCALE) - normalized,
        };
        let product = term.weight.checked_mul(value).ok_or(Error::Overflow)?;
        numerator = numerator.checked_add(product).ok_or(Error::Overflow)?;
    }
    Ok(Score {
        numerator,
        weight_sum,
    })
}

/// Complete caller-owned candidate; no Clone bound or invocation of its value.
#[derive(Debug)]
pub struct Candidate<'a, T> {
    pub name: &'a str,
    pub answers: &'a [Answer<'a>],
    pub value: T,
}

#[derive(Debug)]
pub enum Ranking<'a, 'b, T> {
    Unique {
        candidate: &'a Candidate<'b, T>,
        score: Score,
    },
    /// Exact equal normalized ratios refuse selection, regardless of input order.
    Ambiguous { score: Score },
}

/// Validate all candidates, including losers, before returning a unique maximum.
/// Byte-exact duplicate names refuse. Equal ratios never use order as a tiebreak.
pub fn rank<'a, 'b, T, U>(
    terms: &[Term<'_, T>],
    candidates: &'a [Candidate<'b, U>],
) -> Result<Ranking<'a, 'b, U>, Error> {
    if candidates.is_empty()
        || candidates.len() > MAX_CANDIDATES
        || terms.is_empty()
        || terms.len() > MAX_COMPONENTS
        || candidates
            .iter()
            .any(|candidate| candidate.answers.len() > MAX_COMPONENTS)
    {
        return Err(Error::Count);
    }
    let mut best: Option<(&Candidate<'b, U>, Score)> = None;
    let mut tied = false;
    for (i, candidate) in candidates.iter().enumerate() {
        if !valid_name(candidate.name) {
            return Err(Error::Name);
        }
        if candidates[..i]
            .iter()
            .any(|prior| prior.name == candidate.name)
        {
            return Err(Error::Duplicate);
        }
        let score = compose(terms, candidate.answers)?;
        match best {
            None => best = Some((candidate, score)),
            Some((_, prior)) => match score.compare(prior) {
                Ordering::Greater => {
                    best = Some((candidate, score));
                    tied = false;
                }
                Ordering::Equal => tied = true,
                Ordering::Less => (),
            },
        }
    }
    let (candidate, score) = best.ok_or(Error::Count)?;
    Ok(if tied {
        Ranking::Ambiguous { score }
    } else {
        Ranking::Unique { candidate, score }
    })
}
