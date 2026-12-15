//! Bounded, offline accounting of caller-supplied schema token counts.
//!
//! This does not tokenize schemas, defer tools, measure provider savings, or
//! authenticate the caller's completeness claims. All requests are validated,
//! including those outside the selected logical-time window. Input is borrowed;
//! a refusal returns no partial report and changes no caller-owned data.
//!
//! ```
//! use coglet_surface_rust::tool_overhead::*;
//! let tools = [Tool { tool_id: "search:v1", schema_tokens: 12 }];
//! let requests = [Request {
//!     request_id: "r1", time: 10, catalog_complete: true,
//!     invocations_complete: true, tools: &tools, invocations: &[],
//! }];
//! let report = ToolOverhead::report(
//!     "session:1", "caller-tokenizer:v1", &requests,
//!     Window { start_inclusive: 10, end_exclusive: 20 },
//! ).unwrap();
//! assert_eq!(report.totals.unused_supplied_schema_tokens, 12);
//! assert_eq!(report.measured_provider_savings, None);
//! ```

use std::collections::{BTreeMap, BTreeSet};

/// Maximum requests in the complete observation, not just the window.
pub const MAX_REQUESTS: usize = 10_000;
/// Maximum catalog entries per request.
pub const MAX_TOOLS: usize = 128;
/// Maximum invocation records per request (repeated calls count separately).
pub const MAX_INVOCATIONS: usize = 256;
/// Maximum distinct tool identities across the complete observation.
pub const MAX_IDENTITIES: usize = 10_000;
/// Maximum bytes per identity; ASCII letters, digits and `_.:-` only.
pub const MAX_ID_BYTES: usize = 128;
/// Maximum logical time, matching the offline reference's exact integer range.
pub const MAX_TIME: u64 = 9_007_199_254_740_991;
/// Maximum caller-supplied schema token count for a single tool.
pub const MAX_TOKENS: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub start_inclusive: u64,
    pub end_exclusive: u64,
}

/// Stable schema identity: change the identity if its supplied count changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool<'a> {
    pub tool_id: &'a str,
    pub schema_tokens: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invocation<'a> {
    /// Unique across the entire supplied observation, not just one request.
    pub invocation_id: &'a str,
    pub tool_id: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    pub request_id: &'a str,
    pub time: u64,
    /// Caller asserts that `tools` is the full catalog exposed on this request.
    pub catalog_complete: bool,
    /// Caller asserts that all invocations for this request have been observed.
    pub invocations_complete: bool,
    pub tools: &'a [Tool<'a>],
    pub invocations: &'a [Invocation<'a>],
}

/// Counts summed over catalog entries in selected requests, not unique tools.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub exposures: u64,
    pub invocations: u64,
    pub requests_with_invocation: u64,
    pub unused_exposures: u64,
    pub supplied_schema_tokens: u64,
    pub unused_supplied_schema_tokens: u64,
}

impl Totals {
    fn checked_add(self, other: Self) -> Result<Self, Error> {
        Ok(Self {
            exposures: self
                .exposures
                .checked_add(other.exposures)
                .ok_or(Error::Overflow)?,
            invocations: self
                .invocations
                .checked_add(other.invocations)
                .ok_or(Error::Overflow)?,
            requests_with_invocation: self
                .requests_with_invocation
                .checked_add(other.requests_with_invocation)
                .ok_or(Error::Overflow)?,
            unused_exposures: self
                .unused_exposures
                .checked_add(other.unused_exposures)
                .ok_or(Error::Overflow)?,
            supplied_schema_tokens: self
                .supplied_schema_tokens
                .checked_add(other.supplied_schema_tokens)
                .ok_or(Error::Overflow)?,
            unused_supplied_schema_tokens: self
                .unused_supplied_schema_tokens
                .checked_add(other.unused_supplied_schema_tokens)
                .ok_or(Error::Overflow)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRow {
    pub tool_id: String,
    pub schema_tokens: u64,
    pub counts: Totals,
}

/// Caller-supplied accounting only; no digest or provider-measurement provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub scope_id: String,
    pub token_count_basis: String,
    pub window: Window,
    pub validated_requests: usize,
    pub selected_requests: usize,
    pub accounting_basis: &'static str,
    /// Always `None`: supplied schema counts cannot establish actual savings.
    pub measured_provider_savings: Option<u64>,
    /// Sorted by exact ASCII tool identity.
    pub tools: Vec<ToolRow>,
    pub totals: Totals,
}

/// Refusals contain no input fragments. No report escapes on any error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidIdentity,
    InvalidWindow,
    EmptyObservation,
    LimitExceeded,
    DuplicateRequest,
    DuplicateTool,
    DuplicateInvocation,
    IncompleteObservation,
    InconsistentTokenCount,
    RegressedTime,
    MissingCatalogTool,
    Overflow,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "tool overhead accounting refused: {self:?}")
    }
}
impl std::error::Error for Error {}

