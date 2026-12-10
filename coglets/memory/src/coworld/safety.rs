//! Data-only safety registry and bounded spatial overlay projection.
use super::{Result, label, require, world::Point};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SetAside {
    pub skill_id: String,
    pub version: u64,
    pub reason: String,
    pub set_aside_at: u64,
    pub rollback_version: Option<u64>,
}
impl SetAside {
    pub fn validate(&self) -> Result<()> {
        label(&self.skill_id)?;
        require(
            self.version > 0
                && !self.reason.trim().is_empty()
                && self.reason.len() <= 256
                && self
                    .rollback_version
                    .is_none_or(|v| v > 0 && v < self.version),
        )
    }
}
pub const MAX_AGENT_BLOCKS: usize = 256;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AgentBlock {
    pub agent: String,
    pub at: Point,
    pub block: Option<String>,
    pub receipt_id: String,
}
impl AgentBlock {
    pub fn validate(&self) -> Result<()> {
        label(&self.agent)?;
        require(
            self.receipt_id.len() == 32
                && self
                    .receipt_id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        )?;
        if let Some(block) = &self.block {
            label(block)?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Attribution {
    pub revision: u64,
    pub entry: AgentBlock,
}
