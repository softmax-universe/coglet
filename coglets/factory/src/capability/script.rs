//! Target-profile types and bounded evaluation of synthesis replies.
use super::{bad, id};
use coglet_guest_rust::HostError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, HostError>;
pub(super) const POLICY: &str = "factory-capability-policy";
pub(super) const SLOT: &str = "factory-capability-slot";
pub(super) const PROPOSAL_PREFIX: &str = "factory-capability-proposal-";
pub(super) const PROPOSAL_TYPE: &str = "factory_capability_proposal";
pub(super) const PREFIX: &str = "ca9a";
pub(super) const FORMAT: &str = "memory.skills.recipe.v1";
pub(super) const TARGET: &str = "memory/skills";
pub(super) const MAX_STEPS: usize = 8;
pub(super) const MAX_REPLY: usize = 2048;
// A script reply carries code up to the ceiling plus JSON escaping overhead.
const MAX_SCRIPT_REPLY: usize = 48 * 1024;
pub(super) const MAX_CATALOG: usize = 32 * 1024;
// A policy without a target profile keeps the original 4 KiB bound.
pub(super) const LEGACY_CATALOG: usize = 4096;
// Slot, proposal and policy rows may carry target docs and executable code.
pub(super) const MAX_ROW: usize = 64 * 1024;
const MAX_DOCS: usize = 12 * 1024;
const MAX_STATE_SCHEMA: usize = 4096;
// Expanded capability unions must fit without dropping their wire constraints.
// The complete serialized policy is still capped by MAX_CATALOG (32 KiB),
// below the 64 KiB row/DB envelope; per-entry caps do not multiply that budget.
const MAX_ARGS_SCHEMA: usize = 16 * 1024;
const MAX_TARGET_DESCRIPTION: usize = 1024;
const MAX_PARAMS_SCHEMA: usize = 2048;
pub(super) const MAX_DIAGNOSTICS: usize = 4096;
const MAX_TARGET_PRIMITIVES: usize = 32;
const DEFAULT_CODE_BYTES: usize = 4096;
const CODE_BYTES_CEILING: usize = 16 * 1024;
const DEFAULT_TRIAL_STEPS: u32 = 256;
const TRIAL_STEPS_CEILING: u32 = 10_000;
pub(super) const SCRIPT_FORMAT: &str = "memory.skills.script.v1";
/// Runtime target whose skills are static recipes; it admits no executable code.
pub const RECIPE_RUNTIME: &str = "recipe-v1";
// Missing-primitive claims naming these concepts are control flow, which code expresses.
const CONTROL_FLOW: &[&str] = &[
    "loop",
    "loops",
    "repeat",
    "repeating",
    "while",
    "until",
    "if",
    "else",
    "branch",
    "branching",
    "retry",
    "param",
    "params",
    "parameter",
    "parameters",
    "persist",
    "persistence",
    "forever",
    "iterate",
    "iteration",
    "conditional",
    "condition",
    "variable",
    "variables",
];
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub(super) ticket: String,
    pub(super) goal: String,
    pub(super) skill_name: String,
    pub(super) expires_at: u64,
    /// Structured result of trialing a previously proposed script in the target runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) trial_feedback: Option<TrialFeedback>,
    /// Host-confirmed fast-abstained episodes; compiled without a model call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) fulfilled_cluster: Option<super::FulfilledCluster>,
}

/// Trial diagnostics for one retained script proposal. Admits exactly one repair.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrialFeedback {
    /// Retained proposal row key (`proposal_id` from the completion log).
    pub proposal_id: String,
    /// Digest of the trialed script, which must match the retained row.
    pub digest: String,
    /// Bounded structured diagnostics, e.g. failing step, error code and receipts.
    pub diagnostics: serde_json::Value,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    pub(super) owner: String,
    pub(super) reply_sender: String,
    pub(super) model: String,
    #[serde(default)]
    pub(super) primitives: BTreeMap<String, Primitive>,
    /// Embedding-supplied target profile. Absent keeps recipe-only synthesis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<TargetProfile>,
}

