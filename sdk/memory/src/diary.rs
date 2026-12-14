//! Cogent diary narrator and run-aligned compaction (idea #328).
//!
//! Pure, deterministic guest-SDK code: no clock, network, randomness or host call, and no
//! ABI/wire change. Logical time is injected by the caller.
//!
//! * [`Diary`] is an append-only, hash-chained log of first-person entries. A run's entry is
//!   a pure function of its [`RunCompletion`] ([`narrate`]), so the narrator can run after
//!   the run finishes without touching, or waiting on, the coglet that produced it.
//! * [`select_cut`] picks a compaction cut that is always a whole-run boundary, so a turn or
//!   event batch is never split and an in-flight (newest) run is never summarized.
//! * [`plan_compaction`] builds the summarizer input: recent diary lines as context, the
//!   coglet's own transcript as the authority where the two disagree.
//! * [`Trace`] records every diary injection (session start or compaction) as an explicit
//!   input boundary naming the exact diary range and digests, so replay re-derives the same
//!   text from the frozen record rather than from whatever the live diary has grown into.
//!
//! Digests are FNV-1a 64 integrity checks against accidental drift, not authentication.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Most entries one diary holds.
pub const MAX_ENTRIES: usize = 4096;
/// Most facts one run completion may carry.
pub const MAX_FACTS: usize = 16;
/// Longest single fact, in bytes.
pub const MAX_FACT_BYTES: usize = 256;
/// Longest run, coglet, or batch identifier, in bytes.
pub const MAX_ID_BYTES: usize = 128;
/// Longest narrated entry text, in bytes.
pub const MAX_ENTRY_BYTES: usize = 2048;
/// Most batches in one transcript considered for compaction.
pub const MAX_BATCHES: usize = 8192;
/// Most diary lines handed to a summarizer or injected at session start.
pub const RECENT_ENTRIES: usize = 50;
/// Whole runs of raw history retained after compaction by default.
pub const RUNS_KEPT: usize = 5;
/// Precedence rule given to the summarizer verbatim.
pub const TRANSCRIPT_WINS_RULE: &str = "Where a diary entry and the transcript disagree about what this agent did, the transcript is right.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid(&'static str),
    Limit(&'static str),
    DuplicateRun,
    /// A run's batches are not contiguous in the transcript.
    Interleaved,
    NotCanonical,
    /// A frozen record does not match the diary it is replayed against.
    Mismatch(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Failed,
    Cancelled,
}

/// Run-completion event the narrator consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCompletion {
    pub run_id: String,
    pub coglet: String,
    pub outcome: Outcome,
    pub at_ms: u64,
    /// Short statements of what the run did, in order.
    pub facts: Vec<String>,
}

fn ident(value: &str, what: &'static str) -> Result<(), Error> {
    if value.is_empty() || value.len() > MAX_ID_BYTES || value.chars().any(char::is_control) {
        return Err(Error::Invalid(what));
    }
    Ok(())
}

/// Deterministic first-person entry for a completed run.
pub fn narrate(run: &RunCompletion) -> Result<String, Error> {
    ident(&run.run_id, "run_id")?;
    ident(&run.coglet, "coglet")?;
    if run.facts.len() > MAX_FACTS {
        return Err(Error::Limit("facts"));
    }
    for fact in &run.facts {
        if fact.is_empty() || fact.chars().any(char::is_control) {
            return Err(Error::Invalid("fact"));
        }
        if fact.len() > MAX_FACT_BYTES {
            return Err(Error::Limit("fact bytes"));
        }
    }
    let verb = match run.outcome {
        Outcome::Completed => "finished",
        Outcome::Failed => "failed in",
        Outcome::Cancelled => "was cancelled during",
    };
    let body = if run.facts.is_empty() {
        "nothing notable".to_string()
    } else {
        run.facts.join("; ")
    };
    let text = format!("I {verb} run {} in {}: {body}.", run.run_id, run.coglet);
    if text.len() > MAX_ENTRY_BYTES {
        return Err(Error::Limit("entry bytes"));
    }
    Ok(text)
}

fn fnv(parts: &[&[u8]]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in (part.len() as u64).to_le_bytes().iter().chain(part.iter()) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub index: u64,
    pub run_id: String,
    pub coglet: String,
    pub at_ms: u64,
    pub text: String,
    /// Chain digest over the previous entry's digest and every field above.
    pub digest: String,
}

