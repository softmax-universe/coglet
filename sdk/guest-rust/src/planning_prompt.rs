//! Explicit, local planning-prompt layout; never calls a provider or stages effects.
//!
//! Stable identity, instructions, canonical kit and reply schema appear only in
//! `system`; observations, events, goals and program appear only in `user`.
//! Kit verbs sort by UTF-8 bytes (unlike the older ordered Python/Go helpers).
//! JSON object keys sort recursively; arrays retain order, strings are not
//! normalized, and only signed 64-bit integer JSON numbers are accepted.
//! Empty sections are retained. A schema is opaque JSON, not validated here.
//! Callers still validate replies and enforce all grants and effect policies.
//! This layout makes no provider cache-hit, token-budget or authority claim.
//!
//! ```
//! use coglet_guest_rust::planning_prompt::{StablePrompt, PromptTail, Limits};
//! use serde_json::json;
//! let schema = json!({"type": "object"});
//! let stable = StablePrompt {
//!     identity: "example helper", instructions: "Choose a legal next step.",
//!     kit: &["wait", "inspect"], reply_schema: &schema,
//! };
//! let empty = json!(null);
//! let observation = json!({"position": [1, 2]});
//! let prompt = stable.build(PromptTail {
//!     observations: &observation, events: &empty, goals: &empty, program: &empty,
//! }, Limits::default())?;
//! assert!(prompt.system.contains("inspect"));
//! assert!(prompt.user.contains("position"));
//! // Pass these strings explicitly to an existing caller-owned request if desired.
//! # Ok::<(), coglet_guest_rust::planning_prompt::Refusal>(())
//! ```

use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use serde_json::Value;
use std::io::{self, Write};

/// Borrowed standing context. No input is retained or mutated by `build`.
#[derive(Debug, Clone, Copy)]
pub struct StablePrompt<'a> {
    pub identity: &'a str,
    pub instructions: &'a str,
    /// Unique ASCII verbs: an alphabetic first byte, then alphanumeric/`_`/`-`/`.`.
    pub kit: &'a [&'a str],
    pub reply_schema: &'a Value,
}

/// Caller-owned volatile context, serialized exclusively into the user tail.
#[derive(Debug, Clone, Copy)]
pub struct PromptTail<'a> {
    pub observations: &'a Value,
    pub events: &'a Value,
    pub goals: &'a Value,
    pub program: &'a Value,
}

/// Owned output. Failure returns no partial or truncated prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanningPrompt {
    pub system: String,
    pub user: String,
}

/// Inclusive resource limits. Zero or values above the documented hard ceilings
/// are refused. Input bytes count UTF-8 strings and object keys, eight bytes per
/// integer, and one per bool/null, across both contexts (not JSON punctuation).
/// Nodes count JSON values plus identity, instructions and each kit verb; object
/// keys consume bytes but not nodes. Root JSON values have depth one.
/// Output bytes count both encoded strings together, including escaping/framing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Hard ceiling: 1 MiB.
    pub max_input_bytes: usize,
    /// Hard ceiling: 2 MiB.
    pub max_output_bytes: usize,
    /// Hard ceiling: 65,536.
    pub max_nodes: usize,
    /// Hard ceiling: 64.
    pub max_depth: usize,
    /// Hard ceiling: 1,024 (an empty kit is still accepted).
    pub max_kit_verbs: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 1024 * 1024,
            max_output_bytes: 2 * 1024 * 1024,
            max_nodes: 65_536,
            max_depth: 64,
            max_kit_verbs: 1024,
        }
    }
}

/// Local typed refusal, with no input bytes included in diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("invalid planning prompt limits")]
    InvalidLimits,
    #[error("planning prompt input byte limit exceeded")]
    InputTooLarge,
    #[error("planning prompt node limit exceeded")]
    TooManyNodes,
    #[error("planning prompt depth limit exceeded")]
    TooDeep,
    #[error("planning prompt kit limit exceeded")]
    TooManyVerbs,
    #[error("malformed planning prompt verb")]
    InvalidVerb,
    #[error("duplicate planning prompt verb")]
    DuplicateVerb,
    #[error("planning prompt number is not a signed 64-bit integer")]
    UnsupportedNumber,
    #[error("planning prompt output byte limit exceeded")]
    OutputTooLarge,
}

