//! Caller-owned, allocation-free weighted atomic Noul scoring.
//!
//! Probabilities are integer millionths, not confidence. No float, boolean, JSON
//! coercion, provider calls, host imports, or action execution is provided. Callers
//! must reject wrong-kind/decoding failures before constructing these local views.
//! Labels are byte-exact; weights are nonnegative integers; orientation is explicit.

use crate::decision::SCALE;
use std::cmp::Ordering;

pub const MAX_COMPONENTS: usize = 255;
pub const MAX_CANDIDATES: usize = 255;
pub const MAX_NAME_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    True,
    False,
}

#[derive(Clone, Copy, Debug)]
pub struct Term<'a> {
    pub name: &'a str,
    pub weight: u64,
    pub orientation: Orientation,
}

/// A recorded P(true), never a reported confidence or an authorization.
#[derive(Clone, Copy, Debug)]
pub struct Atom<'a> {
    pub name: &'a str,
    pub probability: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Count,
    Name,
    Duplicate,
    Coverage,
    Probability,
    ZeroWeights,
    Overflow,
}

/// Exact rational millionths. No rounding occurs before comparison.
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

    /// Floor once, only for presentation. Rank using the exact ratio instead.
    pub fn millionths_floor(self) -> u32 {
        (self.numerator / self.weight_sum) as u32
    }

    pub fn compare(self, other: Self) -> Ordering {
        // Each factor is u64, so the widened products always fit in u128.
        (u128::from(self.numerator) * u128::from(other.weight_sum))
            .cmp(&(u128::from(other.numerator) * u128::from(self.weight_sum)))
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME_BYTES
}

/// Exact coverage is required even for zero-weight terms. All bounds are checked
/// before traversal; no allocation occurs, including on malformed input.
/// Checked u64 products/sums deliberately refuse overflow rather than saturating.
/// Input ordering cannot change totals or errors into successful results.
///
/// Only fixed-point integer input is accepted; booleans and floats do not coerce:
/// ```compile_fail
/// use coglet_guest_rust::composite_score::Atom;
/// let invalid = Atom { name: "x", probability: true };
/// ```
/// ```compile_fail
/// use coglet_guest_rust::composite_score::Atom;
/// let invalid = Atom { name: "x", probability: f64::NAN };
/// ```
pub fn compose(terms: &[Term<'_>], atoms: &[Atom<'_>]) -> Result<Score, Error> {
    if terms.is_empty() || terms.len() > MAX_COMPONENTS || atoms.len() > MAX_COMPONENTS {
        return Err(Error::Count);
    }
    if terms.len() != atoms.len() {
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
    for (i, atom) in atoms.iter().enumerate() {
        if !valid_name(atom.name) {
            return Err(Error::Name);
        }
        if atoms[..i].iter().any(|prior| prior.name == atom.name) {
            return Err(Error::Duplicate);
        }
        if atom.probability > SCALE {
            return Err(Error::Probability);
        }
        let term = terms
            .iter()
            .find(|term| term.name == atom.name)
            .ok_or(Error::Coverage)?;
        let value = match term.orientation {
            Orientation::True => atom.probability,
            Orientation::False => SCALE - atom.probability,
        };
        let product = term
            .weight
            .checked_mul(u64::from(value))
            .ok_or(Error::Overflow)?;
        numerator = numerator.checked_add(product).ok_or(Error::Overflow)?;
    }
    Ok(Score {
        numerator,
        weight_sum,
    })
}

/// A caller-owned complete candidate; construction does not validate legality.
#[derive(Debug)]
pub struct Candidate<'a, T> {
    pub name: &'a str,
    pub atoms: &'a [Atom<'a>],
    pub action: T,
}

#[derive(Debug)]
pub enum Ranking<'a, 'b, T> {
    /// Reference only: this helper never invokes the action or grants authority.
    Unique {
        candidate: &'a Candidate<'b, T>,
        score: Score,
    },
    /// No selected candidate, including when the caller supplies a zero threshold.
    Ambiguous { score: Score },
}

/// Validate every candidate before returning a unique maximum. Exact equal ratios
/// are ambiguous; neither caller order nor rounded display scores break a tie.
/// Malformed candidates (even losers) return an error with no partial selection.
pub fn rank<'a, 'b, T>(
    terms: &[Term<'_>],
    candidates: &'a [Candidate<'b, T>],
) -> Result<Ranking<'a, 'b, T>, Error> {
    if candidates.is_empty()
        || candidates.len() > MAX_CANDIDATES
        || terms.is_empty()
        || terms.len() > MAX_COMPONENTS
        || candidates
            .iter()
            .any(|candidate| candidate.atoms.len() > MAX_COMPONENTS)
    {
        return Err(Error::Count);
    }
    let mut best = None;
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
        let score = compose(terms, candidate.atoms)?;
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
    // The count check guarantees at least one successfully validated candidate.
    let (candidate, score) = best.ok_or(Error::Count)?;
    Ok(if tied {
        Ranking::Ambiguous { score }
    } else {
        Ranking::Unique { candidate, score }
    })
}
