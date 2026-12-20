//! Opt-in, caller-owned prompt projection of an already granted catalog.
//!
//! This module does not discover tools, grant execution authority, call providers,
//! or change the SDK's pinned catalog/transport validation. Identity and history
//! completeness are caller assertions, not authenticated authority. Only a complete
//! inclusive logical-time window permits unused eligible schemas to be deferred.
//! Schema JSON is validated but never reserialized: expansion preserves its bytes.

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Pin<'a> {
    pub catalog_id: &'a str,
    pub revision: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool<'a> {
    pub id: &'a str,
    pub name: &'a str,
    /// Exact pinned UTF-8 JSON object, including its original whitespace.
    pub schema_json: &'a [u8],
    pub eligible_for_deferral: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct GrantedCatalog<'a> {
    pub pin: Pin<'a>,
    pub tools: &'a [Tool<'a>],
}

#[derive(Clone, Copy, Debug)]
pub struct Invocation<'a> {
    /// Unique invocation identity; repeated invocations of one tool are allowed.
    pub invocation_id: &'a str,
    pub tool_id: &'a str,
    pub logical_time: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct History<'a> {
    pub pin: Pin<'a>,
    pub window_start: u64,
    pub window_end: u64,
    pub complete: bool,
    /// Ordered nondecreasing by logical time, within the inclusive window.
    pub invocations: &'a [Invocation<'a>],
}

/// Caller limits are always capped by these finite implementation ceilings.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub catalog_entries: usize,
    pub invocations: usize,
    pub requested_ids: usize,
    pub input_bytes: usize,
    pub schema_bytes: usize,
    pub output_bytes: usize,
    pub window_ticks: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            catalog_entries: 1024,
            invocations: 16384,
            requested_ids: 1024,
            input_bytes: 8 * 1024 * 1024,
            schema_bytes: 1024 * 1024,
            output_bytes: 16 * 1024 * 1024,
            window_ticks: 1_000_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidLimits,
    LimitExceeded,
    InvalidIdentity,
    PinMismatch,
    DuplicateId,
    UnknownId,
    InvalidSchema,
    InvalidLogicalTime,
    InvalidTokenCount,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    pub id: &'a str,
    pub name: &'a str,
    /// None means a names-only stub, not execution permission.
    pub schema_json: Option<&'a [u8]>,
    pub full_encoded_bytes: usize,
    pub emitted_encoded_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Projection<'a> {
    pub pin: Pin<'a>,
    /// Sorted by stable tool ID, independent of catalog/request input order.
    pub entries: Vec<Entry<'a>>,
    /// Deterministic UTF-8 JSON prompt section. This is not a wire protocol.
    pub encoded: Vec<u8>,
    /// Actual bytes of the same section with every schema present.
    pub full_catalog_encoded_bytes: usize,
    pub projected_encoded_bytes: usize,
}

impl Projection<'_> {
    /// Exact JSON byte difference only; no token, cache-hit or latency estimate.
    pub fn omitted_encoded_bytes(&self) -> usize {
        self.full_catalog_encoded_bytes - self.projected_encoded_bytes
    }
}

/// Token counts are bounded independently of the caller's tokenizer.
pub const MAX_PREFIX_TOKENS: u64 = 1_000_000_000;

/// One catalog exposure, suitable for appending to a caller-owned trace ledger.
/// Counts describe this projection, not cumulative billing or measured cache hits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeferralReport<'a> {
    pub pin: Pin<'a>,
    pub window_start: u64,
    pub window_end: u64,
    pub history_complete: bool,
    /// Caller-asserted tokenizer/model/version; no tokenizer provenance is verified.
    pub token_count_basis: String,
    /// Counts of the entire encoded catalog sections, including framing.
    pub full_prefix_tokens: u64,
    pub emitted_prefix_tokens: u64,
    /// Signed: tokenization can make a shorter byte string cost more tokens.
    pub saved_prefix_tokens: i64,
    /// Always None: an offline counter cannot establish actual provider savings.
    pub measured_provider_savings: Option<u64>,
    /// Stable tool ID order, including tools with zero observed invocations.
    pub tools: Vec<ToolCost<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolCost<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub observed_invocations: u64,
    /// Unknown when history is incomplete, even if observed_invocations is zero.
    pub unused_in_window: Option<bool>,
    pub deferred: bool,
    /// Counts of isolated entry JSON; not additive across tokenizer boundaries.
    pub full_entry_tokens: u64,
    pub emitted_entry_tokens: u64,
    pub saved_entry_tokens: i64,
}

