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
//! let distribution = [("wait", 100_000), ("move", 900_000)];
//! let recorded = Ok(ChoiceAnswer { choice: "move", confidence: 900_000,
//!                                  probabilities: &distribution });
//! match menu.select(recorded, Probability::new(800_000).unwrap()) {
//!     Route::Ready(candidate) => assert!(std::ptr::eq(candidate, &candidates[1].1)),
//!     Route::Escalate(reason) => panic!("caller must handle fallback: {reason:?}"),
//! }
//! // Even Ready is only a selection; the caller must recheck before any effect.
//! ```

pub use coglet_decision_core::surface::decision::*;
