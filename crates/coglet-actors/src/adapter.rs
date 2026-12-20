//! Level 0.3 — `Adapter`: bidirectional capability boundary, epoch-fenced grants, and pacing snapshots.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use crate::actor::{ActionId, AdapterId, CapName, CorrId};

pub type AdapterValue = serde_json::Value;
pub type AvailableSlots = u32;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("adapter error ({code}, retryable={retryable}): {message}")]
pub struct AdapterError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl AdapterError {
    pub fn permission_denied(msg: impl Into<String>) -> Self {
        Self {
            code: "permission_denied".into(),
            message: msg.into(),
            retryable: false,
        }
    }

    pub fn killed(reason: impl Into<String>) -> Self {
        Self {
            code: "unavailable".into(),
            message: format!("adapter killed: {}", reason.into()),
            retryable: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityEntry {
    pub name: CapName,
    pub version: String,
    pub read_only: bool,
}

/// Epoch-fenced capability grant snapshot with optional latched `kill` off-switch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantSnapshot {
    pub epoch: u64,
    pub entries: BTreeSet<CapName>,
    pub killed_reason: Option<String>,
}

impl GrantSnapshot {
    pub fn is_granted(&self, capability: &str) -> bool {
        self.killed_reason.is_none() && self.entries.contains(capability)
    }

    pub fn authorize(&self, caller_epoch: u64, capability: &str) -> Result<(), AdapterError> {
        if let Some(reason) = &self.killed_reason {
            return Err(AdapterError::killed(reason.clone()));
        }
        if caller_epoch != self.epoch {
            return Err(AdapterError {
                code: "conflict".into(),
                message: format!("stale grant epoch {caller_epoch} != current {}", self.epoch),
                retryable: true,
            });
        }
        if !self.entries.contains(capability) {
            return Err(AdapterError::permission_denied(format!(
                "capability `{capability}` not granted"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdapterRead {
    pub correlation_id: CorrId,
    pub adapter: AdapterId,
    pub capability: CapName,
    pub args: AdapterValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdapterAction {
    pub action_id: ActionId,
    pub correlation_id: CorrId,
    pub adapter: AdapterId,
    pub capability: CapName,
    pub args: AdapterValue,
    pub deadline_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionAccept {
    pub action_id: ActionId,
    pub correlation_id: CorrId,
    pub accepted: bool,
    pub error: Option<AdapterError>,
}

impl ActionAccept {
    pub fn ok(action_id: impl Into<String>, correlation_id: impl Into<String>) -> Self {
        Self {
            action_id: action_id.into(),
            correlation_id: correlation_id.into(),
            accepted: true,
            error: None,
        }
    }

    pub fn rejected(
        action_id: impl Into<String>,
        correlation_id: impl Into<String>,
        error: AdapterError,
    ) -> Self {
        Self {
            action_id: action_id.into(),
            correlation_id: correlation_id.into(),
            accepted: false,
            error: Some(error),
        }
    }
}

/// Dual LLM token headroom + hardware capability pool availability pushed by `PacerAdapter`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PacingSnapshot {
    pub headroom: f64,
    pub build_headroom_ratio: f64,
    pub max_paced_concurrency: u32,
    pub interactive_floor: f64,
    pub background_shed_threshold: f64,
    #[serde(with = "capability_pools_serde")]
    pub capability_pools: BTreeMap<BTreeSet<String>, AvailableSlots>,
}

impl Default for PacingSnapshot {
    fn default() -> Self {
        Self {
            headroom: 1.0,
            build_headroom_ratio: 1.0,
            max_paced_concurrency: 8,
            interactive_floor: 0.20,
            background_shed_threshold: 0.30,
            capability_pools: BTreeMap::new(),
        }
    }
}

impl PacingSnapshot {
    pub fn slots_for_tags(&self, required: &BTreeSet<String>) -> AvailableSlots {
        self.capability_pools
            .iter()
            .filter(|(pool_tags, _)| required.is_subset(pool_tags))
            .map(|(_, slots)| *slots)
            .max()
            .unwrap_or(0)
    }
}

mod capability_pools_serde {
    use super::*;

    pub fn serialize<S: Serializer>(
        pools: &BTreeMap<BTreeSet<String>, AvailableSlots>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let encoded: BTreeMap<String, AvailableSlots> = pools
            .iter()
            .map(|(tags, slots)| (tags.iter().cloned().collect::<Vec<_>>().join("|"), *slots))
            .collect();
        encoded.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<BTreeSet<String>, AvailableSlots>, D::Error> {
        let encoded = BTreeMap::<String, AvailableSlots>::deserialize(deserializer)?;
        Ok(encoded
            .into_iter()
            .map(|(joined, slots)| {
                let tags = if joined.is_empty() {
                    BTreeSet::new()
                } else {
                    joined.split('|').map(str::to_owned).collect()
                };
                (tags, slots)
            })
            .collect())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InboundAdapterNotice {
    pub adapter: AdapterId,
    pub capability: CapName,
    pub event_name: String,
    pub payload: AdapterValue,
}

/// Thread-safe push sink given to `Adapter::subscribe`.
#[derive(Clone)]
pub struct AdapterInboundSink {
    callback: Arc<dyn Fn(InboundAdapterNotice) + Send + Sync>,
}

impl AdapterInboundSink {
    pub fn new(callback: impl Fn(InboundAdapterNotice) + Send + Sync + 'static) -> Self {
        Self {
            callback: Arc::new(callback),
        }
    }

    pub fn buffered() -> (Self, Arc<Mutex<Vec<InboundAdapterNotice>>>) {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let buf_clone = Arc::clone(&buf);
        let sink = Self::new(move |ev| {
            if let Ok(mut guard) = buf_clone.lock() {
                guard.push(ev);
            }
        });
        (sink, buf)
    }

    pub fn send(&self, notice: InboundAdapterNotice) {
        (self.callback)(notice);
    }
}

/// Bidirectional external capability boundary supporting events, bounded observations, and actions.
pub trait Adapter: Send + Sync {
    fn capabilities(&self) -> (u64, Vec<CapabilityEntry>);
    fn grants(&self) -> GrantSnapshot;
    fn subscribe(&self, sink: AdapterInboundSink);
    fn observe(
        &self,
        grant_epoch: u64,
        req: AdapterRead,
    ) -> BoxFuture<'_, Result<(AdapterValue, u64), AdapterError>>;
    fn act(
        &self,
        grant_epoch: u64,
        req: AdapterAction,
    ) -> BoxFuture<'_, Result<ActionAccept, AdapterError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_snapshot_enforces_epoch_capabilities_and_kill_switch() {
        let mut grants = GrantSnapshot {
            epoch: 3,
            entries: BTreeSet::from(["git.merge".to_owned(), "storage.tx".to_owned()]),
            killed_reason: None,
        };
        assert!(grants.authorize(3, "git.merge").is_ok());
        assert!(grants.authorize(2, "git.merge").is_err());
        assert!(grants.authorize(3, "caos.macbook").is_err());

        grants.killed_reason = Some("operator emergency stop".into());
        assert!(!grants.is_granted("git.merge"));
        assert_eq!(
            grants.authorize(3, "git.merge").unwrap_err().code,
            "unavailable"
        );
    }

    #[test]
    fn pacing_snapshot_roundtrips_json_with_tag_set_keys() {
        let mut pools = BTreeMap::new();
        pools.insert(
            BTreeSet::from(["runtime:caos-daveey".to_owned(), "caos:linux".to_owned()]),
            4,
        );
        let snap = PacingSnapshot {
            capability_pools: pools,
            ..PacingSnapshot::default()
        };
        let json = serde_json::to_string(&snap).expect("json serialize");
        let back: PacingSnapshot = serde_json::from_str(&json).expect("json deserialize");
        assert_eq!(snap, back);
        assert_eq!(
            back.slots_for_tags(&BTreeSet::from(["caos:linux".to_owned()])),
            4
        );
    }
}
