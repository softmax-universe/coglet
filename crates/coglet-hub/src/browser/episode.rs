//! Browser episode records that reference frames by handle, never by pixels.
//!
//! An episode is learning data (request, steps, outcome). Loopy inlined raw
//! JPEG bytes as JSON integer arrays (6 to 14 MB per episode). Here a frame is
//! only `{frame_id, sha256, mime, width_px, height_px}` — the shape
//! `browser.screenshot` already returns for the private frame cache. Whether the
//! pixels behind a handle are kept, and for how long, is a separate owner
//! retention policy; nothing in an episode record can carry or extend them.
//!
//! The decoder is closed (`deny_unknown_fields`, bounded strings, bounded counts,
//! bounded total size), so a record carrying inline image bytes under any field
//! name is refused rather than persisted.
use serde::{Deserialize, Serialize};
use std::fmt;

/// Maximum serialized episode size. A real record is a few KiB; an inlined
/// frame is orders of magnitude over this.
pub const MAX_EPISODE_BYTES: usize = 64 * 1024;
/// Maximum steps per episode.
pub const MAX_STEPS: usize = 256;
/// Maximum characters in any free-text field (request, summary, correction).
pub const MAX_TEXT_CHARS: usize = 512;
const MAX_DIMENSION_PX: u32 = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpisodeError {
    /// Frame id is not 32 lowercase hex characters.
    BadFrameId,
    /// Digest is not 64 lowercase hex characters.
    BadSha256,
    /// Dimensions outside 1..=8192.
    BadDimensions,
    /// A text field is empty-where-required, too long or has control characters.
    BadText,
    /// Too many steps.
    TooManySteps,
    /// Not the closed episode shape, or over the size bound (e.g. inline bytes).
    Malformed,
}

impl fmt::Display for EpisodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadFrameId => "frame_id must be 32 lowercase hex characters",
            Self::BadSha256 => "sha256 must be 64 lowercase hex characters",
            Self::BadDimensions => "frame dimensions out of range",
            Self::BadText => "invalid episode text",
            Self::TooManySteps => "too many episode steps",
            Self::Malformed => "malformed or oversized episode record",
        })
    }
}

impl std::error::Error for EpisodeError {}

fn lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn text_ok(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_TEXT_CHARS
        && !value.chars().any(char::is_control)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameMime {
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/png")]
    Png,
}

/// Handle to a frame in the private blob cache. Fields are private and the only
/// constructors validate, so a `FrameRef` cannot hold pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "FrameRefWire")]
pub struct FrameRef {
    frame_id: String,
    sha256: String,
    mime: FrameMime,
    width_px: u32,
    height_px: u32,
}

/// Unvalidated mirror; `FrameRef` deserializes only through `validate`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameRefWire {
    frame_id: String,
    sha256: String,
    mime: FrameMime,
    width_px: u32,
    height_px: u32,
}

impl TryFrom<FrameRefWire> for FrameRef {
    type Error = EpisodeError;
    fn try_from(w: FrameRefWire) -> Result<Self, EpisodeError> {
        Self::new(&w.frame_id, &w.sha256, w.mime, w.width_px, w.height_px)
    }
}

impl FrameRef {
    pub fn new(
        frame_id: &str,
        sha256: &str,
        mime: FrameMime,
        width_px: u32,
        height_px: u32,
    ) -> Result<Self, EpisodeError> {
        let frame = Self {
            frame_id: frame_id.to_owned(),
            sha256: sha256.to_owned(),
            mime,
            width_px,
            height_px,
        };
        frame.validate()?;
        Ok(frame)
    }

    fn validate(&self) -> Result<(), EpisodeError> {
        if !lower_hex(&self.frame_id, 32) {
            return Err(EpisodeError::BadFrameId);
        }
        if !lower_hex(&self.sha256, 64) {
            return Err(EpisodeError::BadSha256);
        }
        let dim = 1..=MAX_DIMENSION_PX;
        if !dim.contains(&self.width_px) || !dim.contains(&self.height_px) {
            return Err(EpisodeError::BadDimensions);
        }
        Ok(())
    }