/// Project and report atomically using a caller-owned deterministic offline token
/// counter. The counter receives exact JSON bytes, not schema-byte estimates.
/// It is called only after all catalog/history/request validation succeeds.
///
/// The serializable report is separate from `Projection::encoded`: recording it
/// does not alter prompt bytes, catalog schemas, invocation history or replay
/// state. Persist it outside the replay state hash. No I/O or model calls occur
/// here; the caller must keep the counter pure and label its counting basis.
/// Whole-prefix savings need not equal summed isolated-entry savings (BPE merges
/// can cross entry boundaries). Explicit loads are new exposures: include their
/// tokens separately when computing multi-step net savings.
#[allow(clippy::too_many_arguments)]
pub fn project_with_report<'a>(
    catalog: GrantedCatalog<'a>,
    expected: Pin<'_>,
    history: History<'_>,
    requested: &[&str],
    logical_time: u64,
    previous_logical_time: Option<u64>,
    limits: Limits,
    token_count_basis: &str,
    mut count_tokens: impl FnMut(&[u8]) -> u64,
) -> Result<(Projection<'a>, DeferralReport<'a>), Error> {
    // Bound the only extra variable-sized input before copying it into the report.
    if token_count_basis.len() > 256 {
        return Err(Error::LimitExceeded);
    }
    identity(token_count_basis)?;
    let projection = project(
        catalog,
        expected,
        history,
        requested,
        logical_time,
        previous_logical_time,
        limits,
    )?;
    let mut count = |bytes: &[u8]| {
        let tokens = count_tokens(bytes);
        if tokens > MAX_PREFIX_TOKENS {
            Err(Error::InvalidTokenCount)
        } else {
            Ok(tokens)
        }
    };
    // Reuse the validated source catalog, never public/mutable Projection fields
    // supplied by a caller. Full rendering retains the same pin/order/framing.
    let sorted: BTreeMap<_, _> = catalog.tools.iter().map(|t| (t.id, t)).collect();
    let full = render(catalog.pin, sorted.values().copied(), |_| true, limits)?;
    let full_prefix_tokens = count(&full.encoded)?;
    let emitted_prefix_tokens = count(&projection.encoded)?;
    let mut invocations = BTreeMap::<&str, u64>::new();
    for invocation in history.invocations {
        *invocations.entry(invocation.tool_id).or_default() += 1;
    }
    let mut rows = Vec::with_capacity(projection.entries.len());
    for entry in &projection.entries {
        let tool = sorted[entry.id];
        let deferred = entry.schema_json.is_none();
        let full_entry_tokens = count(&entry_bytes(tool, true))?;
        let emitted_entry_tokens = if deferred {
            count(&entry_bytes(tool, false))?
        } else {
            full_entry_tokens
        };
        let observed_invocations = invocations.get(entry.id).copied().unwrap_or(0);
        rows.push(ToolCost {
            id: entry.id,
            name: entry.name,
            observed_invocations,
            unused_in_window: history.complete.then_some(observed_invocations == 0),
            deferred,
            full_entry_tokens,
            emitted_entry_tokens,
            saved_entry_tokens: full_entry_tokens as i64 - emitted_entry_tokens as i64,
        });
    }
    let report = DeferralReport {
        pin: catalog.pin,
        window_start: history.window_start,
        window_end: history.window_end,
        history_complete: history.complete,
        token_count_basis: token_count_basis.to_owned(),
        full_prefix_tokens,
        emitted_prefix_tokens,
        saved_prefix_tokens: full_prefix_tokens as i64 - emitted_prefix_tokens as i64,
        measured_provider_savings: None,
        tools: rows,
    };
    Ok((projection, report))
}

fn bounded(value: usize, cap: usize) -> bool {
    value > 0 && value <= cap
}

