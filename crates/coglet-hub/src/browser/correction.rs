//! Side-panel steering as typed, authority-free `browser.correction` events.
//!
//! The optional extension side panel may show a transcript and send exactly two
//! messages: a correction ("no, the other inbox") or Stop. Neither carries
//! authority:
//!
//! * a correction is inert steering text for a task the **host** already began
//!   with `task.begin`; it can never start a task, and it can never approve a
//!   `browser.commit` (consent stays on the native card);
//! * Stop is the same `Kill` as the toolbar, with the same stop reason.
//!
//! The wire is closed: unknown message types and unknown fields are refused, so
//! an approval- or begin-shaped message cannot be smuggled through the panel.
//! This module is pure state and parsing; it performs no I/O and holds no grant.
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, fmt};

/// Wire type of a side-panel correction event.
pub const CORRECTION_TYPE: &str = "browser.correction";
/// Wire type of a side-panel Stop request.
pub const STOP_TYPE: &str = "browser.panel_stop";
/// Maximum UTF-8 bytes of one raw panel message.
pub const MAX_MESSAGE_BYTES: usize = 2048;
/// Maximum characters of correction text.
pub const MAX_TEXT_CHARS: usize = 512;
/// Maximum characters of a task id.
pub const MAX_TASK_ID_CHARS: usize = 64;
/// Maximum concurrently begun tasks tracked by one gate; fails closed when full.
pub const MAX_TASKS: usize = 16;
/// `browser.stopped` reason emitted for every user stop, toolbar or panel.
pub const STOP_REASON: &str = "user_toolbar_stop";

/// Why the panel's message was refused. None of these has a side effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CorrectionRefusal {
    /// Not a JSON object of the closed shape, too large, or unknown field.
    Malformed,
    /// A message type the panel is not allowed to send (commit, approve, begin…).
    UnknownType,
    /// Empty, over-long, or containing control characters.
    BadText,
    /// Task id empty, over-long, or not `[A-Za-z0-9._-]`.
    BadTaskId,
    /// No host `task.begin` is live for this task id.
    NoTask,
    /// The task was stopped (Kill); corrections cannot resume it.
    Stopped,
    /// `seq` is not strictly greater than the last admitted one (replay).
    Replay,
    /// Too many live tasks tracked.
    Full,
}

impl fmt::Display for CorrectionRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed panel message",
            Self::UnknownType => "panel message type not permitted",
            Self::BadText => "invalid correction text",
            Self::BadTaskId => "invalid task id",
            Self::NoTask => "no host task.begin for task",
            Self::Stopped => "task stopped",
            Self::Replay => "correction replayed or out of order",
            Self::Full => "too many live tasks",
        })
    }
}

impl std::error::Error for CorrectionRefusal {}

/// A syntactically valid correction. Parsing grants nothing: it must still pass
/// [`CorrectionGate::admit`] against a host-begun task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Correction {
    task_id: String,
    seq: u64,
    text: String,
}

impl Correction {
    pub fn task_id(&self) -> &str {
        &self.task_id
    }
    pub fn seq(&self) -> u64 {
        self.seq
    }
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// The only thing a gate admits: steering text bound to a live task. There is no
/// accessor, conversion or method that yields consent, a grant, or a task start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedCorrection(Correction);

impl AdmittedCorrection {
    pub fn task_id(&self) -> &str {
        self.0.task_id()
    }
    pub fn seq(&self) -> u64 {
        self.0.seq()
    }
    /// Steering text; the planner may weigh it, nothing executes from it.
    pub fn steering_text(&self) -> &str {
        self.0.text()
    }
}

/// `Kill` for the active turn. Identical whichever surface requested it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kill {
    reason: &'static str,
}

impl Kill {
    /// The `browser.stopped` reason to emit.
    pub fn reason(&self) -> &'static str {
        self.reason
    }
}

/// Surface that asked to stop. It is deliberately not part of [`Kill`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopSource {
    Toolbar,
    SidePanel,
}

/// Request for a Kill, independent of surface.
pub fn kill(_source: StopSource) -> Kill {
    Kill {
        reason: STOP_REASON,
    }
}

