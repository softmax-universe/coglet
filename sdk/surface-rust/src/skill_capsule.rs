//! Opt-in, caller-owned trace-to-capsule trials. No backend, IO, grants, signing,
//! installation, persistence, or model execution is involved. IDs are opaque exact
//! UTF-8 archive identities, not authentication or cryptographic content hashes.
//! The caller must supply authentic authorized successful archived calls. This
//! utility checks their internal consistency, not the truth of that assertion.
//!
//! All limits count UTF-8 bytes (no Unicode normalization). Typed inputs avoid a
//! second JSON/wire contract. Validation walks borrowed inputs before cloning;
//! errors return no partial capsule/result and never mutate caller-owned data.

pub const MAX_CALLS: usize = 32;
pub const MAX_PARAMETERS: usize = 16;
pub const MAX_FIELDS: usize = 16;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_STRING_BYTES: usize = 1024;
pub const MAX_TRACE_BYTES: usize = 65_536;
pub const MAX_OUTPUT_BYTES: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Integer(i64),
    Boolean(bool),
}
/// Ordered named scalar fields. Duplicate names are refused, never overwritten.
pub type Fields = Vec<(String, Value)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedCall {
    pub id: String,
    pub operation: String,
    pub authorized: bool,
    pub succeeded: bool,
    pub arguments: Fields,
    pub outputs: Fields,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    pub id: String,
    pub source_skill: String,
    pub parameters: Fields,
    pub calls: Vec<ArchivedCall>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binding {
    Parameter(String),
    Output { call: String, field: String },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guard {
    pub field: String,
    pub equals: Value,
}
/// Each step names the corresponding archived call. Every argument needs an
/// explicit grounded binding. Guards must cover every archived output exactly.
/// An instruction marks a judgment boundary: trial stops with an inert residual.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub call: String,
    pub operation: String,
    pub arguments: Vec<(String, Binding)>,
    pub guards: Vec<Guard>,
    pub instruction: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capsule {
    trace: Trace,
    steps: Vec<Step>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Bounds,
    Malformed,
    Duplicate,
    Evidence,
    Binding,
    Guard,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedOutcome {
    pub call: String,
    pub operation: String,
    pub succeeded: bool,
    pub outputs: Fields,
}
/// Data describing a trialed action, never an action dispatched to an adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrialCall {
    pub call: String,
    pub operation: String,
    pub arguments: Fields,
    pub outputs: Fields,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Completed,
    Residual {
        call: String,
        instruction: String,
    },
    Fallback {
        call: String,
        reason: FallbackReason,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackReason {
    MissingOutcome,
    Unsuccessful,
    Guard,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trial {
    pub trace: String,
    pub source_skill: String,
    /// Only fully guarded calls commit. A refused call contributes no output.
    pub calls: Vec<TrialCall>,
    pub stop: Stop,
}

fn add(total: &mut usize, n: usize, max: usize) -> Result<(), Error> {
    *total = total.checked_add(n).ok_or(Error::Bounds)?;
    if *total > max {
        return Err(Error::Bounds);
    }
    Ok(())
}
fn text(s: &str, max: usize) -> Result<usize, Error> {
    if s.len() > max {
        return Err(Error::Bounds);
    }
    if s.trim().is_empty() || s.chars().any(char::is_control) {
        return Err(Error::Malformed);
    }
    Ok(s.len())
}
fn id(s: &str) -> Result<usize, Error> {
    text(s, MAX_ID_BYTES)
}
fn value(v: &Value) -> Result<usize, Error> {
    match v {
        Value::Text(s) => {
            if s.len() > MAX_STRING_BYTES {
                return Err(Error::Bounds);
            }
            Ok(s.len() + 1)
        }
        Value::Integer(_) => Ok(9),
        Value::Boolean(_) => Ok(2),
    }
}
fn same_kind(a: &Value, b: &Value) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}
fn get<'a>(f: &'a Fields, k: &str) -> Option<&'a Value> {
    f.iter().find(|(n, _)| n == k).map(|(_, v)| v)
}
// Accounting includes fixed per-entry overhead, not allocator capacity or JSON
// bytes. Both trace/plan and output budgets use this documented logical size.
fn fields(f: &Fields, max: usize) -> Result<usize, Error> {
    if f.len() > max {
        return Err(Error::Bounds);
    }
    let mut n = 8;
    for (i, (k, v)) in f.iter().enumerate() {
        n += 16 + id(k)? + value(v)?;
        if f[..i].iter().any(|(p, _)| p == k) {
            return Err(Error::Duplicate);
        }
    }
    Ok(n)
}
fn resolve<'a>(b: &Binding, params: &'a Fields, calls: &'a [TrialCall]) -> Option<&'a Value> {
    match b {
        Binding::Parameter(p) => get(params, p),
        Binding::Output { call, field } => calls
            .iter()
            .find(|c| &c.call == call)
            .and_then(|c| get(&c.outputs, field)),
    }
}

impl Capsule {
    /// Compile explicit templates against a complete archive, atomically. No
    /// literals or inference from coincidentally equal values are accepted.
    pub fn compile(trace: &Trace, steps: &[Step]) -> Result<Self, Error> {
        if trace.calls.is_empty() || trace.parameters.is_empty() || steps.is_empty() {
            return Err(Error::Malformed);
        }
        if trace.calls.len() > MAX_CALLS || steps.len() > MAX_CALLS {
            return Err(Error::Bounds);
        }
        let mut bytes = id(&trace.id)? + id(&trace.source_skill)?;
        add(
            &mut bytes,
            fields(&trace.parameters, MAX_PARAMETERS)?,
            MAX_TRACE_BYTES,
        )?;
        // Complete shape/budget preflight before any allocation or clone.
        for (i, c) in trace.calls.iter().enumerate() {
            let n = 32
                + id(&c.id)?
                + id(&c.operation)?
                + fields(&c.arguments, MAX_FIELDS)?
                + fields(&c.outputs, MAX_FIELDS)?;
            add(&mut bytes, n, MAX_TRACE_BYTES)?;
            if trace.calls[..i].iter().any(|p| p.id == c.id) {
                return Err(Error::Duplicate);
            }
            if !c.authorized || !c.succeeded {
                return Err(Error::Evidence);
            }
        }
        for s in steps {
            let mut n = 32 + id(&s.call)? + id(&s.operation)?;
            if s.arguments.len() > MAX_FIELDS || s.guards.len() > MAX_FIELDS {
                return Err(Error::Bounds);
            }
            for (i, (k, b)) in s.arguments.iter().enumerate() {
                n += 16 + id(k)?;
                n += match b {
                    Binding::Parameter(p) => id(p)?,
                    Binding::Output { call, field } => id(call)? + id(field)?,
                };
                if s.arguments[..i].iter().any(|(p, _)| p == k) {
                    return Err(Error::Duplicate);
                }
            }
            for (i, g) in s.guards.iter().enumerate() {
                n += 16 + id(&g.field)? + value(&g.equals)?;
                if s.guards[..i].iter().any(|p| p.field == g.field) {
                    return Err(Error::Duplicate);
                }
            }
            if let Some(instruction) = &s.instruction {
                n += text(instruction, MAX_STRING_BYTES)?;
            }
            add(&mut bytes, n, MAX_TRACE_BYTES)?;
        }
        if steps.len() != trace.calls.len() {
            return Err(Error::Evidence);
        }
        for (i, (s, c)) in steps.iter().zip(&trace.calls).enumerate() {
            if s.call != c.id || s.operation != c.operation {
                return Err(Error::Evidence);
            }
            if s.arguments.len() != c.arguments.len() {
                return Err(Error::Binding);
            }
            for (k, b) in &s.arguments {
                let grounded = match b {
                    Binding::Parameter(p) => get(&trace.parameters, p),
                    Binding::Output { call, field } => trace.calls[..i]
                        .iter()
                        .find(|p| &p.id == call)
                        .and_then(|p| get(&p.outputs, field)),
                };
                if grounded.is_none() || grounded != get(&c.arguments, k) {
                    return Err(Error::Binding);
                }
            }
            if s.guards.len() != c.outputs.len()
                || s.guards
                    .iter()
                    .any(|g| get(&c.outputs, &g.field) != Some(&g.equals))
            {
                return Err(Error::Guard);
            }
        }
        if trace.parameters.iter().any(|(p, _)| {
            !steps.iter().any(|s| {
                s.arguments
                    .iter()
                    .any(|(_, b)| matches!(b, Binding::Parameter(k) if k == p))
            })
        }) {
            return Err(Error::Binding);
        }
        Ok(Self {
            trace: trace.clone(),
            steps: steps.to_vec(),
        })
    }

    pub fn trace_id(&self) -> &str {
        &self.trace.id
    }
    pub fn source_skill(&self) -> &str {
        &self.trace.source_skill
    }

    /// Pure replay with exact typed parameters and a caller-supplied recording
    /// prefix. Missing evidence returns fallback, never live execution. Supplied
    /// outcomes must be in call order, even beyond a residual/guard boundary;
    /// malformed tails refuse the entire trial before any result is allocated.
    pub fn trial(&self, parameters: &Fields, outcomes: &[RecordedOutcome]) -> Result<Trial, Error> {
        let mut input_bytes = fields(parameters, MAX_PARAMETERS)?;
        if parameters.len() != self.trace.parameters.len()
            || self
                .trace
                .parameters
                .iter()
                .any(|(k, v)| !get(parameters, k).is_some_and(|x| same_kind(v, x)))
        {
            return Err(Error::Binding);
        }
        if outcomes.len() > MAX_CALLS {
            return Err(Error::Bounds);
        }
        if outcomes.len() > self.steps.len() {
            return Err(Error::Evidence);
        }
        for (i, o) in outcomes.iter().enumerate() {
            let n = 32 + id(&o.call)? + id(&o.operation)? + fields(&o.outputs, MAX_FIELDS)?;
            add(&mut input_bytes, n, MAX_TRACE_BYTES)?;
            if o.call != self.steps[i].call || o.operation != self.steps[i].operation {
                return Err(Error::Evidence);
            }
        }
        // Precompute an upper bound on the complete returned record using only
        // borrowed values. This includes action expansion and residual/fallback
        // metadata and runs before Vec/String clones, even for stopped trials.
        let mut output_bytes = 64 + self.trace.id.len() + self.trace.source_skill.len();
        for (i, s) in self.steps.iter().enumerate() {
            let mut n = 64 + s.call.len() + s.operation.len();
            for (k, b) in &s.arguments {
                let v = match b {
                    Binding::Parameter(p) => get(parameters, p),
                    Binding::Output { call, field } => outcomes[..i.min(outcomes.len())]
                        .iter()
                        .find(|o| &o.call == call)
                        .and_then(|o| get(&o.outputs, field)),
                };
                if let Some(v) = v {
                    n += 16 + k.len() + value(v)?;
                }
            }
            if let Some(o) = outcomes.get(i) {
                n += fields(&o.outputs, MAX_FIELDS)?;
            }
            if let Some(t) = &s.instruction {
                n += t.len();
            }
            add(&mut output_bytes, n, MAX_OUTPUT_BYTES)?;
        }
        let mut result = Trial {
            trace: self.trace.id.clone(),
            source_skill: self.trace.source_skill.clone(),
            calls: Vec::new(),
            stop: Stop::Completed,
        };
        for (i, s) in self.steps.iter().enumerate() {
            if let Some(instruction) = &s.instruction {
                result.stop = Stop::Residual {
                    call: s.call.clone(),
                    instruction: instruction.clone(),
                };
                break;
            }
            let reason = match outcomes.get(i) {
                None => Some(FallbackReason::MissingOutcome),
                Some(o) if !o.succeeded => Some(FallbackReason::Unsuccessful),
                Some(o)
                    if o.outputs.len() != s.guards.len()
                        || s.guards
                            .iter()
                            .any(|g| get(&o.outputs, &g.field) != Some(&g.equals)) =>
                {
                    Some(FallbackReason::Guard)
                }
                Some(_) => None,
            };
            if let Some(reason) = reason {
                result.stop = Stop::Fallback {
                    call: s.call.clone(),
                    reason,
                };
                break;
            }
            let arguments = s
                .arguments
                .iter()
                .map(|(k, b)| {
                    resolve(b, parameters, &result.calls)
                        .map(|v| (k.clone(), v.clone()))
                        .ok_or(Error::Binding)
                })
                .collect::<Result<Fields, Error>>()?;
            result.calls.push(TrialCall {
                call: s.call.clone(),
                operation: s.operation.clone(),
                arguments,
                outputs: outcomes[i].outputs.clone(),
            });
        }
        Ok(result)
    }
}
