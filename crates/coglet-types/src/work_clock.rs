//! Separate executor time from the immutable origin tuple.
//!
//! This is arithmetic, NOT clock discovery or authentication. The native host
//! must authenticate the complete mapping against the actual retained origin
//! and executor runtime anchors and the current peer session before admitting a
//! guest step or publishing any of its effects. A code file by itself is not
//! that proof. No wire payload may supply this mapping.
use serde::{Deserialize, Serialize};

pub const MAX_LIFETIME_US: u64 = 30_000_000;
pub const CLOCK_PATH: &str = "/code/fast-loop/work-clock.json";

/// Trusted supervisor calibration: the original runtime was sampled between
/// `executor_before` and `executor_after` in the executor's ACTUAL runtime epoch.
/// Project from the EARLIER endpoint, never the midpoint/later endpoint: network
/// uncertainty can shorten an origin expiry, never extend it. The supervisor
/// owns clock-rate/uncertainty qualification over this bounded validity window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockMapping {
    pub origin_router: String,
    pub executor_router: String,
    pub origin: String,
    pub owner: String,
    pub executor: String,
    pub origin_anchor: String,
    pub executor_anchor: String,
    pub peer_epoch: String,
    pub work_epoch: u64,
    pub origin_sample: u64,
    pub executor_before: u64,
    pub executor_after: u64,
    pub valid_until: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionDeadline {
    pub mapping: ClockMapping,
    pub local_deadline: u64,
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn principal(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|s| hex(s, 64))
}
impl ClockMapping {
    pub fn valid(&self) -> bool {
        principal(&self.origin_router, "hub:")
            && principal(&self.executor_router, "hub:")
            && self.origin_router != self.executor_router
            && principal(&self.origin, "coglet:")
            && principal(&self.owner, "coglet:")
            && principal(&self.executor, "coglet:")
            && self.origin != self.executor
            && hex(&self.origin_anchor, 64)
            && hex(&self.executor_anchor, 64)
            && hex(&self.peer_epoch, 32)
            && self.work_epoch > 0
            && self.origin_sample > 0
            && self.executor_before > 0
            && self.executor_before <= self.executor_after
            && self.executor_after < self.valid_until
            && self
                .valid_until
                .checked_sub(self.executor_before)
                .is_some_and(|lifetime| lifetime <= MAX_LIFETIME_US)
    }

    pub fn deadline(&self, origin_deadline: u64, now: u64) -> Option<ExecutionDeadline> {
        if !self.valid() || now < self.executor_after || now >= self.valid_until {
            return None;
        }
        let remaining = origin_deadline.checked_sub(self.origin_sample)?;
        let projected = self.executor_before.checked_add(remaining)?;
        if projected.checked_sub(now)? > MAX_LIFETIME_US {
            return None;
        }
        let local_deadline = projected.min(self.valid_until);
        let lifetime = local_deadline.checked_sub(now)?;
        if lifetime == 0 || lifetime > MAX_LIFETIME_US {
            return None;
        }
        Some(ExecutionDeadline {
            mapping: self.clone(),
            local_deadline,
        })
    }
}
impl ExecutionDeadline {
    pub fn current(&self, mapping: Option<&ClockMapping>, origin_deadline: u64, now: u64) -> bool {
        mapping == Some(&self.mapping)
            && self.mapping.deadline(origin_deadline, now).as_ref() == Some(self)
    }
}

/// Request-indexed runtime replay data. This is NOT live execution evidence.
/// Legacy code-clock provisioning stays separate and cannot fill missing rows.
pub const PROJECTION_PATH: &str = "/data/runtime/work-clock.json";
pub const MAX_PROJECTION_BYTES: usize = 1_048_576;
pub const MAX_REQUESTS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestClock {
    /// Exact immutable nine-field intent.request body, not a local deadline.
    pub body: serde_json::Value,
    pub correlation: String,
    pub mapping: ClockMapping,
}
impl RequestClock {
    pub fn valid(&self, id: &str) -> bool {
        let b = &self.body;
        hex(id, 32)
            && b.as_object().is_some_and(|o| o.len() == 9)
            && b["request"].as_str() == Some(id)
            && b["owner"].as_str() == Some(&self.mapping.owner)
            && b["executor"].as_str() == Some(&self.mapping.executor)
            && b["epoch"].as_u64() == Some(self.mapping.work_epoch)
            && ["turn", "call"]
                .iter()
                .all(|k| b[k].as_str().is_some_and(|s| hex(s, 32)))
            && matches!(b["kind"].as_str(), Some("ask" | "remember" | "recall"))
            && b["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 4096)
            && hex(&self.correlation, 32)
            && b["deadline"].as_u64().is_some_and(|d| {
                self.mapping
                    .deadline(d, self.mapping.executor_after)
                    .is_some()
            })
    }
}
/// Never evict/rebind entries. Capacity exhaustion requires an independently
/// authorized new installation, not erasing already-admitted request meanings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestClocks {
    pub requests: std::collections::BTreeMap<String, RequestClock>,
}
impl RequestClocks {
    pub fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() > MAX_PROJECTION_BYTES {
            return None;
        }
        // Canonical Value round-trip rejects duplicate keys and alternate bytes.
        let value: serde_json::Value = serde_json::from_slice(raw).ok()?;
        if serde_json::to_vec(&value).ok()?.as_slice() != raw {
            return None;
        }
        let decoded: Self = serde_json::from_value(value).ok()?;
        (decoded.requests.len() <= MAX_REQUESTS
            && decoded.requests.iter().all(|(id, p)| p.valid(id)))
        .then_some(decoded)
    }
    /// Append exactly one new binding; no retries can renew/remap an old row.
    pub fn extends(&self, old: &Self, id: &str, executor: &str) -> bool {
        self.requests.len() == old.requests.len() + 1
            && !old.requests.contains_key(id)
            && self
                .requests
                .get(id)
                .is_some_and(|p| p.mapping.executor == executor)
            && old
                .requests
                .iter()
                .all(|(id, p)| self.requests.get(id) == Some(p))
            && self
                .requests
                .values()
                .all(|p| p.mapping.executor == executor)
    }
}
