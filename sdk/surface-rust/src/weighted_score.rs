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

pub use coglet_decision_core::surface::weighted_score::*;