fn entry_digest(
    prev: &str,
    index: u64,
    run_id: &str,
    coglet: &str,
    at_ms: u64,
    text: &str,
) -> String {
    fnv(&[
        prev.as_bytes(),
        &index.to_le_bytes(),
        run_id.as_bytes(),
        coglet.as_bytes(),
        &at_ms.to_le_bytes(),
        text.as_bytes(),
    ])
}

/// Explicit boundary naming exactly which diary range entered a context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiaryInjection {
    pub first: u64,
    pub count: u64,
    /// Digest of the last injected entry; empty when `count` is 0.
    pub head_digest: String,
    /// Digest of the exact injected text.
    pub text_digest: String,
}

/// Append-only, hash-chained per-cogent diary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diary {
    entries: Vec<Entry>,
}

impl Diary {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    fn head(&self) -> &str {
        self.entries
            .last()
            .map_or("", |entry| entry.digest.as_str())
    }

    /// Append the entry for a finished run. Never edits or removes earlier entries; a
    /// repeated run ID and time moving backwards are refused.
    pub fn record_run(&mut self, run: &RunCompletion) -> Result<&Entry, Error> {
        let text = narrate(run)?;
        if self.entries.len() == MAX_ENTRIES {
            return Err(Error::Limit("entries"));
        }
        if self.entries.iter().any(|entry| entry.run_id == run.run_id) {
            return Err(Error::DuplicateRun);
        }
        if self
            .entries
            .last()
            .is_some_and(|entry| run.at_ms < entry.at_ms)
        {
            return Err(Error::Invalid("time order"));
        }
        let index = self.entries.len() as u64;
        let digest = entry_digest(
            self.head(),
            index,
            &run.run_id,
            &run.coglet,
            run.at_ms,
            &text,
        );
        self.entries.push(Entry {
            index,
            run_id: run.run_id.clone(),
            coglet: run.coglet.clone(),
            at_ms: run.at_ms,
            text,
            digest,
        });
        Ok(&self.entries[self.entries.len() - 1])
    }

    /// The newest `n` entries (clamped to [`RECENT_ENTRIES`]), oldest first.
    pub fn recent(&self, n: usize) -> &[Entry] {
        let n = n.min(RECENT_ENTRIES).min(self.entries.len());
        &self.entries[self.entries.len() - n..]
    }

    /// `count` entries starting at index `first`, if all exist.
    pub fn range(&self, first: u64, count: u64) -> Option<&[Entry]> {
        let start = usize::try_from(first).ok()?;
        let end = start.checked_add(usize::try_from(count).ok()?)?;
        self.entries.get(start..end)
    }

    /// Canonical JSONL (one entry per LF-terminated line).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for entry in &self.entries {
            out.extend(serde_json::to_vec(entry).expect("entry serializes"));
            out.push(b'\n');
        }
        out
    }

    /// Parse canonical JSONL, re-verifying indices and the digest chain.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let mut diary = Diary::new();
        if bytes.is_empty() {
            return Ok(diary);
        }
        if bytes.last() != Some(&b'\n') {
            return Err(Error::NotCanonical);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Error::NotCanonical)?;
        for line in text.split_terminator('\n') {
            if diary.entries.len() == MAX_ENTRIES {
                return Err(Error::Limit("entries"));
            }
            let entry: Entry = serde_json::from_str(line).map_err(|_| Error::NotCanonical)?;
            if serde_json::to_string(&entry).map_err(|_| Error::NotCanonical)? != line {
                return Err(Error::NotCanonical);
            }
            let want = entry_digest(
                diary.head(),
                entry.index,
                &entry.run_id,
                &entry.coglet,
                entry.at_ms,
                &entry.text,
            );
            if entry.index != diary.entries.len() as u64 || entry.digest != want {
                return Err(Error::Mismatch("diary chain"));
            }
            // The chain digest is not secret, so a rewriter could recompute it: also
            // re-check the append-time invariants.
            ident(&entry.run_id, "run_id")?;
            ident(&entry.coglet, "coglet")?;
            if entry.text.is_empty() || entry.text.len() > MAX_ENTRY_BYTES {
                return Err(Error::Limit("entry bytes"));
            }
            if diary
                .entries
                .iter()
                .any(|prior| prior.run_id == entry.run_id)
            {
                return Err(Error::DuplicateRun);
            }
            if diary
                .entries
                .last()
                .is_some_and(|prior| entry.at_ms < prior.at_ms)
            {
                return Err(Error::Invalid("time order"));
            }
            diary.entries.push(entry);
        }
        Ok(diary)
    }

    /// Text for the newest `n` entries plus the boundary that names it.
    pub fn inject_recent(&self, n: usize) -> (DiaryInjection, String) {
        let slice = self.recent(n);
        boundary(slice, plain_line)
    }
}

