//! Value-only validation and routing of caller-owned recorded Box answers.
//!
//! Only exact integer pixel edges are supported: origin at the top left, x to
//! the right, y down, and half-open `[left, right) × [top, bottom)`. No normalized
//! coordinates, center/size tuples, inclusive edges, rotation, or unit inference.
//! Callers must map decoding, wrong-kind, negative/fractional/out-of-range integer
//! inputs and unknown coordinate conventions to `AnswerError::Malformed` (or
//! `CoordinateConvention::Unsupported`). These are local views, not wire types.
//!
//! Confidence/thresholds use `decision::Probability` millionths. Floats, NaN,
//! infinity and booleans cannot enter this API; parsers must reject, not coerce:
//! ```compile_fail
//! use coglet_guest_rust::decision::Probability;
//! let threshold = Probability::new(f64::NAN);
//! ```
//! No provider, host, effect, retry, or authority is implied. This validates local
//! geometry and reported confidence, not grounding accuracy or calibration.
//!
//! ```
//! use coglet_guest_rust::{decision::Probability, r#box::{
//!     route_box, Binding, BoxAnswer, CoordinateConvention, Image, Selection,
//! }};
//! let image = Image::new(640, 480).unwrap();
//! let binding = Binding { request_id: Some("recorded-request"), question_id: Some("target") };
//! let recorded = BoxAnswer { edges: [10, 20, 110, 80], confidence: 900_000, binding };
//! let selected = route_box(image, CoordinateConvention::TopLeftHalfOpenPixels,
//!     binding, Ok(Some(recorded)), Probability::new(900_000).unwrap());
//! match selected {
//!     Selection::Selected(rect) => assert_eq!(rect.edges(), [10, 20, 110, 80]),
//!     Selection::Escalate(_reason) => { /* caller explicitly decides what next */ }
//! }
//! // No action was executed. The caller must recheck grants/current state before effects.
//! ```

use crate::decision::{AnswerError, Probability};

/// Maximum per-axis dimension; widening to u64 makes any valid area exact.
pub const MAX_DIMENSION: u64 = u32::MAX as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoordinateConvention {
    TopLeftHalfOpenPixels,
    /// Explicit refusal path for an unrecognized or ambiguous convention.
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Dimensions,
    CoordinateConvention,
    Missing,
    Malformed,
    Backend,
    Binding,
    Geometry,
    LowConfidence,
}

/// Validated dimensions only; no image data is read or allocated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
}

impl Image {
    pub fn new(width: u64, height: u64) -> Result<Self, Refusal> {
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(Refusal::Dimensions);
        }
        Ok(Self {
            width: width as u32,
            height: height as u32,
        })
    }
}

/// Byte-exact optional expected bindings. Each supplied expectation must be
/// nonempty, <=1024 UTF-8 bytes, and present/equal on the answer. None means the
/// caller performs that binding elsewhere, not that this helper verified it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Binding<'a> {
    pub request_id: Option<&'a str>,
    pub question_id: Option<&'a str>,
}

/// Raw recorded answer: edges are `[left, top, right, bottom]` in the explicitly
/// supplied convention. Missing fields/wrong kinds must be refused by the caller
/// before constructing this view. Raw confidence is checked, never clamped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoxAnswer<'a> {
    pub edges: [u64; 4],
    pub confidence: u32,
    pub binding: Binding<'a>,
}

/// A nonempty rectangle inside the supplied image. Private fields prevent
/// unchecked construction; edges stay exact and are never clamped or converted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rectangle {
    edges: [u32; 4],
}

impl Rectangle {
    pub fn edges(self) -> [u32; 4] {
        self.edges
    }

    /// Fits in u64 even at MAX_DIMENSION on both axes. Subtractions are safe
    /// because construction first establishes strict ordering.
    pub fn area(self) -> u64 {
        let [left, top, right, bottom] = self.edges;
        u64::from(right - left) * u64::from(bottom - top)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Selected(Rectangle),
    /// No rectangle is exposed on failure. Caller chooses refusal/escalation;
    /// this helper never executes it, even when the threshold is zero.
    Escalate(Refusal),
}

fn matches(expected: Option<&str>, actual: Option<&str>) -> bool {
    expected.is_none_or(|id| !id.is_empty() && id.len() <= 1024 && actual == Some(id))
}

/// Validate the entire answer before routing. Equality at threshold selects.
/// An error or missing answer always escalates, even at threshold zero. The
/// caller supplies immutable recorded values; repeated evaluation is deterministic.
pub fn route_box(
    image: Image,
    convention: CoordinateConvention,
    expected: Binding<'_>,
    answer: Result<Option<BoxAnswer<'_>>, AnswerError>,
    threshold: Probability,
) -> Selection {
    if convention != CoordinateConvention::TopLeftHalfOpenPixels {
        return Selection::Escalate(Refusal::CoordinateConvention);
    }
    let answer = match answer {
        Ok(Some(answer)) => answer,
        Ok(None) => return Selection::Escalate(Refusal::Missing),
        Err(AnswerError::Malformed) => return Selection::Escalate(Refusal::Malformed),
        Err(AnswerError::Backend) => return Selection::Escalate(Refusal::Backend),
    };
    if !matches(expected.request_id, answer.binding.request_id)
        || !matches(expected.question_id, answer.binding.question_id)
    {
        return Selection::Escalate(Refusal::Binding);
    }
    let Ok(confidence) = Probability::new(answer.confidence) else {
        return Selection::Escalate(Refusal::Malformed);
    };
    let [left, top, right, bottom] = answer.edges;
    if left >= right
        || top >= bottom
        || right > u64::from(image.width)
        || bottom > u64::from(image.height)
    {
        return Selection::Escalate(Refusal::Geometry);
    }
    if confidence < threshold {
        return Selection::Escalate(Refusal::LowConfidence);
    }
    // Ordering + image bounds prove all four values fit u32; no truncation.
    Selection::Selected(Rectangle {
        edges: [left as u32, top as u32, right as u32, bottom as u32],
    })
}