impl Limits {
    fn validate(self) -> Result<(), Error> {
        let ceiling = Self::default();
        if !bounded(self.catalog_entries, ceiling.catalog_entries)
            || !bounded(self.invocations, ceiling.invocations)
            || !bounded(self.requested_ids, ceiling.requested_ids)
            || !bounded(self.input_bytes, ceiling.input_bytes)
            || !bounded(self.schema_bytes, ceiling.schema_bytes)
            || !bounded(self.output_bytes, ceiling.output_bytes)
            || self.window_ticks == 0
            || self.window_ticks > ceiling.window_ticks
        {
            return Err(Error::InvalidLimits);
        }
        Ok(())
    }
}

fn add(total: &mut usize, bytes: usize, cap: usize) -> Result<(), Error> {
    *total = total.checked_add(bytes).ok_or(Error::LimitExceeded)?;
    if *total > cap {
        return Err(Error::LimitExceeded);
    }
    Ok(())
}

fn identity(value: &str) -> Result<(), Error> {
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err(Error::InvalidIdentity);
    }
    Ok(())
}

fn pin_bytes(pin: Pin<'_>, bytes: &mut usize, limits: Limits) -> Result<(), Error> {
    for value in [pin.catalog_id, pin.revision] {
        add(bytes, value.len(), limits.input_bytes)?;
        identity(value)?;
    }
    Ok(())
}

fn validate<'a>(
    catalog: GrantedCatalog<'a>,
    expected: Pin<'_>,
    requested: &[&str],
    limits: Limits,
) -> Result<(BTreeMap<&'a str, &'a Tool<'a>>, usize), Error> {
    limits.validate()?;
    if catalog.tools.len() > limits.catalog_entries || requested.len() > limits.requested_ids {
        return Err(Error::LimitExceeded);
    }
    let mut bytes = 0;
    pin_bytes(catalog.pin, &mut bytes, limits)?;
    pin_bytes(expected, &mut bytes, limits)?;
    if catalog.pin != expected {
        return Err(Error::PinMismatch);
    }
    let mut tools = BTreeMap::new();
    for tool in catalog.tools {
        for value in [tool.id, tool.name] {
            add(&mut bytes, value.len(), limits.input_bytes)?;
            identity(value)?;
        }
        if tool.schema_json.len() > limits.schema_bytes {
            return Err(Error::LimitExceeded);
        }
        add(&mut bytes, tool.schema_json.len(), limits.input_bytes)?;
        // Validation only. Rendering below copies the original bytes verbatim.
        // Validate an object without interpreting serde's private Value markers
        // or allocating a schema tree. Exact source bytes are retained below.
        let _: BTreeMap<String, serde::de::IgnoredAny> =
            serde_json::from_slice(tool.schema_json).map_err(|_| Error::InvalidSchema)?;
        if tools.insert(tool.id, tool).is_some() {
            return Err(Error::DuplicateId);
        }
    }
    let mut seen = BTreeSet::new();
    for id in requested {
        add(&mut bytes, id.len(), limits.input_bytes)?;
        identity(id)?;
        if !seen.insert(*id) {
            return Err(Error::DuplicateId);
        }
        if !tools.contains_key(id) {
            return Err(Error::UnknownId);
        }
    }
    Ok((tools, bytes))
}

fn json<T: Serialize>(value: &T) -> Vec<u8> {
    // Only strings and Pin (two strings) are passed, which serialize infallibly.
    serde_json::to_vec(value).expect("string serialization")
}

fn entry_bytes(tool: &Tool<'_>, full: bool) -> Vec<u8> {
    let mut out = b"{\"id\":".to_vec();
    out.extend(json(&tool.id));
    out.extend(b",\"name\":");
    out.extend(json(&tool.name));
    if full {
        out.extend(b",\"schema\":");
        out.extend(tool.schema_json);
    }
    out.push(b'}');
    out
}