/// Generic description of the runtime an embedding wants skills synthesized for.
/// The Factory coglet is identical for every embedding; only this data differs.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TargetProfile {
    /// Extensible runtime identifier, e.g. `js-sandbox-v1` or `recipe-v1`.
    pub runtime_target: String,
    /// Conventions, runtime API and examples, treated as data in the prompt.
    pub target_docs: String,
    /// Description of the read-only live state snapshot visible to code.
    #[serde(default)]
    pub state_schema: serde_json::Value,
    /// Advertised capability catalog the synthesized code may use.
    #[serde(default)]
    pub primitives: BTreeMap<String, TargetPrimitive>,
    #[serde(default)]
    pub limits: TargetLimits,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TargetPrimitive {
    pub description: String,
    #[serde(default)]
    pub args_schema: serde_json::Value,
    #[serde(default)]
    pub constraints: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TargetLimits {
    #[serde(default = "default_code_bytes")]
    pub max_code_bytes: usize,
    #[serde(default = "default_trial_steps")]
    pub max_trial_steps: u32,
    /// Syntax the target accepts; advertised to the model.
    #[serde(default)]
    pub allowed_syntax: Vec<String>,
    /// Substrings that must not appear in synthesized code; enforced.
    #[serde(default)]
    pub forbidden_tokens: Vec<String>,
}

fn default_code_bytes() -> usize {
    DEFAULT_CODE_BYTES
}
fn default_trial_steps() -> u32 {
    DEFAULT_TRIAL_STEPS
}
impl Default for TargetLimits {
    fn default() -> Self {
        Self {
            max_code_bytes: DEFAULT_CODE_BYTES,
            max_trial_steps: DEFAULT_TRIAL_STEPS,
            allowed_syntax: vec![],
            forbidden_tokens: vec![],
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Primitive {
    description: String,
    observed_bindings: BTreeMap<String, BTreeMap<String, SkillArgument>>,
}

/// A scalar in a complete, observed argument binding.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum SkillArgument {
    Boolean(bool),
    Integer(i64),
    Text(String),
}

#[derive(Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
enum Recipe {
    Compose {
        steps: Vec<Selection>,
    },
    Script {
        description: String,
        params_schema: serde_json::Value,
        code: String,
    },
    RequiresNewPrimitiveOrWorldCapability {
        primitive: String,
        reason: String,
    },
    Impossible,
    OutsideBoundary,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    primitive: String,
    binding: String,
}

/// One invocation in a proposed recipe, with its complete argument binding.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SkillInvocation {
    pub primitive: String,
    pub args: BTreeMap<String, SkillArgument>,
}

/// Inert recipe data for a memory/skills consumer.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SkillRecipe {
    pub(super) format: String,
    pub(super) target: String,
    pub skill_id: String,
    pub skill_name: String,
    pub catalog: String,
    pub steps: Vec<SkillInvocation>,
}

/// Executable skill for a runtime target. Inert data until a host-authorized
/// runtime trials and installs it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SkillScript {
    /// Always `memory.skills.script.v1`.
    pub format: String,
    /// Always `script`.
    pub kind: String,
    /// `learned_<skill_name>` with `.`/`-` mapped to `_`.
    pub id: String,
    /// Stable ID derived from runtime target, owner and skill name.
    pub skill_id: String,
    pub skill_name: String,
    pub description: String,
    /// JSON Schema (`type: object`) of the script's parameters.
    pub params_schema: serde_json::Value,
    /// The profile's `runtime_target`.
    pub target: String,
    pub code: String,
    /// `sha256:<lowercase hex>` of the UTF-8 bytes of `code`.
    pub digest: String,
    /// Trial step budget from the target limits.
    pub max_trial_steps: u32,
    pub catalog: String,
    /// Proposal this script repaired from trial feedback, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repaired_from: Option<String>,
}

