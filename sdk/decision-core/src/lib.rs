//! Pure local fixed-point math. No wire types, host imports, IO, or authority.
//!
//! The two compatibility profiles intentionally retain their distinct rounding,
//! tie policies, answer shapes and error precedence.

pub mod guest;
mod math;
pub mod surface;
