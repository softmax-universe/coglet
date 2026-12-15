//! Opt-in offline planning assembly. No discovery, execution or authority is performed.
//!
//! Stable fields and a fixed projection form `system`; per-step data forms `user`.
//! Keep the projection fixed to keep the prefix fixed. A changed catalog/history or
//! explicit expansion can legitimately change it. Deferred tools must be expanded
//! by the caller against the original catalog before use; ordinary freshness,
//! legality, grants, schema and effect checks still apply. Caller pins and fields
//! are assertions, not authenticated authority. No provider/cache benefit is claimed.

use crate::catalog::tool_deferral::{Pin, Projection};
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

/// Exactly the gateway's existing two-string input, not a new wire contract.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlanningRequest {
    pub system: String,
    pub user: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Stable<'a> {
    pub identity: &'a str,
    pub instructions: &'a str,
    /// Caller-owned fixed reply schema, a JSON object.
    pub reply_schema_json: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
pub struct Volatile<'a> {
    pub observations: &'a str,
    pub events: &'a str,
    pub goals: &'a str,
    pub program: &'a str,
}

/// Positive caller budgets may only tighten finite implementation ceilings.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub catalog_entries: usize,
    pub input_bytes: usize,
    pub schema_bytes: usize,
    pub json_depth: usize,
    /// Combined UTF-8 bytes of the two strings (including JSON escaping within them).
    pub output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            catalog_entries: 1024,
            input_bytes: 8 * 1024 * 1024,
            schema_bytes: 1024 * 1024,
            json_depth: 64,
            output_bytes: 16 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidLimits,
    LimitExceeded,
    InvalidIdentity,
    DuplicateId,
    DuplicateName,
    InvalidSchema,
}

fn add(total: &mut usize, amount: usize, cap: usize) -> Result<(), Error> {
    *total = total.checked_add(amount).ok_or(Error::LimitExceeded)?;
    if *total > cap {
        return Err(Error::LimitExceeded);
    }
    Ok(())
}

fn identity(s: &str) -> Result<(), Error> {
    if s.is_empty() || s.chars().any(char::is_control) {
        return Err(Error::InvalidIdentity);
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(untagged)]
enum Canonical {
    Object(BTreeMap<String, Canonical>),
    Array(Vec<Canonical>),
    String(String),
    Scalar(Box<RawValue>),
}

// Parse containers explicitly, so serde's private arbitrary-precision marker is
// never confused with a literal schema object. Numbers retain exact JSON text.
fn canonical(raw: &RawValue) -> Result<Canonical, Error> {
    let text = raw.get();
    match text.as_bytes()[0] {
        b'{' => {
            let map: BTreeMap<String, Box<RawValue>> =
                serde_json::from_str(text).map_err(|_| Error::InvalidSchema)?;
            Ok(Canonical::Object(
                map.into_iter()
                    .map(|(k, v)| Ok((k, canonical(&v)?)))
                    .collect::<Result<_, Error>>()?,
            ))
        }
        b'[' => {
            let array: Vec<Box<RawValue>> =
                serde_json::from_str(text).map_err(|_| Error::InvalidSchema)?;
            Ok(Canonical::Array(
                array
                    .iter()
                    .map(|v| canonical(v))
                    .collect::<Result<_, _>>()?,
            ))
        }
        b'"' => Ok(Canonical::String(
            serde_json::from_str(text).map_err(|_| Error::InvalidSchema)?,
        )),
        _ => Ok(Canonical::Scalar(raw.to_owned())),
    }
}

// Scan bytes before parsing/allocating a JSON tree. Strings cannot affect depth.
fn schema(bytes: &[u8], limits: Limits) -> Result<Canonical, Error> {
    if bytes.len() > limits.schema_bytes {
        return Err(Error::LimitExceeded);
    }
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for &b in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                quoted = false;
            }
        } else {
            match b {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > limits.json_depth {
                        return Err(Error::LimitExceeded);
                    }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    let raw: Box<RawValue> = serde_json::from_slice(bytes).map_err(|_| Error::InvalidSchema)?;
    if !raw.get().starts_with('{') {
        return Err(Error::InvalidSchema);
    }
    canonical(&raw)
}

#[derive(Serialize)]
struct Tool<'a> {
    id: &'a str,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    schema: Option<Canonical>,
}

#[derive(Serialize)]
struct System<'a> {
    identity: &'a str,
    instructions: &'a str,
    reply_schema: Canonical,
    catalog: Catalog<'a>,
}

