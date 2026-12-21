//! Deterministic, zero-LLM `conservative` trimming ladder for tool outputs.
//!
//! Pure, integer-only and clock-free: the result is a function of the input
//! alone (`BTreeMap` only, no hash iteration, no floats). Callers supply
//! pre-hashed digests; nothing here hashes or reads tool output. Only two
//! rules exist:
//!
//! 1. exact-duplicate collapse: entries sharing `(tool, args_sha256,
//!    output_sha256)` keep the newest; older ones become
//!    `[trimmed duplicate of #<id>]`.
//! 2. superseded-run collapse: when a later entry for the same
//!    `(tool, args_sha256)` has a different output, older differing outputs
//!    become `[trimmed superseded by #<id>]`.
//!
//! 3. search-result folding (opt-in, off by default): for tools listed in
//!    `TrimConfig::fold_tools`, when a later entry of the same tool has a
//!    `result_ids` set that is a superset of an older entry's non-empty
//!    `result_ids`, the older output becomes `[trimmed folded into #<id>]`.
//!    Partial overlaps are never folded.
//!
//! Entries are never reordered or removed (the stub takes the entry's place).
//! The newest `keep_recent` entries, `pinned` entries and any entry that
//! starts inside the warm cached prefix (`prefix_cut_bytes`) are never
//! trimmed. Trimming is only applied when the stub is strictly smaller than
//! the original output, which also makes it idempotent.
use std::collections::{BTreeMap, BTreeSet};

