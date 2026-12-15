//! Optional, pure local Noul-screen helper; not a wire protocol or guest SDK.
//!
//! Distinct from [`crate::decision::route_noul`] (certainty via
//! `max(P(true), P(false))`) and from any weighted composite owner. Callers
//! supply already-recorded P(true) and a [`Probability`] threshold in integer
//! millionths. This compares **raw P(true)**, never certainty. Equality with
//! the threshold proceeds; below-threshold values skip. A threshold at or below
//! 500_000 explicitly permits proceeding on a non-majority answer, even zero
//! at threshold zero. Proceed is a recommendation, never truth or approval.
//! Nothing here calls a backend, executes an effect, or grants authority.
//!
//! ```
//! use coglet_surface_rust::decision::{AnswerError, Probability};
//! use coglet_surface_rust::noul_screen::{screen_noul, Screen};
//! let threshold = Probability::new(800_000).unwrap();
//! assert_eq!(
//!     screen_noul(Ok(800_000), threshold),
//!     Screen::Proceed { p_true: 800_000 }
//! );
//! assert_eq!(
//!     screen_noul(Ok(200_000), threshold),
//!     Screen::Skip { p_true: 200_000 }
//! );
//! // 200_000 would be Ready(false) under route_noul certainty; the screen skips.
//! assert_eq!(
//!     screen_noul(Err(AnswerError::Backend), threshold),
//!     Screen::Fallback(AnswerError::Backend)
//! );
//! ```

use crate::decision::{AnswerError, Probability};

/// Local screening recommendation. Proceed is not a grant or effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Recommend considering a separate downstream call. Not authorization.
    Proceed { p_true: u32 },
    /// Recorded P(true) is below threshold; do not call downstream.
    ///
    /// Includes confident false (low raw P(true)). This is not certainty
    /// routing: a high `P(false)` does not proceed.
    Skip { p_true: u32 },
    /// Missing, malformed, or backend-failed recorded P(true); never proceed.
    Fallback(AnswerError),
}

impl Screen {
    /// True only for [`Screen::Proceed`]. Skip and fallback never grant a call.
    pub fn recommends_call(self) -> bool {
        matches!(self, Self::Proceed { .. })
    }
}

/// Recommend a downstream call iff raw P(true) >= threshold (inclusive).
///
/// Invalid P(true) (outside `0..=1_000_000`) and mapped backend/malformed
/// answers return [`Screen::Fallback`] and never proceed. Thresholds are
/// constructed with [`Probability::new`], which rejects out-of-range values
/// without clamping. This is not `max(P(true), P(false))` confidence routing.
///
/// Missing, wrong-kind, negative, noninteger, nonfinite or undecodable answers
/// must be mapped to `Err(AnswerError::Malformed)` by the caller, and backend
/// failures to `Err(AnswerError::Backend)`; this is not a wire decoder. Source
/// reports are not evidence of calibrated accuracy. Inputs and outputs are
/// copied values; replaying them consults neither time nor randomness.
///
/// The caller retains legality, grant, safety and effect checks. This function
/// performs no I/O, provider calls, callbacks, retries or side effects.
pub fn screen_noul(answer: Result<u32, AnswerError>, threshold: Probability) -> Screen {
    let recorded = match answer {
        Ok(raw) => match Probability::new(raw) {
            Ok(probability) => probability.millionths(),
            Err(_) => return Screen::Fallback(AnswerError::Malformed),
        },
        Err(error) => return Screen::Fallback(error),
    };
    if recorded >= threshold.millionths() {
        Screen::Proceed { p_true: recorded }
    } else {
        Screen::Skip { p_true: recorded }
    }
}