#[derive(Serialize)]
struct Catalog<'a> {
    pin: Pin<'a>,
    tools: Vec<Tool<'a>>,
}

#[derive(Serialize)]
struct User<'a> {
    observations: &'a str,
    events: &'a str,
    goals: &'a str,
    program: &'a str,
}

struct Counter {
    bytes: usize,
    cap: usize,
}
impl Write for Counter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(buf.len())
            .ok_or_else(|| io::Error::other("limit"))?;
        if self.bytes > self.cap {
            return Err(io::Error::other("limit"));
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn render(value: &impl Serialize, size: usize) -> String {
    let mut bytes = Vec::with_capacity(size);
    serde_json::to_writer(&mut bytes, value).expect("validated JSON serialization");
    String::from_utf8(bytes).expect("JSON is UTF-8")
}

/// Assemble atomically from projection entries, never trusting public cached
/// `encoded` bytes or accounting fields. Nothing mutates the supplied projection
/// or catalog. Unknown/incomplete history is handled by `tool_deferral::project`
/// (which retains all schemas); this function does not reinterpret history.
///
/// Fields use fixed order; tools sort by exact UTF-8 ID; schema object keys sort
/// lexically. Strings retain exact Unicode scalars (no normalization/case fold).
/// JSON schema whitespace is canonicalized locally, not changed in the catalog.
/// All input byte/count budgets are checked before tree allocations; JSON depth
/// before parsing; both output sizes before either output string is allocated.
pub fn assemble(
    projection: &Projection<'_>,
    stable: Stable<'_>,
    volatile: Volatile<'_>,
    limits: Limits,
) -> Result<PlanningRequest, Error> {
    let max = Limits::default();
    for (n, cap) in [
        (limits.catalog_entries, max.catalog_entries),
        (limits.input_bytes, max.input_bytes),
        (limits.schema_bytes, max.schema_bytes),
        (limits.json_depth, max.json_depth),
        (limits.output_bytes, max.output_bytes),
    ] {
        if n == 0 || n > cap {
            return Err(Error::InvalidLimits);
        }
    }
    if projection.entries.len() > limits.catalog_entries {
        return Err(Error::LimitExceeded);
    }
    let mut input = 0;
    for s in [
        stable.identity,
        stable.instructions,
        projection.pin.catalog_id,
        projection.pin.revision,
        volatile.observations,
        volatile.events,
        volatile.goals,
        volatile.program,
    ] {
        add(&mut input, s.len(), limits.input_bytes)?;
    }
    add(
        &mut input,
        stable.reply_schema_json.len(),
        limits.input_bytes,
    )?;
    if stable.reply_schema_json.len() > limits.schema_bytes {
        return Err(Error::LimitExceeded);
    }
    for e in &projection.entries {
        add(&mut input, e.id.len(), limits.input_bytes)?;
        add(&mut input, e.name.len(), limits.input_bytes)?;
        if let Some(s) = e.schema_json {
            if s.len() > limits.schema_bytes {
                return Err(Error::LimitExceeded);
            }
            add(&mut input, s.len(), limits.input_bytes)?;
        }
    }
    identity(stable.identity)?;
    identity(projection.pin.catalog_id)?;
    identity(projection.pin.revision)?;
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut tools = Vec::with_capacity(projection.entries.len());
    for e in &projection.entries {
        identity(e.id)?;
        identity(e.name)?;
        if !ids.insert(e.id) {
            return Err(Error::DuplicateId);
        }
        if !names.insert(e.name) {
            return Err(Error::DuplicateName);
        }
        tools.push(Tool {
            id: e.id,
            name: e.name,
            schema: e.schema_json.map(|s| schema(s, limits)).transpose()?,
        });
    }
    tools.sort_by(|a, b| a.id.cmp(b.id));
    let system = System {
        identity: stable.identity,
        instructions: stable.instructions,
        reply_schema: schema(stable.reply_schema_json, limits)?,
        catalog: Catalog {
            pin: projection.pin,
            tools,
        },
    };
    let user = User {
        observations: volatile.observations,
        events: volatile.events,
        goals: volatile.goals,
        program: volatile.program,
    };
    let mut count = Counter {
        bytes: 0,
        cap: limits.output_bytes,
    };
    serde_json::to_writer(&mut count, &system).map_err(|_| Error::LimitExceeded)?;
    let system_size = count.bytes;
    serde_json::to_writer(&mut count, &user).map_err(|_| Error::LimitExceeded)?;
    Ok(PlanningRequest {
        system: render(&system, system_size),
        user: render(&user, count.bytes - system_size),
    })
}