fn plain_line(entry: &Entry) -> String {
    format!("- [#{} t={}] {}\n", entry.index, entry.at_ms, entry.text)
}

fn boundary(slice: &[Entry], line: impl Fn(&Entry) -> String) -> (DiaryInjection, String) {
    let text: String = slice.iter().map(line).collect();
    let injection = DiaryInjection {
        first: slice.first().map_or(0, |entry| entry.index),
        count: slice.len() as u64,
        head_digest: slice
            .last()
            .map_or_else(String::new, |entry| entry.digest.clone()),
        text_digest: fnv(&[text.as_bytes()]),
    };
    (injection, text)
}

/// One event batch of a coglet's own transcript. All batches of a run are contiguous.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub run_id: String,
    pub seq: u64,
    pub cost: u32,
    pub text: String,
}

/// Start index of each run group, validating that no run reappears after another began.
fn run_starts(batches: &[Batch]) -> Result<Vec<usize>, Error> {
    if batches.len() > MAX_BATCHES {
        return Err(Error::Limit("batches"));
    }
    let mut seen = BTreeSet::new();
    let mut starts = Vec::new();
    for (i, batch) in batches.iter().enumerate() {
        ident(&batch.run_id, "run_id")?;
        if i == 0 || batches[i - 1].run_id != batch.run_id {
            if !seen.insert(batch.run_id.as_str()) {
                return Err(Error::Interleaved);
            }
            starts.push(i);
        }
    }
    Ok(starts)
}

/// Index of the first batch kept. Always a run boundary (or 0): keeps at most `runs_kept`
/// whole runs, newest first, while their total cost stays within `budget`. The newest run
/// is always kept whole even when it alone exceeds the budget, so a turn is never split and
/// the run still in flight is never summarized away.
pub fn select_cut(batches: &[Batch], runs_kept: usize, budget: u64) -> Result<usize, Error> {
    if runs_kept == 0 {
        return Err(Error::Invalid("runs_kept"));
    }
    let starts = run_starts(batches)?;
    let mut cut = 0;
    let (mut kept, mut cost) = (0usize, 0u64);
    let mut end = batches.len();
    for &start in starts.iter().rev() {
        let group: u64 = batches[start..end].iter().map(|b| u64::from(b.cost)).sum();
        if kept == runs_kept || (kept > 0 && cost.saturating_add(group) > budget) {
            cut = end;
            break;
        }
        kept += 1;
        cost = cost.saturating_add(group);
        end = start;
        cut = start;
    }
    Ok(cut)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub runs_kept: usize,
    pub budget: u64,
    pub diary_lines: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            runs_kept: RUNS_KEPT,
            budget: u64::MAX,
            diary_lines: RECENT_ENTRIES,
        }
    }
}

/// A planned compaction: what to summarize and exactly what the summarizer is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compaction {
    /// Batches `[0, cut)` are summarized; `[cut, ..)` stay raw.
    pub cut: usize,
    pub summarized_runs: Vec<String>,
    /// Boundary for the diary lines placed in `prompt`.
    pub diary: DiaryInjection,
    pub prompt: String,
}

/// Plan a run-aligned compaction of `own`'s transcript. `None` when no whole run precedes
/// the kept tail. Diary lines for this coglet's own summarized runs are tagged as
/// transcript-governed; sibling coglets' lines are context the transcript cannot contradict.
pub fn plan_compaction(
    batches: &[Batch],
    own: &str,
    diary: &Diary,
    policy: Policy,
) -> Result<Option<Compaction>, Error> {
    ident(own, "coglet")?;
    let cut = select_cut(batches, policy.runs_kept, policy.budget)?;
    if cut == 0 {
        return Ok(None);
    }
    let mut summarized_runs: Vec<String> = Vec::new();
    for batch in &batches[..cut] {
        if summarized_runs.last() != Some(&batch.run_id) {
            summarized_runs.push(batch.run_id.clone());
        }
    }
    let governed = |entry: &Entry| entry.coglet == own && summarized_runs.contains(&entry.run_id);
    // The recorded boundary covers the plain diary text; authority tags are presentation.
    let recent = diary.recent(policy.diary_lines);
    let (injection, _) = boundary(recent, plain_line);
    let lines: String = recent
        .iter()
        .map(|entry| {
            let tag = if governed(entry) {
                " [transcript governs]"
            } else {
                ""
            };
            format!(
                "- [#{} t={}] {}{tag}\n",
                entry.index, entry.at_ms, entry.text
            )
        })
        .collect();
    let mut prompt = format!(
        "{TRANSCRIPT_WINS_RULE}\n\n## Recent cogent diary (context only)\n{lines}\n## Transcript to summarize (authoritative)\n"
    );
    for batch in &batches[..cut] {
        prompt.push_str(&format!(
            "[run {} batch {}] {}\n",
            batch.run_id, batch.seq, batch.text
        ));
    }
    Ok(Some(Compaction {
        cut,
        summarized_runs,
        diary: injection,
        prompt,
    }))
}

