//! Logarithmic temporal compression store: L0 hot window, L1 episodes, L2 chapters, durable
//! facts, raw archive and drill-down. See `sleep` (consolidation policy) and `context`
//! (immutable-prefix renderer). Pure and deterministic; time is injected.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
        // Generated chapters may be arbitrarily deep. Bound work by distinct archive
        // IDs, not call-stack depth. Consolidation never repeats a child transitively.
        let mut pending = vec![id];
        let mut seen = BTreeSet::new();
        while let Some(cur) = pending.pop() {
            if !seen.insert(cur) {
                return Err(TemporalError::Corrupt("repeated link"));
            }
            if let Some(summary) = self.summary(cur) {
                pending.extend(summary.children.iter().map(String::as_str));
            } else if let Some(event) = self.event(cur) {
                out.push(event.clone());
            } else {
                return Err(TemporalError::UnknownId(cur.to_string()));
            }
        }
        out.sort_by_key(|e| e.seq);
        Ok(out)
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
        // Counters are allocation cursors: a zero or rewound one would panic here or mint
        // an ID that collides with (and, on archive insert, overwrites) existing history.
        let max_seq = self
            .next_event
            .checked_sub(1)
            .ok_or(TemporalError::Corrupt("next_event"))?;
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
        // Injected time never regresses across sequence order, and `last_ms` is exactly the
        // newest event's time, so a restored timeline refuses the same appends the original did.
        let mut by_seq: Vec<(u64, u64)> = self
            .l0
            .iter()
            .chain(self.event_archive.values())
            .map(|e| (e.seq, e.at_ms))
            .collect();
        by_seq.sort_unstable();
        if by_seq.windows(2).any(|w| w[0].1 > w[1].1) {
            return Err(TemporalError::Corrupt("event time order"));
        }
        if self.last_ms != by_seq.last().map(|&(_, at)| at) {
            return Err(TemporalError::Corrupt("last_ms"));
        }
        if self.l0.len() > self.config.hot_limit
            || self.l1.len() > self.config.l1_limit
            || self.l2.len() > self.config.l2_limit
        {
            return Err(TemporalError::Corrupt("tier bound"));
        }
        let mut sids = BTreeSet::new();
        let (mut n1, mut n2) = (0u64, 0u64);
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
        // Summaries are never deleted, so each level's IDs are exactly `s{level}-1..next-1`.
        for s in self
            .l1
            .iter()
            .chain(self.l2.iter())
            .chain(self.summary_archive.values())
        {
            let (prefix, next, count) = match s.level {
                1 => ("s1-", self.next_l1, &mut n1),
                2 => ("s2-", self.next_l2, &mut n2),
                _ => return Err(TemporalError::Corrupt("summary id")),
            };
            let n =
                s.id.strip_prefix(prefix)
                    .filter(|d| !d.starts_with('0') && d.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|d| d.parse::<u64>().ok());
            if !n.is_some_and(|n| n >= 1 && n < next) {
                return Err(TemporalError::Corrupt("summary counter"));
            }
            *count += 1;
        }
        if n1 + 1 != self.next_l1 || n2 + 1 != self.next_l2 {
            return Err(TemporalError::Corrupt("summary counter"));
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