impl StablePrompt<'_> {
    /// Validate, canonicalize and encode, without host calls or input edits.
    /// Refusals are deterministic: limits, kit count, input traversal, kit grammar,
    /// duplicates, then output. This is not an automatic `Context::llm` wrapper.
    pub fn build(&self, tail: PromptTail<'_>, limits: Limits) -> Result<PlanningPrompt, Refusal> {
        let hard = Limits::default();
        for (value, ceiling) in [
            (limits.max_input_bytes, hard.max_input_bytes),
            (limits.max_output_bytes, hard.max_output_bytes),
            (limits.max_nodes, hard.max_nodes),
            (limits.max_depth, hard.max_depth),
            (limits.max_kit_verbs, hard.max_kit_verbs),
        ] {
            if value == 0 || value > ceiling {
                return Err(Refusal::InvalidLimits);
            }
        }
        if self.kit.len() > limits.max_kit_verbs {
            return Err(Refusal::TooManyVerbs);
        }
        let mut budget = Budget {
            limits,
            bytes: 0,
            nodes: 0,
        };
        budget.scalar(self.identity.len())?;
        budget.scalar(self.instructions.len())?;
        for verb in self.kit {
            budget.scalar(verb.len())?;
        }
        for value in [
            self.reply_schema,
            tail.observations,
            tail.events,
            tail.goals,
            tail.program,
        ] {
            budget.value(value, 1)?;
        }
        for verb in self.kit {
            if !verb.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                || !verb
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            {
                return Err(Refusal::InvalidVerb);
            }
        }
        let mut kit = self.kit.to_vec();
        kit.sort_unstable();
        if kit.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(Refusal::DuplicateVerb);
        }
        #[derive(Serialize)]
        struct System<'a> {
            identity: &'a str,
            instructions: &'a str,
            kit: Vec<&'a str>,
            reply_schema: Canonical<'a>,
        }
        #[derive(Serialize)]
        struct User<'a> {
            observations: Canonical<'a>,
            events: Canonical<'a>,
            goals: Canonical<'a>,
            program: Canonical<'a>,
        }
        let system = encode(
            &System {
                identity: self.identity,
                instructions: self.instructions,
                kit,
                reply_schema: Canonical(self.reply_schema),
            },
            limits.max_output_bytes,
        )?;
        let user = encode(
            &User {
                observations: Canonical(tail.observations),
                events: Canonical(tail.events),
                goals: Canonical(tail.goals),
                program: Canonical(tail.program),
            },
            limits.max_output_bytes - system.len(),
        )?;
        Ok(PlanningPrompt { system, user })
    }
}

struct Budget {
    limits: Limits,
    bytes: usize,
    nodes: usize,
}
impl Budget {
    fn bytes(&mut self, amount: usize) -> Result<(), Refusal> {
        if amount > self.limits.max_input_bytes - self.bytes {
            return Err(Refusal::InputTooLarge);
        }
        self.bytes += amount;
        Ok(())
    }
    fn scalar(&mut self, bytes: usize) -> Result<(), Refusal> {
        if self.nodes == self.limits.max_nodes {
            return Err(Refusal::TooManyNodes);
        }
        self.nodes += 1;
        self.bytes(bytes)
    }
    fn value(&mut self, value: &Value, depth: usize) -> Result<(), Refusal> {
        if depth > self.limits.max_depth {
            return Err(Refusal::TooDeep);
        }
        self.scalar(0)?;
        match value {
            Value::Null | Value::Bool(_) => self.bytes(1),
            Value::Number(n) => {
                if n.as_i64().is_none() {
                    return Err(Refusal::UnsupportedNumber);
                }
                self.bytes(8)
            }
            Value::String(s) => self.bytes(s.len()),
            Value::Array(items) => {
                for item in items {
                    self.value(item, depth + 1)?;
                }
                Ok(())
            }
            Value::Object(fields) => {
                for (key, value) in fields {
                    self.bytes(key.len())?;
                    self.value(value, depth + 1)?;
                }
                Ok(())
            }
        }
    }
}

// Explicit sorting keeps this independent of serde_json's map feature choices.
struct Canonical<'a>(&'a Value);
impl Serialize for Canonical<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(&Canonical(item))?;
                }
                seq.end()
            }
            Value::Object(fields) => {
                let mut keys: Vec<_> = fields.keys().collect();
                keys.sort_unstable();
                let mut map = serializer.serialize_map(Some(keys.len()))?;
                for key in keys {
                    map.serialize_entry(key, &Canonical(&fields[key]))?;
                }
                map.end()
            }
            other => other.serialize(serializer),
        }
    }
}

struct BoundedWriter {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("planning prompt output limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encode(value: &impl Serialize, limit: usize) -> Result<String, Refusal> {
    let mut writer = BoundedWriter {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut writer, value).map_err(|_| Refusal::OutputTooLarge)?;
    // serde_json emits valid UTF-8 from the validated Value/string types.
    Ok(String::from_utf8(writer.bytes).expect("JSON serializer emitted invalid UTF-8"))
}