/// One frozen input record. Diary text enters a context only through the last two kinds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Record {
    Event {
        step: u64,
        id: String,
    },
    DiaryInjection {
        step: u64,
        diary: DiaryInjection,
    },
    Compaction {
        step: u64,
        cut: u64,
        diary: DiaryInjection,
    },
}

impl Record {
    fn step(&self) -> u64 {
        match self {
            Record::Event { step, .. }
            | Record::DiaryInjection { step, .. }
            | Record::Compaction { step, .. } => *step,
        }
    }
}

/// Diary text re-derived for one boundary during replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replayed {
    pub step: u64,
    pub text: String,
}

/// Ordered input trace; steps strictly increase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trace {
    records: Vec<Record>,
}

impl Trace {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn push(&mut self, record: Record) -> Result<(), Error> {
        if self
            .records
            .last()
            .is_some_and(|last| record.step() <= last.step())
        {
            return Err(Error::Invalid("step order"));
        }
        self.records.push(record);
        Ok(())
    }

    /// Inject the newest `n` diary entries at `step` and record the boundary.
    pub fn inject_diary(&mut self, step: u64, diary: &Diary, n: usize) -> Result<String, Error> {
        let (injection, text) = diary.inject_recent(n);
        self.push(Record::DiaryInjection {
            step,
            diary: injection,
        })?;
        Ok(text)
    }

    /// Record the boundary of a planned compaction at `step`.
    pub fn record_compaction(&mut self, step: u64, plan: &Compaction) -> Result<(), Error> {
        self.push(Record::Compaction {
            step,
            cut: plan.cut as u64,
            diary: plan.diary.clone(),
        })
    }

    /// Frozen canonical JSONL.
    pub fn freeze(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for record in &self.records {
            out.extend(serde_json::to_vec(record).expect("record serializes"));
            out.push(b'\n');
        }
        out
    }

    pub fn thaw(bytes: &[u8]) -> Result<Self, Error> {
        let mut trace = Trace::new();
        if bytes.is_empty() {
            return Ok(trace);
        }
        if bytes.last() != Some(&b'\n') {
            return Err(Error::NotCanonical);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Error::NotCanonical)?;
        for line in text.split_terminator('\n') {
            let record: Record = serde_json::from_str(line).map_err(|_| Error::NotCanonical)?;
            if serde_json::to_string(&record).map_err(|_| Error::NotCanonical)? != line {
                return Err(Error::NotCanonical);
            }
            trace.push(record)?;
        }
        Ok(trace)
    }

