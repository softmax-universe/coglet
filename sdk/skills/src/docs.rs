//! Persisted documents, request/reply types, limits and small pure helpers shared by the engine.

use std::collections::BTreeMap;

use coglet_memory::influence::{PPM, PRIOR_OUTCOMES};
use serde::{Deserialize, Serialize};

use crate::model::{
    HealthStatus, ModelError, SkillKind, SkillRecord, SkillStats, SkillStatus, decode_json,
};
use crate::store::{ReadOnlySkillStore, SkillStore, StoreError};

pub const MAX_SUMMARY_BYTES: usize = 1024;
pub const MAX_DEP_GRAPH_BYTES: usize = 64 * 1024;
pub const MAX_TELEMETRY_BYTES: usize = 32 * 1024;
pub const MAX_CATEGORY_BYTES: usize = 48 * 1024;
pub const MAX_REDIRECT_BYTES: usize = 16 * 1024;
/// Newest-N cap on `Meta::reported` (each entry is at most 17 chars + JSON overhead, ~20 B).
/// Duplicate-pair keys and all other keys each keep at least half when both compete.
pub const MAX_REPORTED: usize = 512;
/// Most distinct reads of one query delta that count towards co-usage (pairs grow as n²).
const MAX_CO_USAGE_PATHS: usize = MAX_SEARCH_LIMIT;
/// `MAX_REPORTED` hashes (~20 B each) plus the fixed fields fit comfortably.
pub const MAX_META_BYTES: usize = 16 * 1024;
pub const MAX_PACK_BYTES: usize = 256 * 1024;
pub const MAX_DEP_DEPTH: usize = 4;
pub const MAX_RESOLVED_DEPS: usize = 8;
pub const MAX_SEARCH_LIMIT: usize = 16;

pub const META_PATH: &str = "index/meta.json";
pub const SUMMARY_PATH: &str = "index/summary.json";
pub const DEP_GRAPH_PATH: &str = "index/dep_graph.json";
pub const TELEMETRY_PATH: &str = "index/telemetry.json";
pub const REDIRECTS_PATH: &str = "aliases/redirects.json";