    pub fn frame_id(&self) -> &str {
        &self.frame_id
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn mime(&self) -> FrameMime {
        self.mime
    }
}

/// How an episode ended; mirrors the typed terminal reasons of the browser spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeOutcome {
    Completed,
    StoppedByUser,
    Refused,
    InferenceUnavailable,
    CredentialRejected,
    BudgetExhausted,
    NoProgress,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EpisodeStep {
    /// One admitted `browser.*` operation and the frame observed afterward.
    Operation {
        tool: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<FrameRef>,
    },
    /// An authority-free side-panel correction that steered the task.
    Correction { seq: u64, text: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "EpisodeRecordWire")]
pub struct EpisodeRecord {
    episode_id: String,
    request: String,
    steps: Vec<EpisodeStep>,
    outcome: EpisodeOutcome,
}

/// Unvalidated mirror; `EpisodeRecord` deserializes only through `validate`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EpisodeRecordWire {
    episode_id: String,
    request: String,
    steps: Vec<EpisodeStep>,
    outcome: EpisodeOutcome,
}

impl TryFrom<EpisodeRecordWire> for EpisodeRecord {
    type Error = EpisodeError;
    fn try_from(w: EpisodeRecordWire) -> Result<Self, EpisodeError> {
        Self::new(&w.episode_id, &w.request, w.steps, w.outcome)
    }
}

impl EpisodeRecord {
    pub fn new(
        episode_id: &str,
        request: &str,
        steps: Vec<EpisodeStep>,
        outcome: EpisodeOutcome,
    ) -> Result<Self, EpisodeError> {
        let record = Self {
            episode_id: episode_id.to_owned(),
            request: request.to_owned(),
            steps,
            outcome,
        };
        record.validate()?;
        Ok(record)
    }

    fn validate(&self) -> Result<(), EpisodeError> {
        if !text_ok(&self.episode_id) || !text_ok(&self.request) {
            return Err(EpisodeError::BadText);
        }
        if self.steps.len() > MAX_STEPS {
            return Err(EpisodeError::TooManySteps);
        }
        for step in &self.steps {
            match step {
                EpisodeStep::Operation { tool, frame, .. } => {
                    if !text_ok(tool) {
                        return Err(EpisodeError::BadText);
                    }
                    if let Some(frame) = frame {
                        frame.validate()?;
                    }
                }
                EpisodeStep::Correction { text, .. } => {
                    if !text_ok(text) {
                        return Err(EpisodeError::BadText);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn episode_id(&self) -> &str {
        &self.episode_id
    }
    pub fn steps(&self) -> &[EpisodeStep] {
        &self.steps
    }
    pub fn outcome(&self) -> EpisodeOutcome {
        self.outcome
    }

    /// Frame handles referenced by this episode, in step order.
    pub fn frames(&self) -> impl Iterator<Item = &FrameRef> {
        self.steps.iter().filter_map(|step| match step {
            EpisodeStep::Operation { frame, .. } => frame.as_ref(),
            EpisodeStep::Correction { .. } => None,
        })
    }

    /// Canonical persisted form.
    pub fn to_json(&self) -> Result<Vec<u8>, EpisodeError> {
        let bytes = serde_json::to_vec(self).map_err(|_| EpisodeError::Malformed)?;
        if bytes.len() > MAX_EPISODE_BYTES {
            return Err(EpisodeError::Malformed);
        }
        Ok(bytes)
    }

    /// Decode a persisted record; every field is re-validated on the way in.
    pub fn from_json(raw: &[u8]) -> Result<Self, EpisodeError> {
        if raw.len() > MAX_EPISODE_BYTES {
            return Err(EpisodeError::Malformed);
        }
        // Decoding validates through `try_from`; any failure is a refusal.
        serde_json::from_slice(raw).map_err(|_| EpisodeError::Malformed)
    }
}
