//! Requests an owner makes about another coglet. The host only checks the grant
//! and carries them out; when to use them is the owner's decision.
//!
//! Actions of one step run in the order they were emitted, per target. After one
//! fails, the later ones of that step for the same target do not run and answer
//! `failed` with `retryable: true`.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Event: a coglet this one owns stopped on a failed step. The host repeats it
/// until the owner has committed a step that consumed it.
pub const FAULTED: &str = "coglet.faulted";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub coglet: String,
    /// The code revision that failed.
    pub revision: String,
    pub reason: String,
    /// The event whose step failed; the host still holds it.
    pub event_id: String,
    /// Names this fault. A repeated report keeps it, a new fault gets a new one,
    /// even when the same event fails again.
    pub fault_id: String,
}

/// Every action also needs a grant for its capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Manage {
    /// Creates a stopped coglet the caller owns. The same name returns the same coglet.
    Create {
        name: String,
        revision: String,
    },
    /// Like `Create`, with the code and saved state of `coglet`.
    Copy {
        coglet: String,
        name: String,
    },
    Start {
        coglet: String,
    },
    Stop {
        coglet: String,
    },
    Read {
        coglet: String,
    },
    /// Takes effect between two steps, and only if `expected` is still installed.
    SetCode {
        coglet: String,
        revision: String,
        expected: String,
    },
    /// Puts the event of a fault first in the queue again.
    Redeliver {
        coglet: String,
        event_id: String,
    },
    /// Discards the event of a fault.
    Drop {
        coglet: String,
        event_id: String,
    },
}

impl Manage {
    pub fn capability(&self) -> &'static str {
        match self {
            Self::Create { .. } => "coglet.create",
            Self::Copy { .. } => "coglet.copy",
            Self::Start { .. } => "coglet.start",
            Self::Stop { .. } => "coglet.stop",
            Self::Read { .. } => "coglet.read",
            Self::SetCode { .. } => "coglet.set_code",
            Self::Redeliver { .. } => "coglet.redeliver",
            Self::Drop { .. } => "coglet.drop",
        }
    }
    pub fn args(&self) -> Value {
        match self {
            Self::Create { name, revision } => json!({"name": name, "revision": revision}),
            Self::Copy { coglet, name } => json!({"coglet": coglet, "name": name}),
            Self::Start { coglet } | Self::Stop { coglet } | Self::Read { coglet } => {
                json!({"coglet": coglet})
            }
            Self::SetCode {
                coglet,
                revision,
                expected,
            } => json!({"coglet": coglet, "revision": revision, "expected": expected}),
            Self::Redeliver { coglet, event_id } | Self::Drop { coglet, event_id } => {
                json!({"coglet": coglet, "event_id": event_id})
            }
        }
    }
}

/// Answer to `Create`, `Copy` and `Read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    pub coglet: String,
    /// Where `router.send` reaches it.
    pub path: String,
    pub revision: String,
    /// `running`, `stopped` or `faulted`.
    pub state: String,
}
