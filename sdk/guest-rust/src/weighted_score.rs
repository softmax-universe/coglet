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
pub use coglet_decision_core::guest::weighted_score::*;