    /// Re-derive the diary text at every injection/compaction boundary from the recorded
    /// range alone, so entries appended after the trace was frozen never leak in. A diary
    /// that no longer holds the recorded range, or whose digests differ, is refused.
    pub fn replay(&self, diary: &Diary) -> Result<Vec<Replayed>, Error> {
        let mut out = Vec::new();
        for record in &self.records {
            let (step, recorded) = match record {
                Record::Event { .. } => continue,
                Record::DiaryInjection { step, diary } | Record::Compaction { step, diary, .. } => {
                    (*step, diary)
                }
            };
            let slice = diary
                .range(recorded.first, recorded.count)
                .ok_or(Error::Mismatch("diary range"))?;
            if slice.last().map_or("", |entry| entry.digest.as_str()) != recorded.head_digest {
                return Err(Error::Mismatch("head digest"));
            }
            let (_, text) = boundary(slice, plain_line);
            if fnv(&[text.as_bytes()]) != recorded.text_digest {
                return Err(Error::Mismatch("text digest"));
            }
            out.push(Replayed { step, text });
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------------------
// Logarithmic temporal compression: the L0 -> L1 -> L2 pyramid (+ durable L3 facts).
//
// Data model, store, raw archive and drill-down live here; consolidation policy (summarizer
// and fact hooks, deterministic fallback) lives in `sleep`, and the immutable-prefix prompt
// formatter lives in `context`. Pure and deterministic: time is injected, nothing is read
// from a clock, network or RNG. Domain-agnostic: events are opaque text.
// ---------------------------------------------------------------------------------------

/// Default verbatim hot-window size (L0).
pub const DEFAULT_HOT_LIMIT: usize = 20;
/// Default number of L0 events rolled into one L1 episode.
pub const DEFAULT_ROLLUP_CHUNK: usize = 10;
/// Default number of live L1 episode summaries.
pub const DEFAULT_L1_LIMIT: usize = 8;
/// Default number of lower-tier summaries folded into one higher-tier digest.
pub const DEFAULT_L2_FANIN: usize = 4;
/// Default number of live L2 chapter digests.
pub const DEFAULT_L2_LIMIT: usize = 8;
/// Default cap on live durable (L3) facts.
pub const DEFAULT_MAX_FACTS: usize = 64;
/// Default longest summary text, in Unicode scalar values.
pub const DEFAULT_MAX_SUMMARY_CHARS: usize = 480;
/// Longest single event text, in bytes.
pub const MAX_EVENT_BYTES: usize = 16 * 1024;
/// Longest fact key / value, in chars.
pub const MAX_FACT_KEY_CHARS: usize = 96;
pub const MAX_FACT_VALUE_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemporalError {
    Invalid(&'static str),
    Limit(&'static str),
    ClockRegressed,
    UnknownId(String),
    /// A persisted snapshot is malformed or has dangling links.
    Corrupt(&'static str),
}

/// Pyramid shape. All limits are caps on *live* (prompt-visible) items; the raw archive
/// is cold storage and is not rendered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporalConfig {
    /// L0 verbatim events kept; exceeding it triggers an L0 -> L1 rollup.
    pub hot_limit: usize,
    /// Oldest L0 events rolled into one L1 episode (shortened at a goal boundary).
    pub rollup_chunk: usize,
    /// Live L1 episode summaries before the oldest `l2_fanin` fold into an L2 digest.
    pub l1_limit: usize,
    /// Children folded into each higher-tier digest.
    pub l2_fanin: usize,
    /// Live L2 digests; overflow recursively folds the oldest `l2_fanin` into a deeper digest.
    pub l2_limit: usize,
    /// Live durable facts rendered; older facts move to the archive, never deleted.
    pub max_facts: usize,
    /// Longest summary text, in chars.
    pub max_summary_chars: usize,
}

impl Default for TemporalConfig {
    fn default() -> Self {
        Self {
            hot_limit: DEFAULT_HOT_LIMIT,
            rollup_chunk: DEFAULT_ROLLUP_CHUNK,
            l1_limit: DEFAULT_L1_LIMIT,
            l2_fanin: DEFAULT_L2_FANIN,
            l2_limit: DEFAULT_L2_LIMIT,
            max_facts: DEFAULT_MAX_FACTS,
            max_summary_chars: DEFAULT_MAX_SUMMARY_CHARS,
        }
    }
}

impl TemporalConfig {
    pub fn validate(&self) -> Result<(), TemporalError> {
        if self.hot_limit == 0 || self.hot_limit > 4096 {
            return Err(TemporalError::Invalid("hot_limit"));
        }
        if self.rollup_chunk == 0 || self.rollup_chunk > self.hot_limit {
            return Err(TemporalError::Invalid("rollup_chunk"));
        }
        if self.l2_fanin < 2 || self.l2_fanin > 64 {
            return Err(TemporalError::Invalid("l2_fanin"));
        }
        if self.l1_limit < self.l2_fanin || self.l1_limit > 1024 {
            return Err(TemporalError::Invalid("l1_limit"));
        }
        if self.l2_limit < self.l2_fanin || self.l2_limit > 1024 {
            return Err(TemporalError::Invalid("l2_limit"));
        }
        if self.max_facts == 0 || self.max_facts > 4096 {
            return Err(TemporalError::Invalid("max_facts"));
        }
        if self.max_summary_chars < 32 || self.max_summary_chars > 8192 {
            return Err(TemporalError::Invalid("max_summary_chars"));
        }
        Ok(())
    }
}

/// One coalesced L0 event, verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporalEvent {
    /// `e{seq}`.
    pub id: String,
    pub seq: u64,
    pub at_ms: u64,
    pub text: String,
    /// A completed-goal boundary: an L1 episode never spans past one.
    #[serde(default)]
    pub boundary: bool,
}

/// How a summary's text was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryMethod {
    /// The injected (LLM or custom) summarizer.
    Injected,
    /// The deterministic fallback (no summarizer, or it failed / timed out / returned junk).
    Fallback,
}

/// An immutable L1 episode (`level` 1) or L2 chapter digest (`level` 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporalSummary {
    /// `s1-{n}` or `s2-{n}`.
    pub id: String,
    pub level: u8,
    /// 0 for L1; for L2, 1 + the deepest child (1 = folded straight from L1 episodes).
    pub depth: u32,
    pub first_seq: u64,
    pub last_seq: u64,
    pub first_at_ms: u64,
    pub last_at_ms: u64,
    /// Raw L0 events covered, transitively.
    pub event_count: u64,
    pub text: String,
    /// Direct child IDs: L0 event IDs for L1, summary IDs for L2.
    pub children: Vec<String>,
    pub method: SummaryMethod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactKind {
    Fact,
    Preference,
    Landmark,
}
impl FactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FactKind::Fact => "fact",
            FactKind::Preference => "preference",
            FactKind::Landmark => "landmark",
        }
    }
}