/// A validated side-panel message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelMessage {
    Correction(Correction),
    Stop { task_id: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CorrectionWire {
    #[serde(rename = "type")]
    kind: String,
    task_id: String,
    seq: u64,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopWire {
    #[serde(rename = "type")]
    kind: String,
    task_id: String,
}

fn valid_task_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_TASK_ID_CHARS
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= MAX_TEXT_CHARS
        && !text.chars().any(char::is_control)
}

impl PanelMessage {
    /// Parse one raw panel message. Only `browser.correction` and
    /// `browser.panel_stop` exist; everything else is refused before any field is
    /// interpreted, so approval- or begin-shaped messages cannot be accepted.
    pub fn parse(raw: &[u8]) -> Result<Self, CorrectionRefusal> {
        if raw.len() > MAX_MESSAGE_BYTES {
            return Err(CorrectionRefusal::Malformed);
        }
        let value: Value = serde_json::from_slice(raw).map_err(|_| CorrectionRefusal::Malformed)?;
        let kind = value
            .as_object()
            .and_then(|map| map.get("type"))
            .and_then(Value::as_str)
            .ok_or(CorrectionRefusal::Malformed)?;
        match kind {
            CORRECTION_TYPE => {
                let wire: CorrectionWire =
                    serde_json::from_value(value).map_err(|_| CorrectionRefusal::Malformed)?;
                debug_assert_eq!(wire.kind, CORRECTION_TYPE);
                if !valid_task_id(&wire.task_id) {
                    return Err(CorrectionRefusal::BadTaskId);
                }
                if !valid_text(&wire.text) {
                    return Err(CorrectionRefusal::BadText);
                }
                Ok(Self::Correction(Correction {
                    task_id: wire.task_id,
                    seq: wire.seq,
                    text: wire.text,
                }))
            }
            STOP_TYPE => {
                let wire: StopWire =
                    serde_json::from_value(value).map_err(|_| CorrectionRefusal::Malformed)?;
                debug_assert_eq!(wire.kind, STOP_TYPE);
                if !valid_task_id(&wire.task_id) {
                    return Err(CorrectionRefusal::BadTaskId);
                }
                Ok(Self::Stop {
                    task_id: wire.task_id,
                })
            }
            _ => Err(CorrectionRefusal::UnknownType),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskState {
    Live { last_seq: Option<u64> },
    Stopped,
}

/// Host-side admission for panel messages. Only the host calls [`begin_task`];
/// there is no panel path to it.
///
/// [`begin_task`]: CorrectionGate::begin_task
#[derive(Debug, Default)]
pub struct CorrectionGate {
    tasks: HashMap<String, TaskState>,
}

impl CorrectionGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a host `task.begin`. Called by the host after its own admission;
    /// never reachable from a [`PanelMessage`]. Re-beginning a stopped task id
    /// is a fresh task and resets its sequence.
    pub fn begin_task(&mut self, task_id: &str) -> Result<(), CorrectionRefusal> {
        if !valid_task_id(task_id) {
            return Err(CorrectionRefusal::BadTaskId);
        }
        if !self.tasks.contains_key(task_id) && self.tasks.len() >= MAX_TASKS {
            return Err(CorrectionRefusal::Full);
        }
        self.tasks
            .insert(task_id.to_owned(), TaskState::Live { last_seq: None });
        Ok(())
    }

    /// Host task end: later corrections for it are refused as having no task.
    pub fn end_task(&mut self, task_id: &str) {
        self.tasks.remove(task_id);
    }

    /// Admit a correction for a host-begun, still-live task, enforcing strictly
    /// increasing `seq`. Refusals leave state unchanged.
    pub fn admit(&mut self, message: Correction) -> Result<AdmittedCorrection, CorrectionRefusal> {
        match self.tasks.get_mut(message.task_id()) {
            None => Err(CorrectionRefusal::NoTask),
            Some(TaskState::Stopped) => Err(CorrectionRefusal::Stopped),
            Some(TaskState::Live { last_seq }) => {
                if last_seq.is_some_and(|last| message.seq <= last) {
                    return Err(CorrectionRefusal::Replay);
                }
                *last_seq = Some(message.seq);
                Ok(AdmittedCorrection(message))
            }
        }
    }

    /// Handle any parsed panel message. Stop kills exactly like the toolbar;
    /// corrections yield steering text only.
    pub fn handle(&mut self, message: PanelMessage) -> Result<PanelOutcome, CorrectionRefusal> {
        match message {
            PanelMessage::Correction(correction) => self.admit(correction).map(PanelOutcome::Steer),
            PanelMessage::Stop { task_id } => {
                if !self.tasks.contains_key(&task_id) {
                    return Err(CorrectionRefusal::NoTask);
                }
                Ok(PanelOutcome::Kill(
                    self.stop(&task_id, StopSource::SidePanel),
                ))
            }
        }
    }

    /// Stop from any surface; marks the task stopped so corrections cannot
    /// resume it. Only a fresh host `task.begin` restarts work.
    pub fn stop(&mut self, task_id: &str, source: StopSource) -> Kill {
        if let Some(state) = self.tasks.get_mut(task_id) {
            *state = TaskState::Stopped;
        }
        kill(source)
    }
}

/// Result of a handled panel message: steering text or a Kill, never consent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelOutcome {
    Steer(AdmittedCorrection),
    Kill(Kill),
}
