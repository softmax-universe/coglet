//! Caller-owned, metadata-only run-boundary planning. No host calls or transcript access.
//!
//! Unlike the surface SDK's `select_cut`, this planner has strict budgets and an
//! explicit active tail. It refuses rather than returning an over-budget newest
//! run. Slice position determines age; IDs and revisions are opaque, never clocks.
use std::{collections::BTreeSet, ops::Range};

pub const MAX_RUNS: usize = 8192;
pub const MAX_ID_BYTES: usize = 128;

/// Caller-chosen identity of the exact history being planned. This is a value
/// binding, not authentication; the caller must recheck it before using a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub history_id: String,
    pub revision: u64,
}

/// A complete run. Half-open positions are caller-chosen record boundaries,
/// not byte offsets inferred by this module. Cost uses one caller-chosen unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub id: String,
    pub range: Range<u64>,
    pub cost: u64,
}

/// The active/incomplete suffix, always retained in full, even when empty.
/// Its ID must differ from every complete run. It may contain arbitrarily many
/// incomplete records; the planner never attempts to split or interpret them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTail {
    pub id: String,
    pub range: Range<u64>,
    pub cost: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History<'a> {
    pub binding: Binding,
    /// Full covered extent, including the active tail. May begin above zero.
    pub range: Range<u64>,
    /// Oldest first, complete and contiguous. No skipped or duplicate run IDs.
    pub runs: &'a [Run],
    pub active: ActiveTail,
}

/// All bounds are inclusive. Zero costs/budgets are valid. `runs_kept` counts
/// complete runs only, must be 1..=MAX_RUNS, and never permits dropping the
/// newest complete run. Frozen cost bounds the proposed prefix's input size,
/// not a prediction of a summary's size. There is no replacement/summarizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub runs_kept: usize,
    pub retained_cost: u64,
    pub frozen_cost: u64,
}

/// A frozen *value* proposal, not a lock or a mutation. `[frozen.end, history.end)`
/// stays intact. Revalidate the binding and accounting against caller storage
/// before consuming it; revision changes require a fresh plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub binding: Binding,
    pub frozen: Range<u64>,
    pub frozen_runs: usize,
    pub frozen_cost: u64,
    pub retained_cost: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    InvalidLimits,
    RunLimit,
    InvalidId,
    BindingMismatch,
    DuplicateRun,
    InvalidRange,
    Gap,
    Overflow,
    CannotFit,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control)
}

/// Plan one contiguous oldest prefix without splitting a complete run or the
/// active tail. Validate *all* metadata before selection, including the would-be
/// frozen prefix. Error precedence follows the checks below; no state is changed.
///
/// Deterministic policy: retain the newest complete run, then greedily add whole
/// adjacent older runs newest-first until `runs_kept` or `retained_cost` is hit.
/// Never skip an intervening run. This chooses the smallest frozen prefix among
/// legal cuts. If that prefix exceeds `frozen_cost`, no legal cut can fit and the
/// whole operation refuses. An empty frozen range is a successful no-op.
///
/// All accepted sums use checked u64 arithmetic. There are no hidden timestamps,
/// text copies, model calls, persistence, runtime hooks, or new permissions.
pub fn plan(history: &History<'_>, expected: &Binding, limits: Limits) -> Result<Plan, Refusal> {
    if limits.runs_kept == 0 || limits.runs_kept > MAX_RUNS {
        return Err(Refusal::InvalidLimits);
    }
    if history.runs.len() > MAX_RUNS {
        return Err(Refusal::RunLimit);
    }
    if !valid_id(&history.binding.history_id) || !valid_id(&expected.history_id) {
        return Err(Refusal::InvalidId);
    }
    if &history.binding != expected {
        return Err(Refusal::BindingMismatch);
    }
    if history.range.start > history.range.end {
        return Err(Refusal::InvalidRange);
    }
    let mut ids = BTreeSet::new();
    let mut end = history.range.start;
    let mut total = 0u64;
    for run in history.runs {
        if !valid_id(&run.id) {
            return Err(Refusal::InvalidId);
        }
        if !ids.insert(run.id.as_str()) {
            return Err(Refusal::DuplicateRun);
        }
        if run.range.start >= run.range.end {
            return Err(Refusal::InvalidRange);
        }
        if run.range.start != end {
            return Err(Refusal::Gap);
        }
        end = run.range.end;
        total = total.checked_add(run.cost).ok_or(Refusal::Overflow)?;
    }
    let active = &history.active;
    if !valid_id(&active.id) {
        return Err(Refusal::InvalidId);
    }
    if !ids.insert(active.id.as_str()) {
        return Err(Refusal::DuplicateRun);
    }
    if active.range.start > active.range.end || (active.range.is_empty() && active.cost != 0) {
        return Err(Refusal::InvalidRange);
    }
    if active.range.start != end || active.range.end != history.range.end {
        return Err(Refusal::Gap);
    }
    // Also reject overflow across frozen + retained accounting, even if each
    // side might independently fit. Never silently saturate caller accounting.
    total.checked_add(active.cost).ok_or(Refusal::Overflow)?;
    let mut retained = active.cost;
    if retained > limits.retained_cost {
        return Err(Refusal::CannotFit);
    }
    let mut cut = history.runs.len();
    let mut kept = 0;
    for run in history.runs.iter().rev() {
        let next = retained.checked_add(run.cost).ok_or(Refusal::Overflow)?;
        if kept == limits.runs_kept || next > limits.retained_cost {
            if kept == 0 {
                return Err(Refusal::CannotFit);
            }
            break;
        }
        retained = next;
        total -= run.cost;
        cut -= 1;
        kept += 1;
    }
    if total > limits.frozen_cost {
        return Err(Refusal::CannotFit);
    }
    Ok(Plan {
        binding: history.binding.clone(),
        frozen: history.range.start
            ..history
                .runs
                .get(cut)
                .map_or(active.range.start, |r| r.range.start),
        frozen_runs: cut,
        frozen_cost: total,
        retained_cost: retained,
    })
}