/// A durable (L3) fact, preference or landmark. Never lossily compressed: exact value kept,
/// updated in place by key, evicted only to the fact archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    pub kind: FactKind,
    pub key: String,
    pub value: String,
    /// ID of the L1 episode whose promotion yielded the fact.
    #[serde(default)]
    pub source: String,
}

/// Bounded `O(log T)` episodic memory: L0 hot window, L1 episodes, L2 chapters (recursively
/// folded), durable L3 facts, plus a queryable raw archive of everything evicted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporalTimeline {
    pub(crate) config: TemporalConfig,
    pub(crate) next_event: u64,
    pub(crate) next_l1: u64,
    pub(crate) next_l2: u64,
    pub(crate) last_ms: Option<u64>,
    pub(crate) l0: Vec<TemporalEvent>,
    pub(crate) l1: Vec<TemporalSummary>,
    pub(crate) l2: Vec<TemporalSummary>,
    pub(crate) facts: Vec<Fact>,
    pub(crate) archived_facts: Vec<Fact>,
    /// Evicted L0 events by ID.
    pub(crate) event_archive: BTreeMap<String, TemporalEvent>,
    /// Folded (no longer live) summaries by ID.
    pub(crate) summary_archive: BTreeMap<String, TemporalSummary>,
}

impl Default for TemporalTimeline {
    fn default() -> Self {
        Self::new(TemporalConfig::default()).expect("default config is valid")
    }
}

/// What one append did, for observability and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppendReport {
    pub event_id: String,
    /// IDs of every summary created by this append, in creation order.
    pub created: Vec<String>,
    /// Keys of facts upserted by the fact hook during L0 -> L1 promotion.
    pub facts_upserted: Vec<String>,
}

impl TemporalTimeline {
    pub fn new(config: TemporalConfig) -> Result<Self, TemporalError> {
        config.validate()?;
        Ok(Self {
            config,
            next_event: 1,
            next_l1: 1,
            next_l2: 1,
            last_ms: None,
            l0: vec![],
            l1: vec![],
            l2: vec![],
            facts: vec![],
            archived_facts: vec![],
            event_archive: BTreeMap::new(),
            summary_archive: BTreeMap::new(),
        })
    }

    pub fn config(&self) -> &TemporalConfig {
        &self.config
    }
    /// Live L0 hot window, oldest first.
    pub fn l0(&self) -> &[TemporalEvent] {
        &self.l0
    }
    /// Live L1 episodes, oldest first.
    pub fn l1(&self) -> &[TemporalSummary] {
        &self.l1
    }
    /// Live L2 digests, oldest first.
    pub fn l2(&self) -> &[TemporalSummary] {
        &self.l2
    }
    /// Live durable facts, in first-seen order.
    pub fn facts(&self) -> &[Fact] {
        &self.facts
    }
    /// Facts displaced from the live set by `max_facts`; never deleted.
    pub fn archived_facts(&self) -> &[Fact] {
        &self.archived_facts
    }
    /// Total events ever appended.
    pub fn total_events(&self) -> u64 {
        self.next_event - 1
    }
    /// Count of evicted raw events held in the archive.
    pub fn archived_event_count(&self) -> usize {
        self.event_archive.len()
    }