fn render<'a>(
    pin: Pin<'a>,
    tools: impl Iterator<Item = &'a Tool<'a>>,
    full: impl Fn(&Tool<'_>) -> bool,
    limits: Limits,
) -> Result<Projection<'a>, Error> {
    let mut encoded = b"{\"pin\":".to_vec();
    encoded.extend(json(&pin));
    encoded.extend(b",\"tools\":[");
    let mut full_bytes = encoded.len();
    let mut entries = Vec::new();
    for tool in tools {
        let all = entry_bytes(tool, true);
        let is_full = full(tool);
        let emitted = if is_full {
            all.clone()
        } else {
            entry_bytes(tool, false)
        };
        let separator = usize::from(!entries.is_empty());
        add(&mut full_bytes, separator + all.len(), limits.output_bytes)?;
        let mut projected = encoded.len();
        add(
            &mut projected,
            separator + emitted.len(),
            limits.output_bytes,
        )?;
        if separator != 0 {
            encoded.push(b',');
        }
        encoded.extend(&emitted);
        entries.push(Entry {
            id: tool.id,
            name: tool.name,
            schema_json: is_full.then_some(tool.schema_json),
            full_encoded_bytes: all.len(),
            emitted_encoded_bytes: emitted.len(),
        });
    }
    add(&mut full_bytes, 2, limits.output_bytes)?;
    let mut projected = encoded.len();
    add(&mut projected, 2, limits.output_bytes)?;
    encoded.extend(b"]}");
    Ok(Projection {
        pin,
        entries,
        projected_encoded_bytes: encoded.len(),
        full_catalog_encoded_bytes: full_bytes,
        encoded,
    })
}

/// Produce one atomic projection after validating the entire supplied catalog,
/// history and request. Incomplete history retains every schema. No input is
/// mutated, and no partial result escapes on refusal. `previous_logical_time`
/// belongs to the caller; this stateless helper does not persist a clock.
pub fn project<'a>(
    catalog: GrantedCatalog<'a>,
    expected: Pin<'_>,
    history: History<'_>,
    requested: &[&str],
    logical_time: u64,
    previous_logical_time: Option<u64>,
    limits: Limits,
) -> Result<Projection<'a>, Error> {
    let (tools, mut bytes) = validate(catalog, expected, requested, limits)?;
    pin_bytes(history.pin, &mut bytes, limits)?;
    if history.pin != catalog.pin {
        return Err(Error::PinMismatch);
    }
    if history.invocations.len() > limits.invocations {
        return Err(Error::LimitExceeded);
    }
    if history.window_end != logical_time
        || history.window_start > history.window_end
        || history.window_end - history.window_start > limits.window_ticks
        || previous_logical_time.is_some_and(|previous| previous > logical_time)
    {
        return Err(Error::InvalidLogicalTime);
    }
    let mut seen = BTreeSet::new();
    let mut used = BTreeSet::new();
    let mut last = history.window_start;
    for invocation in history.invocations {
        for value in [invocation.invocation_id, invocation.tool_id] {
            add(&mut bytes, value.len(), limits.input_bytes)?;
            identity(value)?;
        }
        if !seen.insert(invocation.invocation_id) {
            return Err(Error::DuplicateId);
        }
        if !tools.contains_key(invocation.tool_id) {
            return Err(Error::UnknownId);
        }
        if invocation.logical_time < last || invocation.logical_time > history.window_end {
            return Err(Error::InvalidLogicalTime);
        }
        last = invocation.logical_time;
        used.insert(invocation.tool_id);
    }
    let requested: BTreeSet<_> = requested.iter().copied().collect();
    render(
        catalog.pin,
        tools.into_values(),
        |tool| {
            !history.complete
                || !tool.eligible_for_deferral
                || used.contains(tool.id)
                || requested.contains(tool.id)
        },
        limits,
    )
}

/// Expand only explicitly requested IDs against the original exact catalog pin.
/// Returns full entries in ID order. Callers still perform ordinary execution
/// admission/grant/schema checks elsewhere; this output conveys no authority.
pub fn expand<'a>(
    catalog: GrantedCatalog<'a>,
    expected: Pin<'_>,
    requested: &[&str],
    limits: Limits,
) -> Result<Projection<'a>, Error> {
    let (tools, _) = validate(catalog, expected, requested, limits)?;
    let ids: BTreeSet<_> = requested.iter().copied().collect();
    render(
        catalog.pin,
        tools
            .into_iter()
            .filter_map(|(id, tool)| ids.contains(id).then_some(tool)),
        |_| true,
        limits,
    )
}
