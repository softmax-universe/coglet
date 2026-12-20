//! Pure local ordered Score validation and confidence routing.
//!
//! The caller supplies decoded or recorded answers; this module has no provider,
//! serialization, retry or effect integration. Ready is a selection, not authority.
//! Confidence is source-reported, not a calibration guarantee.

pub use coglet_decision_core::surface::score::*;
