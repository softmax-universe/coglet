use crate::guest::decision::{AnswerError, Probability};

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
        if !crate::math::valid_dimensions(width, height) {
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
    if !crate::math::valid_edges(answer.edges, image.width, image.height) {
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
