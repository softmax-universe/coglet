//! Declarative trusted-local data, never execution or authority.
use super::{Result, label, require};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_BUNDLES: usize = 64;
pub const MAX_MEMBERS: usize = 8;
pub const MAX_LABELS: usize = 32;
// A single query must fit the existing 60,000-byte variable reply budget,
// including its receipt wrapper. Batches can still exhaust their shared budget.
pub const MAX_RESOLVED_BYTES: usize = 48 * 1024;

fn labels(values: &[String]) -> Result<()> {
    require(values.len() <= MAX_LABELS)?;
    let mut seen = BTreeSet::new();
    for value in values {
        label(value)?;
        require(seen.insert(value))?;
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScopeProfile {
    pub adapter_kinds: Vec<String>,
    pub required_capabilities: Vec<String>,
    pub domain_tags: Vec<String>,
    pub negative_exclusions: Vec<String>,
}
impl ScopeProfile {
    pub(crate) fn validate(&self) -> Result<()> {
        labels(&self.adapter_kinds)?;
        labels(&self.required_capabilities)?;
        labels(&self.domain_tags)?;
        labels(&self.negative_exclusions)
    }
    // Empty adapter list means any; all domains/capabilities are required.
    // Negative labels match either the adapter or any current domain tag.
    pub(crate) fn eligible(&self, context: &BundleContext) -> bool {
        (self.adapter_kinds.is_empty() || self.adapter_kinds.contains(&context.adapter_kind))
            && self
                .required_capabilities
                .iter()
                .all(|v| context.capabilities.contains(v))
            && self
                .domain_tags
                .iter()
                .all(|v| context.domain_tags.contains(v))
            && !self
                .negative_exclusions
                .iter()
                .any(|v| v == &context.adapter_kind || context.domain_tags.contains(v))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillProfile {
    pub skill_id: String,
    pub scope_profile: ScopeProfile,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub id: String,
    /// Ordered references to existing skills, not nested bundles.
    pub members: Vec<String>,
    pub preconditions: Vec<String>,
    /// Descriptive only: retrieval never asserts these facts or executes members.
    pub postconditions: Vec<String>,
    pub scope_profile: ScopeProfile,
}
impl Bundle {
    pub(crate) fn validate(&self) -> Result<()> {
        label(&self.id)?;
        require(!self.members.is_empty() && self.members.len() <= MAX_MEMBERS)?;
        labels(&self.members)?;
        labels(&self.preconditions)?;
        labels(&self.postconditions)?;
        self.scope_profile.validate()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleContext {
    pub adapter_kind: String,
    pub capabilities: Vec<String>,
    pub domain_tags: Vec<String>,
    pub preconditions: Vec<String>,
}
impl BundleContext {
    pub(crate) fn validate(&self) -> Result<()> {
        label(&self.adapter_kind)?;
        labels(&self.capabilities)?;
        labels(&self.domain_tags)?;
        labels(&self.preconditions)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedBundle {
    pub bundle: Bundle,
    pub skills: Vec<super::skill::Skill>,
}
