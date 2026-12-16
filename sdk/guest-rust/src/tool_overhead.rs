//! Bounded offline accounting of caller-supplied schema token counts.
//!
//! Opt in by passing recorded values; this API never reads host state, tokenizes,
//! defers tools, calls a provider, or measures actual savings. Stable tool IDs
//! identify schemas: change the ID when the schema/count changes. Tokenizer
//! identity and completeness are caller claims, not authenticated provenance.
//! Every request is validated, even outside the half-open logical window.
//! Incomplete history is refused as unknown, never reported as zero usage.
//! Refusal returns no partial report and cannot mutate the borrowed observation.
//!
//! ```
//! use coglet_guest_rust::tool_overhead::*;
//! let catalog = [Tool { tool_id: "search:v1", schema_tokens: 12 }];
//! let history = [Request {
//!     request_id: "r1", time: 10, catalog_complete: true,
//!     invocations_complete: true, tools: &catalog, invocations: &[],
//! }];
//! let report = ToolOverhead::report(
//!     "session:1", "caller-tokenizer:v1", &history,
//!     Window { start_inclusive: 10, end_exclusive: 20 },
//! ).unwrap();
//! assert_eq!(report.totals.unused_supplied_schema_tokens, 12);
//! assert_eq!(report.measured_provider_savings, None);
//! let unknown = [Request { invocations_complete: false, ..history[0] }];
//! assert_eq!(ToolOverhead::report("session:1", "caller-tokenizer:v1",
//!     &unknown, report.window), Err(Error::IncompleteObservation));
//! ```

use std::collections::{BTreeMap, BTreeSet};

/// Maximum requests across the entire supplied observation.
pub const MAX_REQUESTS: usize = 10_000;
/// Maximum exposed schemas per request.
pub const MAX_TOOLS: usize = 128;
/// Maximum invocation records per request, including repeated tool calls.
pub const MAX_INVOCATIONS: usize = 256;
/// Maximum distinct schema identities across the entire observation.
pub const MAX_IDENTITIES: usize = 10_000;
/// Maximum bytes per identity (ASCII alphanumeric or `_.:-`).
pub const MAX_ID_BYTES: usize = 128;
/// Maximum logical time, retaining the surface accounting contract's range.
pub const MAX_TIME: u64 = 9_007_199_254_740_991;
/// Maximum caller-supplied token count per schema exposure.
pub const MAX_TOKENS: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub start_inclusive: u64,
    pub end_exclusive: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool<'a> {
    /// Stable schema identity; a different count requires a different identity.
    pub tool_id: &'a str,
    pub schema_tokens: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invocation<'a> {
    /// Unique across all requests, including those outside the window.
    pub invocation_id: &'a str,
    pub tool_id: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    pub request_id: &'a str,
    pub time: u64,
    /// Caller asserts that every exposed schema is supplied.
    pub catalog_complete: bool,
    /// Caller asserts that every invocation is supplied.
    pub invocations_complete: bool,
    pub tools: &'a [Tool<'a>],
    pub invocations: &'a [Invocation<'a>],
}