/// Consecutive failures before `Degraded`, and before `Quarantined`.
pub const DEGRADE_AFTER: u32 = 3;
pub const QUARANTINE_AFTER: u32 = 6;
/// Consecutive successes needed to recover one health level.
pub const RECOVER_AFTER_SUCCESSES: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineError {
    Store(StoreError),
    Model(ModelError),
    NotFound(String),
    RevisionConflict {
        expected: Option<u64>,
        actual: Option<u64>,
    },
    DepGraph(String),
    Alias(String),
    Invalid(String),
    TooLarge(&'static str),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "{e}"),
            Self::Model(e) => write!(f, "{e}"),
            Self::NotFound(p) => write!(f, "skill not found: {p}"),
            Self::RevisionConflict { expected, actual } => {
                write!(
                    f,
                    "revision conflict: expected {expected:?}, actual {actual:?}"
                )
            }
            Self::DepGraph(m) => write!(f, "dependency graph: {m}"),
            Self::Alias(m) => write!(f, "alias: {m}"),
            Self::Invalid(m) => write!(f, "invalid request: {m}"),
            Self::TooLarge(w) => write!(f, "{w} exceeds its byte ceiling"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<StoreError> for EngineError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<ModelError> for EngineError {
    fn from(e: ModelError) -> Self {
        Self::Model(e)
    }
}

// ---------------------------------------------------------------- persisted documents

/// Persistent coglet state (the coglet itself keeps zero heap state).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    #[serde(default)]
    pub last_corpus_rev: Option<String>,
    #[serde(default)]
    pub next_maintenance_ms: u64,
    #[serde(default)]
    pub last_step: u64,
    /// Highest `logical_time` seen; used to stamp deterministic maintenance deadlines.
    #[serde(default)]
    pub last_logical_ms: u64,
    /// Open maintenance timer id (at most one outstanding).
    #[serde(default)]
    pub pending_timer: Option<String>,
    /// Monotonic counter for deterministic id derivation.
    #[serde(default)]
    pub counter: u64,
    /// Hashes of consolidation / gap keys already reported (no repeat churn), oldest first.
    /// Bounded to [`MAX_REPORTED`] entries (newest kept) so `index/meta.json` stays under its cap.
    #[serde(default)]
    pub reported: Vec<String>,
    /// Progress through the duplicate pairs; absent while there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dup_pass: Option<DupPass>,
}

/// One pass over the sorted duplicate pairs. It restarts only when the set of pairs changes, so an
/// unchanged corpus stops proposing however many pairs it has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DupPass {
    /// Digest of the pair set this pass covers.
    pub digest: String,
    /// Pairs still to visit.
    pub left: u64,
    /// Last pair visited; the pass, or the next one, resumes after it.
    pub after: Option<(String, String)>,
}

impl Meta {
    pub fn is_reported(&self, key: &str) -> bool {
        self.reported.contains(&key_hash(key))
    }

    /// Records `key` as reported. Returns `true` when it was not already reported.
    ///
    /// Keys are stored as fixed-width FNV-1a hashes, so arbitrary-length query / path keys cannot
    /// grow the document; the oldest hashes are evicted beyond [`MAX_REPORTED`].
    pub fn mark_reported(&mut self, key: &str) -> bool {
        let h = key_hash(key);
        if self.reported.contains(&h) {
            return false;
        }
        self.reported.push(h);
        if self.reported.len() > MAX_REPORTED {
            let dups = self.reported.iter().filter(|h| is_dup_hash(h)).count();
            let evict_dup = dups > MAX_REPORTED / 2;
            if let Some(i) = self
                .reported
                .iter()
                .position(|h| is_dup_hash(h) == evict_dup)
            {
                self.reported.remove(i);
            }
        }
        true
    }
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv1a(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Fixed-width FNV-1a 64-bit hash of a report key; duplicate-pair keys are marked with a `d`.
fn key_hash(key: &str) -> String {
    let mark = if key.starts_with("dup:") { "d" } else { "" };
    format!("{mark}{:016x}", fnv1a(FNV_OFFSET, key.as_bytes()))
}

fn is_dup_hash(hash: &str) -> bool {
    hash.len() == 17
}

/// Identifies a sorted set of duplicate pairs.
pub(crate) fn pairs_digest(pairs: &[(&str, &str)]) -> String {
    let h = pairs.iter().fold(FNV_OFFSET, |h, (x, y)| {
        [x, "|", y, "\n"]
            .iter()
            .fold(h, |h, s| fnv1a(h, s.as_bytes()))
    });
    format!("{h:016x}")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub total_active: u64,
    pub categories: BTreeMap<String, u64>,
    pub degraded: u64,
    pub quarantined: u64,
}

/// Bucket that aggregates categories beyond [`MAX_SUMMARY_CATEGORIES`] in the summary.
pub const OTHER_CATEGORY: &str = "_other";
/// Largest number of named categories kept in `index/summary.json`; the rest fold into `_other`,
/// so the summary can never exceed its 1 KiB ceiling however many categories exist.
pub const MAX_SUMMARY_CATEGORIES: usize = 16;

impl Summary {
    /// Keeps the `MAX_SUMMARY_CATEGORIES` largest categories (ties: lexicographic) and folds the
    /// rest into [`OTHER_CATEGORY`].
    pub(crate) fn cap_categories(&mut self) {
        if self.categories.len() <= MAX_SUMMARY_CATEGORIES {
            return;
        }
        let mut ranked: Vec<(String, u64)> =
            std::mem::take(&mut self.categories).into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut other = 0u64;
        for (i, (name, n)) in ranked.into_iter().enumerate() {
            if i < MAX_SUMMARY_CATEGORIES - 1 {
                self.categories.insert(name, n);
            } else {
                other += n;
            }
        }
        self.categories.insert(OTHER_CATEGORY.to_owned(), other);
    }
}

/// Compact catalog entry (Tier 1): deliberately no `params_schema`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    pub path: String,
    pub canonical_path: String,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub kind: SkillKind,
    pub status: SkillStatus,
    pub revision: u64,
    pub adapter_kinds: Vec<String>,
    pub required_capabilities: Vec<String>,
    pub domain_tags: Vec<String>,
    pub negative_exclusions: Vec<String>,
    pub optional_ops: Vec<String>,
    pub weight_ppm: i64,
    pub lifetime_runs: u64,
}

impl CatalogEntry {
    pub(crate) fn from_record(r: &SkillRecord, stats: Option<&SkillStats>) -> Self {
        Self {
            path: r.path.clone(),
            canonical_path: r.canonical_path.clone(),
            title: r.title.clone(),
            description: r.description.clone(),
            tags: r.tags.clone(),
            kind: r.kind,
            status: r.status,
            revision: r.revision,
            adapter_kinds: r.scope.adapter_kinds.clone(),
            required_capabilities: r.scope.required_capabilities.clone(),
            domain_tags: r.scope.domain_tags.clone(),
            negative_exclusions: r.scope.negative_exclusions.clone(),
            optional_ops: r.optional_ops.clone(),
            weight_ppm: stats.map_or(0, |s| s.weight_ppm),
            lifetime_runs: stats.map_or(0, |s| s.lifetime_runs),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryShard {
    pub entries: Vec<CatalogEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DepGraph(pub BTreeMap<String, Vec<String>>);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Redirects(pub BTreeMap<String, String>);

/// Buffered, flushable counters (single file `index/telemetry.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Telemetry {
    #[serde(default)]
    pub search_hits: BTreeMap<String, u64>,
    #[serde(default)]
    pub read_count: BTreeMap<String, u64>,
    #[serde(default)]
    pub query_misses: BTreeMap<String, u64>,
    /// `"a|b"` (sorted pair) -> co-usage count.
    #[serde(default)]
    pub co_usage: BTreeMap<String, u64>,
}

impl Telemetry {
    pub fn is_empty(&self) -> bool {
        self.search_hits.is_empty()
            && self.read_count.is_empty()
            && self.query_misses.is_empty()
            && self.co_usage.is_empty()
    }

    pub fn apply(&mut self, d: &QueryTelemetryDelta) {
        for p in &d.search_hits {
            *self.search_hits.entry(p.clone()).or_default() += 1;
        }
        for p in &d.reads {
            *self.read_count.entry(p.clone()).or_default() += 1;
        }
        if let Some(q) = &d.miss {
            *self.query_misses.entry(q.clone()).or_default() += 1;
        }
        // Co-usage: every unordered pair of distinct paths read/hit together in one query.
        let mut together: Vec<&String> = d.reads.iter().collect();
        together.sort();
        together.dedup();
        together.truncate(MAX_CO_USAGE_PATHS);
        for i in 0..together.len() {
            for j in (i + 1)..together.len() {
                let key = format!("{}|{}", together[i], together[j]);
                *self.co_usage.entry(key).or_default() += 1;
            }
        }
    }

    /// Keeps the buffer bounded: when over budget, drop the lowest-count miss/co-usage keys.
    fn trim_to_budget(&mut self) {
        let size = |t: &Self| serde_json::to_vec(t).map_or(usize::MAX, |b| b.len());
        let mut len = size(self);
        if len <= MAX_TELEMETRY_BYTES {
            return;
        }
        // Sorted once: re-serializing per removed key would exhaust a step on a large batch.
        let mut victims: Vec<(u64, u8, String)> = self
            .query_misses
            .iter()
            .map(|(k, v)| (*v, 0u8, k.clone()))
            .chain(self.co_usage.iter().map(|(k, v)| (*v, 1u8, k.clone())))
            .collect();
        victims.sort_unstable();
        for (count, map, key) in victims {
            if len <= MAX_TELEMETRY_BYTES {
                // The running length can be off by a comma; confirm before stopping.
                len = size(self);
                if len <= MAX_TELEMETRY_BYTES {
                    return;
                }
            }
            // `"key":count,`
            let entry = serde_json::to_vec(&key).map_or(0, |b| b.len()) + count.to_string().len();
            len = len.saturating_sub(entry + 2);
            if map == 0 {
                self.query_misses.remove(&key);
            } else {
                self.co_usage.remove(&key);
            }
        }
        if size(self) > MAX_TELEMETRY_BYTES {
            self.search_hits.clear();
            self.read_count.clear();
        }
    }
}

/// What a pure query observed; the coglet folds it into `index/telemetry.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryTelemetryDelta {
    pub search_hits: Vec<String>,
    pub reads: Vec<String>,
    pub miss: Option<String>,
}

// ---------------------------------------------------------------- requests / replies

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    /// Segment-aligned path prefix (`git`, `git/pr`); never a raw substring.
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub limit: u8,
    #[serde(default)]
    pub adapter_kind: Option<String>,
    #[serde(default)]
    pub advertised_ops: Vec<String>,
    #[serde(default)]
    pub domain_tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub entry: CatalogEntry,
    pub score: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadReply {
    pub requested: String,
    pub resolved_via_alias: Option<String>,
    pub record: SkillRecord,
    pub stats: Option<SkillStats>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedDeps {
    pub root: String,
    /// Dependency closure in deterministic discovery order (excluding the root).
    pub deps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSkill {
    pub record: SkillRecord,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackManifest {
    pub pack_id: String,
    pub skills: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub path: String,
    pub revision: u64,
    pub episode: u64,
    pub call_seq: u64,
    pub success: bool,
    pub aborted: bool,
    pub score_permille: i32,
    pub duration_ms: u64,
    pub error_kind: Option<String>,
    pub step: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutcomeResult {
    Applied {
        health_before: HealthStatus,
        health_after: HealthStatus,
    },
    Duplicate,
    StaleRevision {
        actual: u64,
    },
    UnknownSkill,
}

// ---------------------------------------------------------------- helpers

pub(crate) fn read_json<S: ReadOnlySkillStore + ?Sized, T: serde::de::DeserializeOwned>(
    store: &mut S,
    path: &str,
    max: usize,
    what: &'static str,
) -> Result<Option<T>, EngineError> {
    match store.get(path)? {
        None => Ok(None),
        Some(bytes) => Ok(Some(decode_json::<T>(&bytes, max, what)?)),
    }
}

pub(crate) fn write_json<S: SkillStore + ?Sized, T: Serialize>(
    store: &mut S,
    path: &str,
    value: &T,
    max: usize,
    what: &'static str,
) -> Result<(), EngineError> {
    let bytes = serde_json::to_vec(value).map_err(|e| ModelError::Json(e.to_string()))?;
    if bytes.len() > max {
        return Err(EngineError::TooLarge(what));
    }
    store.put(path, &bytes)?;
    Ok(())
}

pub fn load_meta<S: ReadOnlySkillStore + ?Sized>(store: &mut S) -> Result<Meta, EngineError> {
    Ok(read_json(store, META_PATH, MAX_META_BYTES, "meta")?.unwrap_or_default())
}

pub fn save_meta<S: SkillStore + ?Sized>(store: &mut S, meta: &Meta) -> Result<(), EngineError> {
    write_json(store, META_PATH, meta, MAX_META_BYTES, "meta")
}

pub fn load_telemetry<S: ReadOnlySkillStore + ?Sized>(
    store: &mut S,
) -> Result<Telemetry, EngineError> {
    Ok(read_json(store, TELEMETRY_PATH, MAX_TELEMETRY_BYTES, "telemetry")?.unwrap_or_default())
}

pub fn save_telemetry<S: SkillStore + ?Sized>(
    store: &mut S,
    t: &mut Telemetry,
) -> Result<(), EngineError> {
    t.trim_to_budget();
    write_json(store, TELEMETRY_PATH, t, MAX_TELEMETRY_BYTES, "telemetry")
}

pub(crate) fn load_redirects<S: ReadOnlySkillStore + ?Sized>(
    store: &mut S,
) -> Result<Redirects, EngineError> {
    Ok(read_json(store, REDIRECTS_PATH, MAX_REDIRECT_BYTES, "redirects")?.unwrap_or_default())
}

pub(crate) fn load_dep_graph<S: ReadOnlySkillStore + ?Sized>(
    store: &mut S,
) -> Result<DepGraph, EngineError> {
    Ok(read_json(store, DEP_GRAPH_PATH, MAX_DEP_GRAPH_BYTES, "dep_graph")?.unwrap_or_default())
}

/// Does `prefix` address `canonical` on a segment boundary (`git` matches `git/pr/x`, not `github/x`)?
pub fn prefix_matches(prefix: &str, canonical: &str) -> bool {
    let prefix = prefix.trim_matches('/');
    if prefix.is_empty() {
        return true;
    }
    canonical == prefix || canonical.starts_with(&format!("{prefix}/"))
}

/// MemCryst-style integer boost: `base * (PPM + weight/2) / PPM`, plus a <= 5% usage tie-break.
pub(crate) fn ranked_score(base: u64, weight_ppm: i64, lifetime_runs: u64) -> u64 {
    let factor = (PPM + weight_ppm.clamp(-PPM, PPM) / 2) as u128;
    let boosted = (u128::from(base) * factor / PPM as u128) as u64;
    let usage_bonus = boosted / 20 * lifetime_runs.min(100) / 100;
    boosted.saturating_add(usage_bonus)
}

/// Weight of one stats record, matching `coglet_memory::influence` damping.
pub fn weight_ppm_of(count: i64, sum_permille: i64) -> i64 {
    sum_permille * 1000 / (count + PRIOR_OUTCOMES)
}
