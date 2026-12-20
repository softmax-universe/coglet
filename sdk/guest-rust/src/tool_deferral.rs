//! Bounded, opt-in tool catalog presentation for deterministic Wasm guests.
//!
//! This is a value-only helper: no Host, clock, provider, grant edits, schema
//! loading or runtime integration. Catalog revisions, schema bytes and history
//! completeness are caller assertions, not authenticated authority. Callers must
//! independently validate schemas and ordinary execution/disclosure permission.
//!
//! Policy: full schemas are mandatory for required or explicitly pinned tools,
//! tools invoked in the inclusive history window, and *all* tools when history
//! is absent/incomplete. Only proven-unused optional tools become names-only
//! entries. Spare budget never promotes them. No greedy eviction or truncation:
//! if mandatory entries plus all names cannot fit, the whole projection fails.
//! Output is sorted lexicographically by tool identity (UTF-8 byte order), so
//! ties and catalog/pin input order cannot affect presentation.
//!
//! Budget units are exact payload bytes: catalog identity + revision once, each
//! tool identity once, and each emitted schema once. They exclude any caller's
//! serialization envelope, escaping, separators or tokens. No token savings or
//! provider-cache claims are made. Schema bytes are opaque and copied nowhere;
//! a full entry borrows the exact caller-supplied bytes.

use std::collections::{BTreeMap, BTreeSet};

/// Exact identity of one caller-owned catalog snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Revision<'a> {
    pub catalog: &'a str,
    pub revision: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool<'a> {
    /// Unique canonical tool name/identity, not a display label.
    pub id: &'a str,
    /// Nonempty, already validated schema in the caller's chosen encoding.
    pub schema: &'a [u8],
    pub required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Catalog<'a> {
    pub revision: Revision<'a>,
    pub tools: &'a [Tool<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invocation<'a> {
    /// Unique event identity. Repeated invocations of a tool are allowed.
    pub id: &'a str,
    pub tool: &'a str,
    pub logical_time: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct History<'a> {
    pub revision: Revision<'a>,
    pub start: u64,
    /// Must equal the caller's current logical time.
    pub end: u64,
    pub complete: bool,
    /// Nondecreasing timestamps, inside the inclusive [start, end] window.
    pub invocations: &'a [Invocation<'a>],
}

/// Caller-selected bounds, capped by finite implementation ceilings (defaults).
/// Zero count/byte budgets are valid; nonempty inputs may then fail to fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub tools: usize,
    pub invocations: usize,
    pub pins: usize,
    pub input_bytes: usize,
    pub schema_bytes: usize,
    pub output_bytes: usize,
    pub window_ticks: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            tools: 1024,
            invocations: 16384,
            pins: 1024,
            input_bytes: 8 * 1024 * 1024,
            schema_bytes: 1024 * 1024,
            output_bytes: 8 * 1024 * 1024,
            window_ticks: 1_000_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidLimits,
    LimitExceeded,
    InvalidIdentity,
    EmptySchema,
    RevisionMismatch,
    DuplicateTool,
    DuplicateInvocation,
    DuplicatePin,
    UnknownTool,
    InvalidTime,
    Overflow,
    MandatoryEntriesDoNotFit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    pub id: &'a str,
    /// None is a names-only deferred entry, not authority or a schema locator.
    pub schema: Option<&'a [u8]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Projection<'a> {
    pub revision: Revision<'a>,
    pub entries: Vec<Entry<'a>>,
    pub full_payload_bytes: usize,
    pub projected_payload_bytes: usize,
    pub omitted_schema_bytes: usize,
}

fn charge(total: &mut usize, amount: usize, cap: usize) -> Result<(), Error> {
    let next = total.checked_add(amount).ok_or(Error::Overflow)?;
    if next > cap {
        return Err(Error::LimitExceeded);
    }
    *total = next;
    Ok(())
}

fn identity(s: &str, bytes: &mut usize, cap: usize) -> Result<(), Error> {
    // Charge before scanning, and bound each identity independently.
    charge(bytes, s.len(), cap)?;
    if s.is_empty() || s.len() > 256 || s.chars().any(char::is_control) {
        return Err(Error::InvalidIdentity);
    }
    Ok(())
}

fn revision(r: Revision<'_>, bytes: &mut usize, cap: usize) -> Result<(), Error> {
    identity(r.catalog, bytes, cap)?;
    identity(r.revision, bytes, cap)
}

impl Limits {
    fn validate(self) -> Result<(), Error> {
        let max = Self::default();
        if self.tools > max.tools
            || self.invocations > max.invocations
            || self.pins > max.pins
            || self.input_bytes > max.input_bytes
            || self.schema_bytes > max.schema_bytes
            || self.output_bytes > max.output_bytes
            || self.window_ticks > max.window_ticks
        {
            return Err(Error::InvalidLimits);
        }
        Ok(())
    }
}