    /// Append an event with the deterministic fallback summarizer and no fact hook.
    pub fn append(&mut self, at_ms: u64, text: &str) -> Result<AppendReport, TemporalError> {
        self.append_with(at_ms, text, false, &crate::sleep::Hooks::default())
    }

    /// Append an event; `boundary` marks a completed goal. Consolidation cannot fail once the
    /// event is admitted, so a refused append leaves the timeline untouched.
    pub fn append_with(
        &mut self,
        at_ms: u64,
        text: &str,
        boundary: bool,
        hooks: &crate::sleep::Hooks<'_>,
    ) -> Result<AppendReport, TemporalError> {
        if text.is_empty() {
            return Err(TemporalError::Invalid("text"));
        }
        if text.len() > MAX_EVENT_BYTES {
            return Err(TemporalError::Limit("event bytes"));
        }
        if self.last_ms.is_some_and(|last| at_ms < last) {
            return Err(TemporalError::ClockRegressed);
        }
        let seq = self.next_event;
        self.next_event += 1;
        self.last_ms = Some(at_ms);
        let event = TemporalEvent {
            id: format!("e{seq}"),
            seq,
            at_ms,
            text: text.to_string(),
            boundary,
        };
        let mut report = AppendReport {
            event_id: event.id.clone(),
            ..Default::default()
        };
        self.l0.push(event);
        crate::sleep::consolidate(self, hooks, &mut report);
        Ok(report)
    }

    /// Look up any event (live or archived) by ID.
    pub fn event(&self, id: &str) -> Option<&TemporalEvent> {
        self.l0
            .iter()
            .find(|e| e.id == id)
            .or_else(|| self.event_archive.get(id))
    }

    /// Look up any summary (live or folded-away) by ID.
    pub fn summary(&self, id: &str) -> Option<&TemporalSummary> {
        self.l1
            .iter()
            .chain(self.l2.iter())
            .find(|s| s.id == id)
            .or_else(|| self.summary_archive.get(id))
    }

    /// Drill down: the exact original L0 events under a summary (or the event itself),
    /// oldest first.
    pub fn events_for(&self, id: &str) -> Result<Vec<TemporalEvent>, TemporalError> {
        let mut out = Vec::new();
        self.collect_events(id, &mut out, 0)?;
        out.sort_by_key(|e| e.seq);
        Ok(out)
    }

    fn collect_events(
        &self,
        id: &str,
        out: &mut Vec<TemporalEvent>,
        depth: usize,
    ) -> Result<(), TemporalError> {
        if depth > 256 {
            return Err(TemporalError::Corrupt("link depth"));
        }
        if let Some(summary) = self.summary(id) {
            for child in &summary.children {
                self.collect_events(child, out, depth + 1)?;
            }
            return Ok(());
        }
        match self.event(id) {
            Some(event) => {
                out.push(event.clone());
                Ok(())
            }
            None => Err(TemporalError::UnknownId(id.to_string())),
        }
    }

    /// Query live + archived events by inclusive time range and/or ASCII-case-insensitive
    /// keyword. Oldest first.
    pub fn query_events(
        &self,
        range: Option<(u64, u64)>,
        keyword: Option<&str>,
    ) -> Vec<TemporalEvent> {
        let needle = keyword.map(|k| k.to_ascii_lowercase());
        let mut out: Vec<TemporalEvent> = self
            .event_archive
            .values()
            .chain(self.l0.iter())
            .filter(|e| range.is_none_or(|(from, to)| e.at_ms >= from && e.at_ms <= to))
            .filter(|e| {
                needle
                    .as_ref()
                    .is_none_or(|n| e.text.to_ascii_lowercase().contains(n.as_str()))
            })
            .cloned()
            .collect();
        out.sort_by_key(|e| e.seq);
        out
    }

    /// Canonical compact JSON snapshot of every tier, link and archive.
    pub fn to_json(&self) -> Result<String, TemporalError> {
        serde_json::to_string(self).map_err(|_| TemporalError::Corrupt("serialize"))
    }