/// A retained proposal: static recipe or executable script.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum SkillPatch {
    Recipe(SkillRecipe),
    Script(SkillScript),
    Habit(super::SkillHabit),
}

/// Digest convention for script code: `sha256:` plus lowercase hex of the UTF-8 bytes.
pub fn script_digest(code: &str) -> String {
    let hash = Sha256::digest(code.as_bytes());
    let mut out = String::from("sha256:");
    for byte in hash {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
#[derive(Deserialize, Serialize)]
#[allow(clippy::large_enum_variant)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum Outcome {
    Pending,
    Proposed {
        patch: SkillPatch,
    },
    Impossible,
    OutsideBoundary,
    /// A primitive the target genuinely lacks; never for control flow or parameters.
    #[serde(rename = "requires_new_primitive_or_world_capability")]
    RequiresNewPrimitive {
        primitive: String,
        reason: String,
    },
    /// Script failed validation after the single permitted repair.
    Rejected {
        diagnostics: serde_json::Value,
    },
    Stale,
    TimedOut,
    ProviderFailed,
    InvalidResponse,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Slot {
    pub(super) seq: u64,
    pub(super) admission: String,
    pub(super) owner: String,
    pub(super) reply_sender: String,
    pub(super) request: Request,
    pub(super) request_id: String,
    pub(super) reconsidered: bool,
    pub(super) catalog: String,
    pub(super) outcome: Outcome,
    /// Structured diagnostics fed to the single repair pass.
    #[serde(default)]
    pub(super) diagnostics: Option<serde_json::Value>,
    /// Script being repaired from external trial feedback.
    #[serde(default)]
    pub(super) prior: Option<SkillScript>,
    #[serde(default)]
    pub(super) repair_of: Option<String>,
    /// True once the single bounded repair pass has been spent.
    #[serde(default)]
    pub(super) repaired: bool,
}

pub(super) fn parse_row<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    if text.len() > MAX_ROW {
        return Err(HostError::ResourceExhausted);
    }
    serde_json::from_str(text).map_err(|_| bad())
}

pub(super) fn json_row<T: Serialize>(value: &T) -> Result<String> {
    let text = serde_json::to_string(value).map_err(|_| bad())?;
    if text.len() > MAX_ROW {
        return Err(HostError::ResourceExhausted);
    }
    Ok(text)
}

fn prose(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= max
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

pub(super) fn serialized_within(value: &serde_json::Value, max: usize) -> bool {
    serde_json::to_vec(value).is_ok_and(|raw| raw.len() <= max)
}

pub(super) fn bounded(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

pub(super) fn name(s: &str) -> bool {
    bounded(s, 64)
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

pub(super) fn valid_catalog(policy: &Policy) -> bool {
    bounded(&policy.model, 128)
        && bounded(&policy.reply_sender, 128)
        && policy.primitives.len() <= 16
        && policy.primitives.iter().all(|(key, primitive)| {
            safe_primitive_name(key)
                && bounded(&primitive.description, 256)
                && !primitive.observed_bindings.is_empty()
                && primitive.observed_bindings.len() <= 16
                && primitive.observed_bindings.iter().all(|(binding, args)| {
                    name(binding)
                        && args.len() <= 8
                        && args.iter().all(|(arg, value)| {
                            name(arg)
                                && match value {
                                    SkillArgument::Text(s) => bounded(s, 256),
                                    _ => true,
                                }
                        })
                })
        })
        && policy.target.as_ref().is_none_or(valid_target)
        // Without a target profile, a script-free policy must be able to compose.
        && (policy.target.is_some() || !policy.primitives.is_empty())
}

fn safe_primitive_name(key: &str) -> bool {
    name(key)
        && !key
            .split('.')
            .any(|segment| matches!(segment, "request_capability" | "request-capability"))
}

fn valid_target(target: &TargetProfile) -> bool {
    let limits = &target.limits;
    name(&target.runtime_target)
        && prose(&target.target_docs, MAX_DOCS)
        && serialized_within(&target.state_schema, MAX_STATE_SCHEMA)
        && target.primitives.len() <= MAX_TARGET_PRIMITIVES
        && target.primitives.iter().all(|(key, primitive)| {
            safe_primitive_name(key)
                && bounded(&primitive.description, MAX_TARGET_DESCRIPTION)
                && serialized_within(&primitive.args_schema, MAX_ARGS_SCHEMA)
                && primitive.constraints.len() <= 8
                && primitive.constraints.iter().all(|c| bounded(c, 256))
        })
        && (1..=CODE_BYTES_CEILING).contains(&limits.max_code_bytes)
        && (1..=TRIAL_STEPS_CEILING).contains(&limits.max_trial_steps)
        && limits.allowed_syntax.len() <= 8
        && limits.allowed_syntax.iter().all(|s| bounded(s, 64))
        && limits.forbidden_tokens.len() <= 16
        && limits.forbidden_tokens.iter().all(|s| bounded(s, 64))
}

/// The target profile when it admits executable code (anything but `recipe-v1`).
pub(super) fn scripting(policy: &Policy) -> Option<&TargetProfile> {
    policy
        .target
        .as_ref()
        .filter(|target| target.runtime_target != RECIPE_RUNTIME)
}

fn script_error(code: &str, message: &str) -> serde_json::Value {
    serde_json::json!({"errors": [{"code": code, "message": message}]})
}

fn learned_id(skill_name: &str) -> String {
    let mapped: String = skill_name
        .chars()
        .map(|c| if matches!(c, '.' | '-') { '_' } else { c })
        .collect();
    format!("learned_{mapped}")
}

fn validate_script(
    policy: &Policy,
    target: &TargetProfile,
    catalog: &str,
    skill_name: &str,
    raw: (String, serde_json::Value, String),
    repair_of: Option<&str>,
) -> std::result::Result<SkillScript, serde_json::Value> {
    let (description, params_schema, code) = raw;
    let limits = &target.limits;
    if !bounded(&description, 256) {
        return Err(script_error(
            "bad_description",
            "description must be 1 to 256 characters without control characters",
        ));
    }
    if !params_schema.is_object()
        || params_schema.get("type").and_then(|t| t.as_str()) != Some("object")
        || !serialized_within(&params_schema, MAX_PARAMS_SCHEMA)
    {
        return Err(script_error(
            "bad_params_schema",
            "params_schema must be a JSON Schema object with type \"object\" under 2048 bytes",
        ));
    }
    if code.trim().is_empty() {
        return Err(script_error("empty_code", "code must not be empty"));
    }
    if code.len() > limits.max_code_bytes {
        return Err(script_error(
            "code_too_large",
            &format!(
                "code is {} bytes; the target limit is {}",
                code.len(),
                limits.max_code_bytes
            ),
        ));
    }
    if code
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(script_error(
            "control_characters",
            "code contains control characters",
        ));
    }
    if code.contains("request_capability") || code.contains("request-capability") {
        return Err(script_error(
            "recursive_capability",
            "code must not request capabilities",
        ));
    }
    if let Some(token) = limits
        .forbidden_tokens
        .iter()
        .find(|token| code.contains(token.as_str()))
    {
        return Err(script_error(
            "forbidden_token",
            &format!("code uses forbidden token {token:?}"),
        ));
    }
    if target.runtime_target.starts_with("js-")
        || target.runtime_target.starts_with("browser-script-")
    {
        super::prose::check(&code).map_err(|message| script_error("hardcoded_prose", message))?;
    }
    let digest = script_digest(&code);
    Ok(SkillScript {
        format: SCRIPT_FORMAT.into(),
        kind: "script".into(),
        id: learned_id(skill_name),
        skill_id: id(&[&target.runtime_target, &policy.owner, skill_name]),
        skill_name: skill_name.into(),
        description,
        params_schema,
        target: target.runtime_target.clone(),
        code,
        digest,
        max_trial_steps: limits.max_trial_steps,
        catalog: catalog.into(),
        repaired_from: repair_of.map(str::to_owned),
    })
}

fn control_flow_claim(primitive: &str) -> bool {
    primitive
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| CONTROL_FLOW.contains(&token.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
pub(super) fn evaluate(policy: &Policy, catalog: &str, skill_name: &str, raw: &str) -> Outcome {
    evaluate_for(policy, catalog, skill_name, raw, None)
}

pub(super) fn evaluate_for(
    policy: &Policy,
    catalog: &str,
    skill_name: &str,
    raw: &str,
    repair_of: Option<&str>,
) -> Outcome {
    let limit = if scripting(policy).is_some() {
        MAX_SCRIPT_REPLY
    } else {
        MAX_REPLY
    };
    if raw.len() > limit {
        return Outcome::InvalidResponse;
    }
    let steps = match serde_json::from_str(raw) {
        Ok(Some(Recipe::Compose { steps })) if (2..=MAX_STEPS).contains(&steps.len()) => steps,
        Ok(Some(Recipe::Script {
            description,
            params_schema,
            code,
        })) => {
            let Some(target) = scripting(policy) else {
                return Outcome::OutsideBoundary;
            };
            return match validate_script(
                policy,
                target,
                catalog,
                skill_name,
                (description, params_schema, code),
                repair_of,
            ) {
                Ok(script) => Outcome::Proposed {
                    patch: SkillPatch::Script(script),
                },
                Err(diagnostics) => Outcome::Rejected { diagnostics },
            };
        }
        Ok(Some(Recipe::RequiresNewPrimitiveOrWorldCapability { primitive, reason })) => {
            if !name(&primitive) || !bounded(&reason, 512) {
                return Outcome::InvalidResponse;
            }
            if let Some(target) = scripting(policy) {
                // Loops, persistence, state reads, branching and parameters are
                // code, never a missing primitive. A claim that is already
                // advertised is not missing either.
                if control_flow_claim(&primitive) {
                    return Outcome::Rejected {
                        diagnostics: script_error(
                            "control_flow_is_not_a_primitive",
                            "loops, persistence, state reads, receipt branching and parameters are expressed in script code; return a script",
                        ),
                    };
                }
                if target.primitives.contains_key(&primitive)
                    || policy.primitives.contains_key(&primitive)
                {
                    return Outcome::Rejected {
                        diagnostics: script_error(
                            "primitive_is_advertised",
                            "the named primitive is advertised by the target; use it from a script",
                        ),
                    };
                }
            }
            return Outcome::RequiresNewPrimitive { primitive, reason };
        }
        Ok(None | Some(Recipe::Impossible)) => return Outcome::Impossible,
        Ok(Some(Recipe::OutsideBoundary | Recipe::Compose { .. })) => {
            return Outcome::OutsideBoundary;
        }
        Err(_) => return Outcome::InvalidResponse,
    };
    let mut patch = SkillRecipe {
        format: FORMAT.into(),
        target: TARGET.into(),
        skill_id: id(&[TARGET, &policy.owner, skill_name]),
        skill_name: skill_name.into(),
        catalog: catalog.into(),
        steps: Vec::with_capacity(steps.len()),
    };
    for step in steps {
        let Some(args) = policy
            .primitives
            .get(&step.primitive)
            .and_then(|primitive| primitive.observed_bindings.get(&step.binding))
        else {
            return Outcome::OutsideBoundary;
        };
        // Bound the materialized recipe too. A short selection can expand.
        patch.steps.push(SkillInvocation {
            primitive: step.primitive,
            args: args.clone(),
        });
        if !serde_json::to_vec(&patch).is_ok_and(|raw| raw.len() <= MAX_REPLY) {
            return Outcome::OutsideBoundary;
        }
    }
    Outcome::Proposed {
        patch: SkillPatch::Recipe(patch),
    }
}