/// Validate every supplied value, then return one immutable projection or an
/// error. No partial output escapes on refusal. `expected` fences stale catalog
/// selection; every supplied history must match that exact revision even when
/// incomplete. `previous_time` is optional caller-owned rollback detection, not
/// a clock sampled or persisted by this function. Equal times are replay-safe.
///
/// Input bytes count all string/schema occurrences, including repeated revision
/// values, pin names and event identities. Empty catalogs are supported, but
/// still require a valid catalog revision and matching supplied history.
pub fn project<'a>(
    catalog: Catalog<'a>,
    expected: Revision<'_>,
    history: Option<History<'_>>,
    pins: &[&str],
    now: u64,
    previous_time: Option<u64>,
    limits: Limits,
) -> Result<Projection<'a>, Error> {
    limits.validate()?;
    if catalog.tools.len() > limits.tools || pins.len() > limits.pins {
        return Err(Error::LimitExceeded);
    }
    if previous_time.is_some_and(|previous| previous > now) {
        return Err(Error::InvalidTime);
    }
    let mut input_bytes = 0;
    revision(catalog.revision, &mut input_bytes, limits.input_bytes)?;
    revision(expected, &mut input_bytes, limits.input_bytes)?;
    if catalog.revision != expected {
        return Err(Error::RevisionMismatch);
    }
    let mut tools = BTreeMap::new();
    let mut full_bytes = catalog.revision.catalog.len();
    charge(&mut full_bytes, catalog.revision.revision.len(), usize::MAX)?;
    for tool in catalog.tools {
        identity(tool.id, &mut input_bytes, limits.input_bytes)?;
        if tool.schema.is_empty() {
            return Err(Error::EmptySchema);
        }
        if tool.schema.len() > limits.schema_bytes {
            return Err(Error::LimitExceeded);
        }
        charge(&mut input_bytes, tool.schema.len(), limits.input_bytes)?;
        charge(&mut full_bytes, tool.id.len(), usize::MAX)?;
        charge(&mut full_bytes, tool.schema.len(), usize::MAX)?;
        if tools.insert(tool.id, tool).is_some() {
            return Err(Error::DuplicateTool);
        }
    }
    let mut mandatory = BTreeSet::new();
    for pin in pins {
        identity(pin, &mut input_bytes, limits.input_bytes)?;
        if !tools.contains_key(pin) {
            return Err(Error::UnknownTool);
        }
        if !mandatory.insert(*pin) {
            return Err(Error::DuplicatePin);
        }
    }
    let mut complete = false;
    if let Some(h) = history {
        if h.invocations.len() > limits.invocations {
            return Err(Error::LimitExceeded);
        }
        revision(h.revision, &mut input_bytes, limits.input_bytes)?;
        if h.revision != catalog.revision {
            return Err(Error::RevisionMismatch);
        }
        let duration = h.end.checked_sub(h.start).ok_or(Error::InvalidTime)?;
        if h.end != now || duration > limits.window_ticks {
            return Err(Error::InvalidTime);
        }
        let mut seen = BTreeSet::new();
        let mut last = h.start;
        for event in h.invocations {
            identity(event.id, &mut input_bytes, limits.input_bytes)?;
            identity(event.tool, &mut input_bytes, limits.input_bytes)?;
            if !seen.insert(event.id) {
                return Err(Error::DuplicateInvocation);
            }
            if !tools.contains_key(event.tool) {
                return Err(Error::UnknownTool);
            }
            if event.logical_time < last || event.logical_time > h.end {
                return Err(Error::InvalidTime);
            }
            last = event.logical_time;
            mandatory.insert(event.tool);
        }
        complete = h.complete;
    }
    let mut projected_bytes = catalog.revision.catalog.len();
    charge(
        &mut projected_bytes,
        catalog.revision.revision.len(),
        usize::MAX,
    )?;
    let mut entries = Vec::with_capacity(tools.len());
    for tool in tools.into_values() {
        let full = !complete || tool.required || mandatory.contains(tool.id);
        charge(&mut projected_bytes, tool.id.len(), usize::MAX)?;
        if full {
            charge(&mut projected_bytes, tool.schema.len(), usize::MAX)?;
        }
        entries.push(Entry {
            id: tool.id,
            schema: full.then_some(tool.schema),
        });
    }
    if projected_bytes > limits.output_bytes {
        return Err(Error::MandatoryEntriesDoNotFit);
    }
    Ok(Projection {
        revision: catalog.revision,
        entries,
        full_payload_bytes: full_bytes,
        projected_payload_bytes: projected_bytes,
        omitted_schema_bytes: full_bytes
            .checked_sub(projected_bytes)
            .ok_or(Error::Overflow)?,
    })
}