    /// Restore a snapshot, rejecting any that is malformed or has dangling links.
    pub fn from_json(json: &str) -> Result<Self, TemporalError> {
        let timeline: Self =
            serde_json::from_str(json).map_err(|_| TemporalError::Corrupt("parse"))?;
        timeline.validate()?;
        Ok(timeline)
    }

    /// Structural integrity: valid config, tier bounds, unique IDs, resolvable links,
    /// monotonic sequence numbers, and full event accounting.
    pub fn validate(&self) -> Result<(), TemporalError> {
        self.config.validate()?;
        let max_seq = self.next_event - 1;
        let mut seen = BTreeSet::new();
        for e in self.l0.iter().chain(self.event_archive.values()) {
            if e.seq == 0 || e.seq > max_seq || e.id != format!("e{}", e.seq) {
                return Err(TemporalError::Corrupt("event id"));
            }
            if !seen.insert(e.id.as_str()) {
                return Err(TemporalError::Corrupt("duplicate event"));
            }
        }
        if self.l0.len() as u64 + self.event_archive.len() as u64 != max_seq {
            return Err(TemporalError::Corrupt("event accounting"));
        }
        if self.l0.windows(2).any(|w| w[0].seq >= w[1].seq) {
            return Err(TemporalError::Corrupt("l0 order"));
        }
        if self.l0.len() > self.config.hot_limit
            || self.l1.len() > self.config.l1_limit
            || self.l2.len() > self.config.l2_limit
        {
            return Err(TemporalError::Corrupt("tier bound"));
        }
        let mut sids = BTreeSet::new();
        for (live, level) in [(&self.l1, 1u8), (&self.l2, 2u8)] {
            for s in live.iter() {
                if s.level != level || !sids.insert(s.id.as_str()) {
                    return Err(TemporalError::Corrupt("summary id"));
                }
            }
        }
        for (id, s) in &self.summary_archive {
            if &s.id != id || !sids.insert(s.id.as_str()) {
                return Err(TemporalError::Corrupt("summary id"));
            }
        }
        for s in self
            .l1
            .iter()
            .chain(self.l2.iter())
            .chain(self.summary_archive.values())
        {
            if s.children.is_empty() {
                return Err(TemporalError::Corrupt("no children"));
            }
            for c in &s.children {
                let ok = if s.level == 1 {
                    seen.contains(c.as_str())
                } else {
                    sids.contains(c.as_str())
                };
                if !ok {
                    return Err(TemporalError::Corrupt("dangling child"));
                }
            }
        }
        // Every live L1/L2 summary resolves to raw events matching its count.
        for s in self.l1.iter().chain(self.l2.iter()) {
            let n = self
                .events_for(&s.id)
                .map_err(|_| TemporalError::Corrupt("drill"))?
                .len();
            if n as u64 != s.event_count {
                return Err(TemporalError::Corrupt("event_count"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forged(prev: &Diary, index: u64, run_id: &str, at_ms: u64, text: &str) -> Entry {
        let digest = entry_digest(prev.head(), index, run_id, "c", at_ms, text);
        Entry {
            index,
            run_id: run_id.into(),
            coglet: "c".into(),
            at_ms,
            text: text.into(),
            digest,
        }
    }

    fn parse_two(a: &Entry, b: &Entry) -> Result<Diary, Error> {
        let line = |e: &Entry| serde_json::to_string(e).unwrap() + "\n";
        Diary::parse((line(a) + &line(b)).as_bytes())
    }

    #[test]
    fn parse_rechecks_append_invariants_with_a_recomputed_chain() {
        let mut base = Diary::new();
        let first = forged(&base, 0, "r1", 5, "I did a thing.");
        base.entries.push(first.clone());
        // Valid control.
        assert!(parse_two(&first, &forged(&base, 1, "r2", 5, "ok")).is_ok());
        // Each forgery carries a correct digest, so only the invariant checks can refuse it.
        assert_eq!(
            parse_two(&first, &forged(&base, 1, "r1", 6, "dup")),
            Err(Error::DuplicateRun)
        );
        assert_eq!(
            parse_two(&first, &forged(&base, 1, "r2", 4, "back")),
            Err(Error::Invalid("time order"))
        );
        assert_eq!(
            parse_two(&first, &forged(&base, 1, "r2", 6, "")),
            Err(Error::Limit("entry bytes"))
        );
        let big = "x".repeat(MAX_ENTRY_BYTES + 1);
        assert_eq!(
            parse_two(&first, &forged(&base, 1, "r2", 6, &big)),
            Err(Error::Limit("entry bytes"))
        );
    }
}