fn identity(value: &str) -> Result<(), Error> {
    if value.is_empty()
        || value.len() > MAX_ID_BYTES
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
    {
        return Err(Error::InvalidIdentity);
    }
    Ok(())
}

/// Stateless entry point. Fixed limits bound temporary state and output size;
/// there is no I/O, hidden history, persistent ledger, or provider call.
pub struct ToolOverhead;

impl ToolOverhead {
    pub fn report(
        scope_id: &str,
        token_count_basis: &str,
        requests: &[Request<'_>],
        window: Window,
    ) -> Result<Report, Error> {
        identity(scope_id)?;
        identity(token_count_basis)?;
        if window.start_inclusive >= window.end_exclusive || window.end_exclusive > MAX_TIME {
            return Err(Error::InvalidWindow);
        }
        if requests.is_empty() {
            return Err(Error::EmptyObservation);
        }
        if requests.len() > MAX_REQUESTS {
            return Err(Error::LimitExceeded);
        }
        let mut request_ids = BTreeSet::new();
        let mut invocation_ids = BTreeSet::new();
        let mut schema_counts = BTreeMap::new();
        let mut rows: BTreeMap<&str, ToolRow> = BTreeMap::new();
        let mut last_time = 0;
        let mut selected_requests = 0;
        for request in requests {
            identity(request.request_id)?;
            if !request_ids.insert(request.request_id) {
                return Err(Error::DuplicateRequest);
            }
            if request.time > MAX_TIME {
                return Err(Error::LimitExceeded);
            }
            if request.time < last_time {
                return Err(Error::RegressedTime);
            }
            last_time = request.time;
            if !request.catalog_complete || !request.invocations_complete {
                return Err(Error::IncompleteObservation);
            }
            if request.tools.len() > MAX_TOOLS || request.invocations.len() > MAX_INVOCATIONS {
                return Err(Error::LimitExceeded);
            }
            let mut catalog = BTreeMap::new();
            let mut used: BTreeMap<&str, u64> = BTreeMap::new();
            for tool in request.tools {
                identity(tool.tool_id)?;
                if tool.schema_tokens > MAX_TOKENS {
                    return Err(Error::LimitExceeded);
                }
                if catalog.insert(tool.tool_id, tool.schema_tokens).is_some() {
                    return Err(Error::DuplicateTool);
                }
                if let Some(previous) = schema_counts.insert(tool.tool_id, tool.schema_tokens) {
                    if previous != tool.schema_tokens {
                        return Err(Error::InconsistentTokenCount);
                    }
                }
                if schema_counts.len() > MAX_IDENTITIES {
                    return Err(Error::LimitExceeded);
                }
            }
            for invocation in request.invocations {
                identity(invocation.invocation_id)?;
                identity(invocation.tool_id)?;
                if !invocation_ids.insert(invocation.invocation_id) {
                    return Err(Error::DuplicateInvocation);
                }
                if !catalog.contains_key(invocation.tool_id) {
                    return Err(Error::MissingCatalogTool);
                }
                let count = used.entry(invocation.tool_id).or_default();
                *count = count.checked_add(1).ok_or(Error::Overflow)?;
            }
            if request.time < window.start_inclusive || request.time >= window.end_exclusive {
                continue;
            }
            selected_requests += 1;
            for (tool_id, tokens) in catalog {
                let calls = used.get(tool_id).copied().unwrap_or(0);
                let delta = Totals {
                    exposures: 1,
                    invocations: calls,
                    requests_with_invocation: u64::from(calls != 0),
                    unused_exposures: u64::from(calls == 0),
                    supplied_schema_tokens: tokens,
                    unused_supplied_schema_tokens: if calls == 0 { tokens } else { 0 },
                };
                let row = rows.entry(tool_id).or_insert_with(|| ToolRow {
                    tool_id: tool_id.to_owned(),
                    schema_tokens: tokens,
                    counts: Totals::default(),
                });
                row.counts = row.counts.checked_add(delta)?;
            }
        }
        let mut totals = Totals::default();
        for row in rows.values() {
            totals = totals.checked_add(row.counts)?;
        }
        Ok(Report {
            scope_id: scope_id.to_owned(),
            token_count_basis: token_count_basis.to_owned(),
            window,
            validated_requests: requests.len(),
            selected_requests,
            accounting_basis: "caller_supplied_schema_token_counts",
            measured_provider_savings: None,
            tools: rows.into_values().collect(),
            totals,
        })
    }
}