/// Sums over selected request/catalog entries, not distinct tools. A later use
/// never cancels an earlier unused exposure. Repeated calls count separately;
/// `requests_with_invocation` counts request/tool pairs with at least one call.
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
    fn add(self, rhs: Self) -> Result<Self, Error> {
        fn sum(a: u64, b: u64) -> Result<u64, Error> {
            a.checked_add(b).ok_or(Error::Overflow)
        }
        Ok(Self {
            exposures: sum(self.exposures, rhs.exposures)?,
            invocations: sum(self.invocations, rhs.invocations)?,
            requests_with_invocation: sum(
                self.requests_with_invocation,
                rhs.requests_with_invocation,
            )?,
            unused_exposures: sum(self.unused_exposures, rhs.unused_exposures)?,
            supplied_schema_tokens: sum(self.supplied_schema_tokens, rhs.supplied_schema_tokens)?,
            unused_supplied_schema_tokens: sum(
                self.unused_supplied_schema_tokens,
                rhs.unused_supplied_schema_tokens,
            )?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRow {
    pub tool_id: String,
    pub schema_tokens: u64,
    pub counts: Totals,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub scope_id: String,
    pub token_count_basis: String,
    pub window: Window,
    pub validated_requests: usize,
    pub selected_requests: usize,
    pub accounting_basis: &'static str,
    /// Always `None`: unused supplied counts are not measured provider savings.
    pub measured_provider_savings: Option<u64>,
    /// Sorted by exact ASCII tool ID; includes only selected exposures.
    pub tools: Vec<ToolRow>,
    pub totals: Totals,
}

/// Whole-operation refusals, without input fragments or partial accounting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidIdentity,
    InvalidWindow,
    EmptyObservation,
    LimitExceeded,
    DuplicateRequest,
    DuplicateTool,
    DuplicateInvocation,
    /// Either completeness claim was false: usage remains unknown.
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

fn check_identity(id: &str) -> Result<(), Error> {
    if id.is_empty()
        || id.len() > MAX_ID_BYTES
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b':' | b'-'))
    {
        Err(Error::InvalidIdentity)
    } else {
        Ok(())
    }
}

/// Stateless opt-in value API. Fixed limits bound all temporary collections;
/// no ledger, hidden history, host imports, I/O, or ambient clock is consulted.
pub struct ToolOverhead;

impl ToolOverhead {
    pub fn report(
        scope_id: &str,
        token_count_basis: &str,
        requests: &[Request<'_>],
        window: Window,
    ) -> Result<Report, Error> {
        check_identity(scope_id)?;
        check_identity(token_count_basis)?;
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
        let mut schemas = BTreeMap::new();
        let mut selected = BTreeMap::<&str, ToolRow>::new();
        let mut previous_time = 0;
        let mut selected_requests = 0;
        for request in requests {
            check_identity(request.request_id)?;
            if !request_ids.insert(request.request_id) {
                return Err(Error::DuplicateRequest);
            }
            if request.time > MAX_TIME {
                return Err(Error::LimitExceeded);
            }
            if request.time < previous_time {
                return Err(Error::RegressedTime);
            }
            previous_time = request.time;
            if !request.catalog_complete || !request.invocations_complete {
                return Err(Error::IncompleteObservation);
            }
            if request.tools.len() > MAX_TOOLS || request.invocations.len() > MAX_INVOCATIONS {
                return Err(Error::LimitExceeded);
            }
            let mut catalog = BTreeMap::new();
            for tool in request.tools {
                check_identity(tool.tool_id)?;
                if tool.schema_tokens > MAX_TOKENS {
                    return Err(Error::LimitExceeded);
                }
                if catalog.insert(tool.tool_id, tool.schema_tokens).is_some() {
                    return Err(Error::DuplicateTool);
                }
                if let Some(old) = schemas.insert(tool.tool_id, tool.schema_tokens)
                    && old != tool.schema_tokens
                {
                    return Err(Error::InconsistentTokenCount);
                }
                if schemas.len() > MAX_IDENTITIES {
                    return Err(Error::LimitExceeded);
                }
            }
            let mut calls = BTreeMap::<&str, u64>::new();
            for invocation in request.invocations {
                check_identity(invocation.invocation_id)?;
                check_identity(invocation.tool_id)?;
                if !invocation_ids.insert(invocation.invocation_id) {
                    return Err(Error::DuplicateInvocation);
                }
                if !catalog.contains_key(invocation.tool_id) {
                    return Err(Error::MissingCatalogTool);
                }
                let count = calls.entry(invocation.tool_id).or_default();
                *count = count.checked_add(1).ok_or(Error::Overflow)?;
            }
            // Window selection must follow every validation above.
            if request.time < window.start_inclusive || request.time >= window.end_exclusive {
                continue;
            }
            selected_requests += 1;
            for (id, tokens) in catalog {
                let count = calls.get(id).copied().unwrap_or_default();
                let delta = Totals {
                    exposures: 1,
                    invocations: count,
                    requests_with_invocation: u64::from(count > 0),
                    unused_exposures: u64::from(count == 0),
                    supplied_schema_tokens: tokens,
                    unused_supplied_schema_tokens: if count == 0 { tokens } else { 0 },
                };
                let row = selected.entry(id).or_insert_with(|| ToolRow {
                    tool_id: id.to_owned(),
                    schema_tokens: tokens,
                    counts: Totals::default(),
                });
                row.counts = row.counts.add(delta)?;
            }
        }
        let mut totals = Totals::default();
        for row in selected.values() {
            totals = totals.add(row.counts)?;
        }
        Ok(Report {
            scope_id: scope_id.to_owned(),
            token_count_basis: token_count_basis.to_owned(),
            window,
            validated_requests: requests.len(),
            selected_requests,
            accounting_basis: "caller_supplied_schema_token_counts",
            measured_provider_savings: None,
            tools: selected.into_values().collect(),
            totals,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_refuses_every_accumulator_overflow() {
        // Public finite bounds prevent these totals from being constructed by a
        // valid observation. Still exercise the checked-arithmetic defense.
        for index in 0..6 {
            let mut high = Totals::default();
            let mut one = Totals::default();
            let high_fields = [
                &mut high.exposures,
                &mut high.invocations,
                &mut high.requests_with_invocation,
                &mut high.unused_exposures,
                &mut high.supplied_schema_tokens,
                &mut high.unused_supplied_schema_tokens,
            ];
            let one_fields = [
                &mut one.exposures,
                &mut one.invocations,
                &mut one.requests_with_invocation,
                &mut one.unused_exposures,
                &mut one.supplied_schema_tokens,
                &mut one.unused_supplied_schema_tokens,
            ];
            *high_fields.into_iter().nth(index).unwrap() = u64::MAX;
            *one_fields.into_iter().nth(index).unwrap() = 1;
            assert_eq!(high.add(one), Err(Error::Overflow));
        }
    }
}
