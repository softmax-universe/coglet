//! Local, authenticated world-memory projection. No remote reads on the reflex path.
use coglet_fast_loop::policy::ExpectedResult;
use coglet_guest_rust::HostError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
pub const CONFIG: &str = "/code/live-safety.json";
/// Implemented by the authorized Optimizer host's existing manage client. The
/// port must retain signed, admitted artifacts and reapply via manage.patch;
/// this interface grants no authority and never rebuilds Factory output.
pub trait ManagePort {
    fn current_version(&mut self, skill: &str) -> Result<u64>;
    fn known_good(&mut self, skill: &str, version: u64) -> Result<bool>;
    fn manage_patch(
        &mut self,
        skill: &str,
        expected_version: u64,
        admitted_version: u64,
    ) -> Result<()>;
}
pub fn rollback(port: &mut impl ManagePort, entry: &SetAside) -> Result<()> {
    let target = entry
        .rollback_version
        .filter(|v| *v > 0 && *v < entry.version)
        .ok_or(HostError::InvalidArgument)?;
    if !port.known_good(&entry.skill_id, target)? {
        return Err(HostError::PermissionDenied);
    }
    let current = port.current_version(&entry.skill_id)?;
    if current == target {
        return Ok(());
    } // reply-lost recovery, no duplicate patch
    if current != entry.version {
        return Err(HostError::Conflict);
    }
    port.manage_patch(&entry.skill_id, entry.version, target)
}
type Result<T> = std::result::Result<T, HostError>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedDelta {
    pub world: ExpectedResult,
    /// Minimum receipt-backed counts, not UI estimates.
    pub evidence: BTreeMap<String, u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub version: u64,
    pub delta: ExpectedDelta,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub memory: String,
    pub coworld: String,
    pub skills: BTreeMap<String, Binding>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetAside {
    pub skill_id: String,
    pub version: u64,
    pub reason: String,
    pub set_aside_at: u64,
    pub rollback_version: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub coworld: String,
    pub revision: u64,
    pub world: Value,
    pub set_aside: Vec<SetAside>,
    pub receipt_id: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub config: Option<Config>,
    pub snapshot: Option<Snapshot>,
    pub denied: Vec<(String, u64)>,
    pub surprises: BTreeMap<String, u64>,
}
impl State {
    pub fn configure(&mut self, bytes: Option<Vec<u8>>) -> Result<()> {
        let Some(bytes) = bytes else {
            return if self.config.is_some() {
                Err(HostError::PermissionDenied)
            } else {
                Ok(())
            };
        };
        if bytes.len() > 16384 {
            return Err(HostError::ResourceExhausted);
        }
        let c: Config = serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument)?;
        if c.memory.is_empty()
            || c.coworld.is_empty()
            || c.skills.len() > 32
            || c.skills
                .values()
                .any(|b| b.version == 0 || b.delta.evidence.len() > 8)
            || self
                .config
                .as_ref()
                .is_some_and(|old| old.memory != c.memory || old.coworld != c.coworld)
        {
            return Err(HostError::InvalidArgument);
        }
        self.config = Some(c);
        Ok(())
    }
    pub fn install(&mut self, snapshot: Snapshot) -> Result<()> {
        let c = self.config.as_ref().ok_or(HostError::PermissionDenied)?;
        if snapshot.coworld != c.coworld
            || snapshot.set_aside.len() > 128
            || !snapshot.world.is_object()
            || self.snapshot.as_ref().is_some_and(|s| {
                snapshot.revision < s.revision || snapshot.revision == s.revision && &snapshot != s
            })
        {
            return Err(HostError::Conflict);
        }
        self.snapshot = Some(snapshot);
        Ok(())
    }
    pub fn banned(&self, skill: &str) -> Option<&SetAside> {
        let version = self.config.as_ref()?.skills.get(skill)?.version;
        self.snapshot
            .as_ref()?
            .set_aside
            .iter()
            .find(|s| s.skill_id == skill && s.version == version)
    }
    pub fn allowed(&self, skill: &str) -> bool {
        let Some(c) = &self.config else {
            return true;
        };
        let Some(b) = c.skills.get(skill) else {
            return false;
        };
        self.snapshot.is_some()
            && self.banned(skill).is_none()
            && !self.denied.contains(&(skill.into(), b.version))
    }

    pub fn deny_version(&mut self, skill: &str, version: u64) -> Result<()> {
        let key = (skill.into(), version);
        if !self.denied.contains(&key) {
            if self.denied.len() >= 128 {
                return Err(HostError::ResourceExhausted);
            }
            self.denied.push(key);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub skill: String,
    pub version: u64,
    pub delta: ExpectedDelta,
    pub before_revision: u64,
    pub before_world: Value,
}
impl State {
    pub fn check(&self, skill: &str) -> Option<Check> {
        let binding = self.config.as_ref()?.skills.get(skill)?;
        let snapshot = self.snapshot.as_ref()?;
        Some(Check {
            skill: skill.into(),
            version: binding.version,
            delta: binding.delta.clone(),
            before_revision: snapshot.revision,
            before_world: snapshot.world.clone(),
        })
    }
    pub fn verify(&self, check: &Check, receipt_id: &str, evidence: &Value) -> bool {
        self.allowed(&check.skill)
            && !self.denied.contains(&(check.skill.clone(), check.version))
            && self.snapshot.as_ref().is_some_and(|s| {
                !s.set_aside
                    .iter()
                    .any(|e| e.skill_id == check.skill && e.version == check.version)
                    && s.revision > check.before_revision
                    && s.receipt_id.as_deref() == Some(receipt_id)
                    && check.delta.world.verify(&check.before_world, &s.world)
                    && check
                        .delta
                        .evidence
                        .iter()
                        .all(|(key, min)| evidence[key].as_u64().is_some_and(|n| n >= *min))
            })
    }
}