/// One tool output in timeline order. `seq` is the caller's logical order
/// (larger is newer); ties are broken by position in the slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimEntry {
    pub id: u64,
    pub tool: String,
    pub args_sha256: String,
    pub output_sha256: String,
    pub output_bytes: u64,
    pub seq: u64,
    pub pinned: bool,
    /// Ids of the results this output lists (search/list tools). Empty means
    /// the entry is never folded and never a fold survivor.
    pub result_ids: Vec<u64>,
    /// Set by [`TrimOutcome::apply`]: the entry is already a stub. Already
    /// trimmed entries are inert: never trimmed again, never a survivor.
    pub trimmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrimConfig {
    /// The newest this-many entries (by position) are never trimmed.
    pub keep_recent: usize,
    /// Tools whose overlapping search/list outputs may be folded (rule 3).
    /// Empty (the default) disables folding entirely.
    pub fold_tools: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrimReason {
    Duplicate,
    Superseded,
    Folded,
}

/// What an entry renders as after trimming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rendered {
    /// Original output kept (`output_bytes` bytes).
    Kept,
    /// Replaced by a stub line pointing at `by` (the surviving newer entry).
    Stub { reason: TrimReason, by: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimOutcome {
    /// One element per input entry, same order.
    pub rendered: Vec<Rendered>,
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Ids of trimmed entries, in input order.
    pub trimmed_ids: Vec<u64>,
}

impl TrimOutcome {
    /// Canonical rendering: for each entry in order, either a `#<id> <tool>
    /// <output_sha256>` line (kept) or the stub line. Pure, so equal outcomes
    /// give byte-identical text and hence equal digests.
    pub fn render(&self, entries: &[TrimEntry]) -> String {
        let mut out = String::new();
        for (e, r) in entries.iter().zip(&self.rendered) {
            match r {
                Rendered::Kept => {
                    out.push_str(&format!("#{} {} {}\n", e.id, e.tool, e.output_sha256));
                }
                Rendered::Stub { .. } => {
                    out.push_str(&stub_line(r));
                    out.push('\n');
                }
            }
        }
        out
    }

    /// Entries as they would appear after applying this outcome: trimmed
    /// entries are flagged `trimmed` with `output_bytes` = stub size. Feeding
    /// this back into
    /// [`trim_conservative`] is a no-op (idempotence).
    pub fn apply(&self, entries: &[TrimEntry]) -> Vec<TrimEntry> {
        entries
            .iter()
            .zip(&self.rendered)
            .map(|(e, r)| match r {
                Rendered::Kept => e.clone(),
                Rendered::Stub { .. } => TrimEntry {
                    output_bytes: stub_line(r).len() as u64,
                    trimmed: true,
                    ..e.clone()
                },
            })
            .collect()
    }
}

/// The fixed stub text for a trimmed entry (no trailing newline).
pub fn stub_line(r: &Rendered) -> String {
    match r {
        Rendered::Kept => String::new(),
        Rendered::Stub {
            reason: TrimReason::Duplicate,
            by,
        } => format!("[trimmed duplicate of #{by}]"),
        Rendered::Stub {
            reason: TrimReason::Superseded,
            by,
        } => format!("[trimmed superseded by #{by}]"),
        Rendered::Stub {
            reason: TrimReason::Folded,
            by,
        } => format!("[trimmed folded into #{by}]"),
    }
}

/// Trim with no warm prefix constraint.
pub fn trim_conservative(entries: &[TrimEntry], cfg: &TrimConfig) -> TrimOutcome {
    trim_conservative_after(0, entries, cfg)
}

/// Trim, never touching any entry that starts before `prefix_cut_bytes` of
/// the cumulative untrimmed layout (entries laid out in order, each
/// `output_bytes` long). Pass `PrefixController::cut_bytes()` for the warm
/// prefix. Entries wholly or partly inside the prefix are protected, so the
/// cached prefix bytes are unchanged.
pub fn trim_conservative_after(
    prefix_cut_bytes: u64,
    entries: &[TrimEntry],
    cfg: &TrimConfig,
) -> TrimOutcome {
    let n = entries.len();
    let bytes_before: u64 = entries.iter().map(|e| e.output_bytes).sum();

    // Protection: warm prefix, pinned, recent.
    let mut protected = vec![false; n];
    let mut offset = 0u64;
    for (i, e) in entries.iter().enumerate() {
        if offset < prefix_cut_bytes || e.pinned || e.trimmed || i + cfg.keep_recent >= n {
            protected[i] = true;
        }
        offset = offset.saturating_add(e.output_bytes);
    }

    // Newest-first order by (seq, position). Winners are chosen over *all*
    // entries (protected ones may be survivors), only non-protected are trimmed.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| (entries[i].seq, i));

    let mut newest_exact: BTreeMap<(&str, &str, &str), u64> = BTreeMap::new();
    let mut newest_args: BTreeMap<(&str, &str), (u64, &str)> = BTreeMap::new();
    for &i in order.iter().rev() {
        let e = &entries[i];
        if e.trimmed {
            continue;
        }
        newest_exact
            .entry((&e.tool, &e.args_sha256, &e.output_sha256))
            .or_insert(e.id);
        newest_args
            .entry((&e.tool, &e.args_sha256))
            .or_insert((e.id, &e.output_sha256));
    }

    let mut rendered = vec![Rendered::Kept; n];
    let mut trimmed_ids = Vec::new();
    let mut bytes_after = 0u64;
    for (i, e) in entries.iter().enumerate() {
        let mut r = Rendered::Kept;
        if !protected[i] {
            let exact_winner = newest_exact[&(&*e.tool, &*e.args_sha256, &*e.output_sha256)];
            let (latest_id, latest_out) = newest_args[&(&*e.tool, &*e.args_sha256)];
            if exact_winner != e.id {
                r = Rendered::Stub {
                    reason: TrimReason::Duplicate,
                    by: exact_winner,
                };
            } else if latest_out != e.output_sha256 {
                r = Rendered::Stub {
                    reason: TrimReason::Superseded,
                    by: latest_id,
                };
            }
            // Only trim when it strictly shrinks the entry (idempotence).
            if (stub_line(&r).len() as u64) >= e.output_bytes {
                r = Rendered::Kept;
            }
        }
        rendered[i] = r;
    }

    // Rule 3: search-result folding (opt-in). Survivors are entries still kept
    // after rules 1 and 2 (or protected), so a stub never points at a stub.
    // Only older entries are folded, into the newest later superset; a
    // survivor is never folded itself within this pass because candidates are
    // checked against the pre-fold `kept_after_rules` snapshot and superset is
    // transitive, so the chain always ends at an entry that stays kept.
    if !cfg.fold_tools.is_empty() {
        let kept_after_rules: Vec<bool> =
            rendered.iter().map(|r| *r == Rendered::Kept).collect();
        // Fold decisions are made newest-first so the survivor is final.
        let mut folded = vec![false; n];
        for &i in order.iter().rev() {
            let e = &entries[i];
            if protected[i]
                || !kept_after_rules[i]
                || e.result_ids.is_empty()
                || !cfg.fold_tools.contains(&e.tool)
            {
                continue;
            }
            let mine: BTreeSet<u64> = e.result_ids.iter().copied().collect();
            let mut winner: Option<usize> = None;
            for &j in order.iter().rev() {
                if (entries[j].seq, j) <= (e.seq, i) {
                    break;
                }
                let o = &entries[j];
                if o.trimmed
                    || folded[j]
                    || !kept_after_rules[j]
                    || o.tool != e.tool
                    || o.result_ids.is_empty()
                {
                    continue;
                }
                let theirs: BTreeSet<u64> = o.result_ids.iter().copied().collect();
                if mine.is_subset(&theirs) {
                    winner = Some(j);
                    break;
                }
            }
            if let Some(j) = winner {
                let cand = Rendered::Stub {
                    reason: TrimReason::Folded,
                    by: entries[j].id,
                };
                // Only fold when it strictly shrinks the entry (idempotence).
                if (stub_line(&cand).len() as u64) < e.output_bytes {
                    rendered[i] = cand;
                    folded[i] = true;
                }
            }
        }
    }

    for (i, e) in entries.iter().enumerate() {
        match &rendered[i] {
            Rendered::Kept => bytes_after += e.output_bytes,
            r @ Rendered::Stub { .. } => {
                bytes_after += stub_line(r).len() as u64;
                trimmed_ids.push(e.id);
            }
        }
    }

    TrimOutcome {
        rendered,
        bytes_before,
        bytes_after,
        trimmed_ids,
    }
}
