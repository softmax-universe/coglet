//! Optional, pure local decision helpers, not a wire capability or guest SDK.
//!
//! The caller constructs the legal menu, supplies a decoded/recorded answer and
//! retains all grant, freshness, legality and effect checks. No backend, callback,
//! retry, network, credential or action execution is part of this module. These
//! types deliberately have no serialization contract. Confidence is reported by
//! the caller's source, not a claim of calibration.
//!
//! ```
//! use coglet_surface_rust::decision::{ChoiceAnswer, LegalMenu, Probability, Route};
//! let candidates = [("wait", String::from("hold position")),
//!                   ("move", String::from("move one legal square"))];
//! let menu = LegalMenu::new(&candidates).unwrap();
//! // Locally recorded answer supplied by the caller; no model is invoked.
//! let recorded = Ok(ChoiceAnswer { choice: "move", confidence: 900_000 });
//! match menu.select(recorded, Probability::new(800_000).unwrap()) {
//!     Route::Ready(candidate) => assert!(std::ptr::eq(candidate, &candidates[1].1)),
//!     Route::Escalate(reason) => panic!("caller must handle fallback: {reason:?}"),
//! }
//! // Even Ready is only a selection; the caller must recheck before any effect.
//! ```

const SCALE: u32 = 1_000_000;

/// Local fixed-point probability/threshold, inclusive range 0..=1_000_000.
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
    /// Matches the host decision convention: 2..=255 choices, not a singleton.
    Size,
    /// Labels must be nonempty and at most 1024 UTF-8 bytes, as on the host.
    Label,
    DuplicateLabel,
}

/// The caller maps decoding failures and backend failures explicitly, without
/// passing backend error strings (which may contain private data) to this helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerError {
    Malformed,
    Backend,
}

/// Projection of a caller-supplied answer, not a new provider/wire answer type.
/// Raw confidence is checked on every selection; missing/wrong-kind/invalid
/// distributions must be mapped to `Err(AnswerError::Malformed)` by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChoiceAnswer<'a> {
    pub choice: &'a str,
    pub confidence: u32,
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
        if !(2..=255).contains(&candidates.len()) {
            return Err(MenuError::Size);
        }
        for (index, (label, _)) in candidates.iter().enumerate() {
            if label.is_empty() || label.len() > 1024 {
                return Err(MenuError::Label);
            }
            if candidates[..index].iter().any(|(other, _)| other == label) {
                return Err(MenuError::DuplicateLabel);
            }
        }
        Ok(Self { candidates })
    }

    /// Return the exact caller-owned candidate, never a reconstructed action.
    /// Equality with the threshold is sufficient; all failures only escalate.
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
/// At exactly 500_000 the classification is true (a tie); use a threshold above
/// 500_000 to escalate all such uncertain answers. This is never authorization.
/// The caller maps absent/wrong-kind/undecodable results to Malformed.
pub fn route_noul(answer: Result<u32, AnswerError>, threshold: Probability) -> Route<bool> {
    let probability = match answer {
        Ok(raw) => match Probability::new(raw) {
            Ok(probability) => probability.0,
            Err(_) => return Route::Escalate(Escalation::Malformed),
        },
        Err(error) => return error_route(error),
    };
    if probability.max(SCALE - probability) < threshold.0 {
        Route::Escalate(Escalation::LowConfidence)
    } else {
        Route::Ready(probability >= SCALE / 2)
    }
}
