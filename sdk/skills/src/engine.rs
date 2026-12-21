//! Pure, deterministic skills engine over a path-addressed [`SkillStore`].
//!
//! Queries (`summary`, `search`, `read`, `resolve_deps`) take a read-only store and return a reply plus a
//! [`QueryTelemetryDelta`]; they never write. Mutations (`put_skill`, `deprecate_skill`, `import_pack`,
//! `rename_or_merge`, `record_outcome`) take a mutable store and keep the derived indexes in step.

use std::collections::{BTreeMap, BTreeSet};

use coglet_memory::influence::{PPM, PRIOR_OUTCOMES};
use serde::{Deserialize, Serialize};

use crate::model::{
    HealthStatus, ModelError, SkillKind, SkillPath, SkillRecord, SkillStats, SkillStatus,
    decode_json,
};
use crate::store::{ReadOnlySkillStore, SkillStore, StoreError};

pub const MAX_SUMMARY_BYTES: usize = 1024;
pub const MAX_DEP_GRAPH_BYTES: usize = 64 * 1024;
pub const MAX_TELEMETRY_BYTES: usize = 32 * 1024;
pub const MAX_CATEGORY_BYTES: usize = 48 * 1024;
pub const MAX_REDIRECT_BYTES: usize = 16 * 1024;
pub const MAX_META_BYTES: usize = 4 * 1024;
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
    /// Consolidation / gap keys already reported (no repeat churn).
    #[serde(default)]
    pub reported: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub total_active: u64,
    pub categories: BTreeMap<String, u64>,
    pub degraded: u64,
    pub quarantined: u64,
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
    fn from_record(r: &SkillRecord, stats: Option<&SkillStats>) -> Self {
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
        for i in 0..together.len() {
            for j in (i + 1)..together.len() {
                let key = format!("{}|{}", together[i], together[j]);
                *self.co_usage.entry(key).or_default() += 1;
            }
        }
    }

    /// Keeps the buffer bounded: when over budget, drop the lowest-count miss/co-usage keys.
    fn trim_to_budget(&mut self) {
        for _ in 0..10_000 {
            let len = serde_json::to_vec(self).map_or(usize::MAX, |b| b.len());
            if len <= MAX_TELEMETRY_BYTES {
                return;
            }
            let victim = self
                .query_misses
                .iter()
                .map(|(k, v)| (*v, 0u8, k.clone()))
                .chain(self.co_usage.iter().map(|(k, v)| (*v, 1u8, k.clone())))
                .min();
            match victim {
                Some((_, 0, k)) => {
                    self.query_misses.remove(&k);
                }
                Some((_, _, k)) => {
                    self.co_usage.remove(&k);
                }
                None => {
                    self.search_hits.clear();
                    self.read_count.clear();
                }
            }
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

fn read_json<S: ReadOnlySkillStore + ?Sized, T: serde::de::DeserializeOwned>(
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

fn write_json<S: SkillStore + ?Sized, T: Serialize>(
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

fn load_redirects<S: ReadOnlySkillStore + ?Sized>(store: &mut S) -> Result<Redirects, EngineError> {
    Ok(read_json(store, REDIRECTS_PATH, MAX_REDIRECT_BYTES, "redirects")?.unwrap_or_default())
}

fn load_dep_graph<S: ReadOnlySkillStore + ?Sized>(store: &mut S) -> Result<DepGraph, EngineError> {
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

fn tokens(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Integer relevance (no floats): token overlap with weights per field.
fn relevance(query: &BTreeSet<String>, e: &CatalogEntry) -> u64 {
    if query.is_empty() {
        return 1;
    }
    let title = tokens(&e.title);
    let desc = tokens(&e.description);
    let path = tokens(&e.canonical_path);
    let tags: BTreeSet<String> = e
        .tags
        .iter()
        .chain(&e.domain_tags)
        .flat_map(|t| tokens(t))
        .collect();
    let mut score = 0u64;
    for q in query {
        if title.contains(q) {
            score += 40;
        }
        if path.contains(q) {
            score += 30;
        }
        if tags.contains(q) {
            score += 25;
        }
        if desc.contains(q) {
            score += 10;
        }
    }
    score * 100
}

/// MemCryst-style integer boost: `base * (PPM + weight/2) / PPM`, plus a <= 5% usage tie-break.
fn ranked_score(base: u64, weight_ppm: i64, lifetime_runs: u64) -> u64 {
    let factor = (PPM + weight_ppm.clamp(-PPM, PPM) / 2) as u128;
    let boosted = (u128::from(base) * factor / PPM as u128) as u64;
    let usage_bonus = boosted / 20 * lifetime_runs.min(100) / 100;
    boosted.saturating_add(usage_bonus)
}

/// Weight of one stats record, matching `coglet_memory::influence` damping.
pub fn weight_ppm_of(count: i64, sum_permille: i64) -> i64 {
    sum_permille * 1000 / (count + PRIOR_OUTCOMES)
}

// ---------------------------------------------------------------- engine

/// Stateless facade: all state is in the store.
#[derive(Clone, Copy, Debug, Default)]
pub struct SkillsEngine;

impl SkillsEngine {
    pub fn new() -> Self {
        Self
    }

    // ------------------------------------------------------------ record access

    /// Effective record for a request path: `local/<c>` shadows `<c>` when active.
    fn load_record_file<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        sp: &SkillPath,
    ) -> Result<Option<SkillRecord>, EngineError> {
        match store.get(&sp.record_file())? {
            None => Ok(None),
            Some(bytes) => Ok(Some(SkillRecord::decode(&bytes)?)),
        }
    }

    /// Resolve the effective record of `canonical` (local override first, if live).
    pub fn effective<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        canonical: &str,
    ) -> Result<Option<SkillRecord>, EngineError> {
        let sp = SkillPath::canonical(canonical)?;
        if let Some(local) = self.load_record_file(store, &sp.as_local())? {
            if local.status.is_live() {
                return Ok(Some(local));
            }
        }
        Ok(self
            .load_record_file(store, &sp)?
            .filter(|r| r.status.is_live()))
    }

    fn load_stats<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        sp: &SkillPath,
    ) -> Result<Option<SkillStats>, EngineError> {
        match store.get(&sp.stats_file())? {
            None => Ok(None),
            Some(b) => Ok(Some(SkillStats::decode(&b)?)),
        }
    }

    /// All canonical paths with any record file (base or local), via the category indexes.
    fn category_entries<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        cat: &str,
    ) -> Result<Vec<CatalogEntry>, EngineError> {
        let mut out = Vec::new();
        let mut n = 0usize;
        loop {
            let path = if n == 0 {
                format!("index/categories/{cat}.json")
            } else {
                format!("index/categories/{cat}.{n:03}.json")
            };
            let Some(shard) =
                read_json::<_, CategoryShard>(store, &path, MAX_CATEGORY_BYTES, "category")?
            else {
                break;
            };
            out.extend(shard.entries);
            n += 1;
        }
        Ok(out)
    }

    fn category_list<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
    ) -> Result<Vec<String>, EngineError> {
        Ok(read_json::<_, Vec<String>>(
            store,
            "index/categories.json",
            MAX_SUMMARY_BYTES * 4,
            "categories",
        )?
        .unwrap_or_default())
    }

    // ------------------------------------------------------------ queries

    pub fn summary<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
    ) -> Result<(Summary, QueryTelemetryDelta), EngineError> {
        let s = read_json::<_, Summary>(store, SUMMARY_PATH, MAX_SUMMARY_BYTES, "summary")?
            .unwrap_or_default();
        Ok((s, QueryTelemetryDelta::default()))
    }

    pub fn search<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        req: &SearchRequest,
    ) -> Result<(Vec<SearchHit>, QueryTelemetryDelta), EngineError> {
        let limit = if req.limit == 0 {
            8
        } else {
            usize::from(req.limit).min(MAX_SEARCH_LIMIT)
        };
        if let Some(p) = &req.prefix {
            // Prefix must be 1..=3 valid lowercase segments (it is segment aligned, never a substring).
            let t = p.trim_matches('/');
            if t.is_empty()
                || t.split('/').count() > 3
                || !t.split('/').all(|s| {
                    !s.is_empty()
                        && s.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
                        })
                })
            {
                return Err(EngineError::Invalid(format!("bad prefix `{p}`")));
            }
        }
        let query = tokens(&req.query);
        // Route by the prefix's first segment to touch only one category index.
        let cats: Vec<String> = match &req.prefix {
            Some(p) => vec![
                p.trim_matches('/')
                    .split('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            ],
            None => self.category_list(store)?,
        };
        // canonical -> best visible entry (local shadows base when active).
        let mut visible: BTreeMap<String, CatalogEntry> = BTreeMap::new();
        for cat in cats {
            for e in self.category_entries(store, &cat)? {
                if !e.status.is_live() {
                    continue;
                }
                let is_local = e.path.starts_with("local/");
                match visible.get(&e.canonical_path) {
                    Some(prev) if prev.path.starts_with("local/") && !is_local => {}
                    _ => {
                        visible.insert(e.canonical_path.clone(), e);
                    }
                }
            }
        }
        let mut hits = Vec::new();
        for (canonical, e) in visible {
            if let Some(p) = &req.prefix {
                if !prefix_matches(p, &canonical) {
                    continue;
                }
            }
            if let Some(kind) = &req.adapter_kind {
                if !e.adapter_kinds.is_empty() && !e.adapter_kinds.contains(kind) {
                    continue;
                }
            }
            if e.required_capabilities
                .iter()
                .any(|c| !req.advertised_ops.contains(c))
            {
                continue;
            }
            if e.negative_exclusions
                .iter()
                .any(|x| req.domain_tags.contains(x))
            {
                continue;
            }
            let base = relevance(&query, &e);
            if !query.is_empty() && base == 0 {
                continue;
            }
            let domain_bonus = e
                .domain_tags
                .iter()
                .filter(|t| req.domain_tags.contains(t))
                .count() as u64
                * 500;
            let score = ranked_score(base + domain_bonus, e.weight_ppm, e.lifetime_runs);
            hits.push(SearchHit { entry: e, score });
        }
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.entry.canonical_path.cmp(&b.entry.canonical_path))
        });
        hits.truncate(limit);
        let mut delta = QueryTelemetryDelta::default();
        if hits.is_empty() {
            delta.miss = Some(req.query.to_ascii_lowercase().chars().take(96).collect());
        } else {
            delta.search_hits = hits
                .iter()
                .map(|h| h.entry.canonical_path.clone())
                .collect();
        }
        Ok((hits, delta))
    }

    /// Single-hop alias resolution, then `local/` override, then stats.
    pub fn read<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw_path: &str,
    ) -> Result<(ReadReply, QueryTelemetryDelta), EngineError> {
        let requested = SkillPath::parse(raw_path)?;
        let mut canonical = requested.canonical_path().to_owned();
        let mut via = None;
        let redirects = load_redirects(store)?;
        if let Some(target) = redirects.0.get(&canonical) {
            via = Some(canonical.clone());
            canonical = target.clone();
        }
        let sp = SkillPath::canonical(&canonical)?;
        let record = if requested.is_local() && via.is_none() {
            self.load_record_file(store, &sp.as_local())?
                .filter(|r| r.status.is_live())
        } else {
            self.effective(store, &canonical)?
        };
        let record = record.ok_or_else(|| EngineError::NotFound(raw_path.to_owned()))?;
        let stats = self.load_stats(store, &record.skill_path()?)?;
        let delta = QueryTelemetryDelta {
            reads: vec![record.canonical_path.clone()],
            ..Default::default()
        };
        Ok((
            ReadReply {
                requested: raw_path.to_owned(),
                resolved_via_alias: via,
                record,
                stats,
            },
            delta,
        ))
    }

    /// Dependency closure of `raw_path` (depth <= 4, <= 8 unique deps, cycle-safe, override-aware).
    pub fn resolve_deps<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw_path: &str,
    ) -> Result<(ResolvedDeps, QueryTelemetryDelta), EngineError> {
        let sp = SkillPath::parse(raw_path)?;
        let redirects = load_redirects(store)?;
        let root_c = redirects
            .0
            .get(sp.canonical_path())
            .cloned()
            .unwrap_or_else(|| sp.canonical_path().to_owned());
        let root = self
            .effective(store, &root_c)?
            .ok_or_else(|| EngineError::NotFound(raw_path.to_owned()))?;
        let mut visited: BTreeSet<String> = BTreeSet::from([root.canonical_path.clone()]);
        let mut order = Vec::new();
        let mut frontier = vec![root];
        for _depth in 0..MAX_DEP_DEPTH {
            let mut next = Vec::new();
            for rec in frontier {
                for d in &rec.deps {
                    let d = redirects.0.get(d).cloned().unwrap_or_else(|| d.clone());
                    if !visited.insert(d.clone()) {
                        continue;
                    }
                    if order.len() >= MAX_RESOLVED_DEPS {
                        return Err(EngineError::DepGraph(format!(
                            "more than {MAX_RESOLVED_DEPS} unique dependencies"
                        )));
                    }
                    let child = self
                        .effective(store, &d)?
                        .ok_or_else(|| EngineError::NotFound(d.clone()))?;
                    order.push(d);
                    next.push(child);
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        let reads = order.clone();
        Ok((
            ResolvedDeps {
                root: raw_path.to_owned(),
                deps: order,
            },
            QueryTelemetryDelta {
                reads,
                ..Default::default()
            },
        ))
    }

    // ------------------------------------------------------------ index maintenance

    /// Rebuilds `index/categories/*`, `index/summary.json` for the categories in `touched`.
    fn reindex<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        touched: &BTreeSet<String>,
        known_paths: &BTreeSet<String>,
    ) -> Result<(), EngineError> {
        // Entries of every known canonical path in the touched categories.
        let mut by_cat: BTreeMap<String, Vec<CatalogEntry>> = BTreeMap::new();
        for canonical in known_paths {
            let sp = SkillPath::canonical(canonical)?;
            if !touched.contains(sp.category()) {
                continue;
            }
            for variant in [sp.clone(), sp.as_local()] {
                if let Some(rec) = self.load_record_file(store, &variant)? {
                    let stats = self.load_stats(store, &variant)?;
                    by_cat
                        .entry(sp.category().to_owned())
                        .or_default()
                        .push(CatalogEntry::from_record(&rec, stats.as_ref()));
                }
            }
        }
        let mut cats = self.category_list(store)?;
        for cat in touched {
            let entries = by_cat.remove(cat).unwrap_or_default();
            // Clear old shards then write fresh ones, each <= MAX_CATEGORY_BYTES.
            let mut n = 0usize;
            loop {
                let path = shard_path(cat, n);
                if store.get(&path)?.is_none() {
                    break;
                }
                store.remove(&path)?;
                n += 1;
            }
            let mut shards: Vec<CategoryShard> = vec![CategoryShard::default()];
            for e in entries {
                let cur = shards.last_mut().expect("non-empty");
                cur.entries.push(e);
                let len = serde_json::to_vec(cur)
                    .map_err(|e| ModelError::Json(e.to_string()))?
                    .len();
                if len > MAX_CATEGORY_BYTES && cur.entries.len() > 1 {
                    let spill = cur.entries.pop().expect("len>1");
                    shards.push(CategoryShard {
                        entries: vec![spill],
                    });
                }
            }
            if shards.len() == 1 && shards[0].entries.is_empty() {
                cats.retain(|c| c != cat);
                continue;
            }
            for (i, shard) in shards.iter().enumerate() {
                write_json(
                    store,
                    &shard_path(cat, i),
                    shard,
                    MAX_CATEGORY_BYTES,
                    "category",
                )?;
            }
            if !cats.contains(cat) {
                cats.push(cat.clone());
            }
        }
        cats.sort();
        write_json(
            store,
            "index/categories.json",
            &cats,
            MAX_SUMMARY_BYTES * 4,
            "categories",
        )?;
        self.rebuild_summary(store, &cats)?;
        Ok(())
    }

    fn rebuild_summary<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        cats: &[String],
    ) -> Result<(), EngineError> {
        // Unique active canonical paths: a live local override and its base count once.
        let mut seen: BTreeMap<String, CatalogEntry> = BTreeMap::new();
        for cat in cats {
            for e in self.category_entries(store, cat)? {
                if !e.status.is_live() && e.status != SkillStatus::Quarantined {
                    continue;
                }
                let local = e.path.starts_with("local/");
                match seen.get(&e.canonical_path) {
                    Some(prev) if prev.path.starts_with("local/") && !local => {}
                    _ => {
                        seen.insert(e.canonical_path.clone(), e);
                    }
                }
            }
        }
        let mut s = Summary::default();
        for (canonical, e) in &seen {
            match e.status {
                SkillStatus::Quarantined => s.quarantined += 1,
                SkillStatus::Degraded => {
                    s.degraded += 1;
                    s.total_active += 1;
                    *s.categories.entry(top(canonical)).or_default() += 1;
                }
                _ => {
                    s.total_active += 1;
                    *s.categories.entry(top(canonical)).or_default() += 1;
                }
            }
        }
        write_json(store, SUMMARY_PATH, &s, MAX_SUMMARY_BYTES, "summary")
    }

    fn known_paths<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
    ) -> Result<BTreeSet<String>, EngineError> {
        let mut all = BTreeSet::new();
        for cat in self.category_list(store)? {
            for e in self.category_entries(store, &cat)? {
                all.insert(e.canonical_path);
            }
        }
        Ok(all)
    }

    // ------------------------------------------------------------ dependency graph

    /// Effective (override-resolved) children of `canonical` given a proposed `incoming` record.
    fn effective_deps<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        canonical: &str,
        incoming: Option<&SkillRecord>,
        masked: Option<&str>,
    ) -> Result<Vec<String>, EngineError> {
        if let Some(inc) = incoming {
            if inc.canonical_path == canonical && inc.status.is_live() {
                return Ok(inc.deps.clone());
            }
        }
        if masked == Some(canonical) {
            // The local override is being removed: fall back to the base record.
            let sp = SkillPath::canonical(canonical)?;
            return Ok(self
                .load_record_file(store, &sp)?
                .filter(|r| r.status.is_live())
                .map(|r| r.deps)
                .unwrap_or_default());
        }
        Ok(self
            .effective(store, canonical)?
            .map(|r| r.deps)
            .unwrap_or_default())
    }

    /// Validates acyclicity and depth <= 4 over every chain that touches `root`, in both directions.
    fn check_dep_graph<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        root: &str,
        incoming: Option<&SkillRecord>,
        masked: Option<&str>,
    ) -> Result<(), EngineError> {
        let graph = load_dep_graph(store)?;
        let children = |this: &Self, store: &mut S, c: &str| -> Result<Vec<String>, EngineError> {
            if c == root {
                return this.effective_deps(store, c, incoming, masked);
            }
            Ok(graph.0.get(c).cloned().unwrap_or_default())
        };
        // Longest chain below `root` (outgoing) with cycle detection back to `root`.
        fn down(
            node: &str,
            depth: usize,
            stack: &mut Vec<String>,
            graph: &DepGraph,
            root_children: &[String],
            root: &str,
        ) -> Result<usize, EngineError> {
            if depth > MAX_DEP_DEPTH {
                return Err(EngineError::DepGraph(format!(
                    "depth exceeds {MAX_DEP_DEPTH} below `{root}`"
                )));
            }
            let kids: Vec<String> = if node == root {
                root_children.to_vec()
            } else {
                graph.0.get(node).cloned().unwrap_or_default()
            };
            let mut deepest = depth;
            for k in kids {
                if k == root || stack.contains(&k) {
                    return Err(EngineError::DepGraph(format!("cycle through `{k}`")));
                }
                stack.push(k.clone());
                let d = down(&k, depth + 1, stack, graph, root_children, root)?;
                stack.pop();
                deepest = deepest.max(d);
            }
            Ok(deepest)
        }
        let root_children = children(self, store, root)?;
        let mut stack = vec![root.to_owned()];
        let below = down(root, 0, &mut stack, &graph, &root_children, root)?;
        // Longest chain above `root` (incoming): ancestors whose recorded children contain `root`.
        fn up(
            node: &str,
            graph: &DepGraph,
            depth: usize,
            stack: &mut Vec<String>,
        ) -> Result<usize, EngineError> {
            let mut deepest = depth;
            for (parent, kids) in &graph.0 {
                if kids.iter().any(|k| k == node) {
                    if stack.contains(parent) {
                        return Err(EngineError::DepGraph(format!("cycle through `{parent}`")));
                    }
                    stack.push(parent.clone());
                    deepest = deepest.max(up(parent, graph, depth + 1, stack)?);
                    stack.pop();
                }
            }
            Ok(deepest)
        }
        let mut ustack = vec![root.to_owned()];
        let above = up(root, &graph, 0, &mut ustack)?;
        if above + below > MAX_DEP_DEPTH {
            return Err(EngineError::DepGraph(format!(
                "chain depth {} through `{root}` exceeds {MAX_DEP_DEPTH}",
                above + below
            )));
        }
        Ok(())
    }

    fn store_dep_edges<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        canonical: &str,
    ) -> Result<(), EngineError> {
        let mut g = load_dep_graph(store)?;
        match self.effective(store, canonical)? {
            Some(rec) if !rec.deps.is_empty() => {
                g.0.insert(canonical.to_owned(), rec.deps);
            }
            _ => {
                g.0.remove(canonical);
            }
        }
        write_json(store, DEP_GRAPH_PATH, &g, MAX_DEP_GRAPH_BYTES, "dep_graph")
    }

    // ------------------------------------------------------------ mutations

    /// Write one skill with optimistic revision control. `expected_revision = None` means create.
    pub fn put_skill<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        record: SkillRecord,
        expected_revision: Option<u64>,
    ) -> Result<SkillRecord, EngineError> {
        record.validate()?;
        let sp = record.skill_path()?;
        let current = self.load_record_file(store, &sp)?;
        let actual = current.as_ref().map(|r| r.revision);
        if expected_revision != actual {
            return Err(EngineError::RevisionConflict {
                expected: expected_revision,
                actual,
            });
        }
        let want = actual.map_or(1, |r| r + 1);
        if record.revision != want {
            return Err(EngineError::Invalid(format!(
                "revision must be {want}, got {}",
                record.revision
            )));
        }
        self.check_dep_graph(store, sp.canonical_path(), Some(&record), None)?;
        store.put(&sp.record_file(), &record.encode()?)?;
        self.store_dep_edges(store, sp.canonical_path())?;
        let known = self.known_with(store, sp.canonical_path())?;
        self.reindex(store, &BTreeSet::from([sp.category().to_owned()]), &known)?;
        Ok(record)
    }

    fn known_with<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        canonical: &str,
    ) -> Result<BTreeSet<String>, EngineError> {
        let mut k = self.known_paths(store)?;
        k.insert(canonical.to_owned());
        Ok(k)
    }

    /// Deprecate a skill. Deprecating `local/<c>` restores the base `<c>`, re-validating its deps.
    pub fn deprecate_skill<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw_path: &str,
    ) -> Result<(), EngineError> {
        let sp = SkillPath::parse(raw_path)?;
        let mut rec = self
            .load_record_file(store, &sp)?
            .ok_or_else(|| EngineError::NotFound(raw_path.to_owned()))?;
        if sp.is_local() {
            // Base deps become effective again: they must still satisfy depth/acyclicity.
            self.check_dep_graph(store, sp.canonical_path(), None, Some(sp.canonical_path()))?;
        }
        rec.status = SkillStatus::Deprecated;
        rec.revision += 1;
        store.put(&sp.record_file(), &rec.encode()?)?;
        self.store_dep_edges(store, sp.canonical_path())?;
        let known = self.known_with(store, sp.canonical_path())?;
        self.reindex(store, &BTreeSet::from([sp.category().to_owned()]), &known)
    }

    /// Import a signed-off pack: every record is validated first, then all writes happen.
    pub fn import_pack<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        pack_id: &str,
        records: Vec<SkillRecord>,
    ) -> Result<usize, EngineError> {
        if pack_id.is_empty() || pack_id.len() > 64 {
            return Err(EngineError::Invalid("pack_id length".into()));
        }
        let mut seen = BTreeSet::new();
        for r in &records {
            r.validate()?;
            if r.skill_path()?.is_local() {
                return Err(EngineError::Invalid(
                    "packs may not install local/ skills".into(),
                ));
            }
            if !seen.insert(r.canonical_path.clone()) {
                return Err(EngineError::Invalid(format!(
                    "duplicate {} in pack",
                    r.path
                )));
            }
        }
        // Validate every skill's chain against a projected graph before writing anything.
        let mut graph = load_dep_graph(store)?;
        for r in &records {
            graph.0.insert(r.canonical_path.clone(), r.deps.clone());
        }
        for r in &records {
            check_projected(&graph, &r.canonical_path)?;
        }
        let mut touched = BTreeSet::new();
        let mut names = Vec::new();
        for mut r in records {
            let sp = r.skill_path()?;
            let prev = self.load_record_file(store, &sp)?;
            r.revision = prev.map_or(1, |p| p.revision + 1);
            if !matches!(r.origin, crate::model::SkillOrigin::Pack { .. }) {
                r.origin = crate::model::SkillOrigin::Pack {
                    pack_id: pack_id.to_owned(),
                };
            }
            store.put(&sp.record_file(), &r.encode()?)?;
            touched.insert(sp.category().to_owned());
            names.push(r.canonical_path.clone());
        }
        write_json(
            store,
            DEP_GRAPH_PATH,
            &graph,
            MAX_DEP_GRAPH_BYTES,
            "dep_graph",
        )?;
        write_json(
            store,
            &format!("packs/{pack_id}.json"),
            &PackManifest {
                pack_id: pack_id.to_owned(),
                skills: names.clone(),
            },
            MAX_PACK_BYTES,
            "pack",
        )?;
        let mut known = self.known_paths(store)?;
        known.extend(names.iter().cloned());
        self.reindex(store, &touched, &known)?;
        Ok(names.len())
    }

    /// Rename or merge `old` into `new` with eager path compression of `aliases/redirects.json`.
    pub fn rename_or_merge<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        old: &str,
        new: &str,
    ) -> Result<(), EngineError> {
        crate::model::validate_canonical_path(old)?;
        crate::model::validate_canonical_path(new)?;
        if old == new {
            return Err(EngineError::Alias("old and new are identical".into()));
        }
        let mut r = load_redirects(store)?;
        // `new` itself must not already (transitively) point back to `old`.
        let new_target = r.0.get(new).cloned().unwrap_or_else(|| new.to_owned());
        if new_target == old {
            return Err(EngineError::Alias(format!(
                "cycle: `{new}` already resolves to `{old}`"
            )));
        }
        for target in r.0.values_mut() {
            if target == old {
                *target = new_target.clone();
            }
        }
        r.0.insert(old.to_owned(), new_target);
        r.0.retain(|k, v| k != v);
        write_json(store, REDIRECTS_PATH, &r, MAX_REDIRECT_BYTES, "redirects")
    }

    /// Fold one outcome into `stats/<path>.json` with per-skill monotonic `(episode, call_seq)` dedupe.
    pub fn record_outcome<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        telemetry: &mut Telemetry,
        outcome: &Outcome,
    ) -> Result<OutcomeResult, EngineError> {
        if !(-1000..=1000).contains(&outcome.score_permille) {
            return Err(EngineError::Invalid("score_permille out of range".into()));
        }
        let sp = SkillPath::parse(&outcome.path)?;
        let Some(rec) = self.load_record_file(store, &sp)? else {
            return Ok(OutcomeResult::UnknownSkill);
        };
        if rec.revision != outcome.revision {
            return Ok(OutcomeResult::StaleRevision {
                actual: rec.revision,
            });
        }
        let full = sp.full();
        let mut st = self
            .load_stats(store, &sp)?
            .unwrap_or_else(|| SkillStats::new(&full, rec.revision));
        if st.revision != rec.revision {
            st = SkillStats::new(&full, rec.revision);
        }
        if (outcome.episode, outcome.call_seq) <= (st.last_episode, st.last_call_seq)
            && (st.last_episode, st.last_call_seq) != (0, 0)
        {
            return Ok(OutcomeResult::Duplicate);
        }
        // Flush buffered usage counters for this skill into stats.
        if let Some(n) = telemetry.search_hits.remove(sp.canonical_path()) {
            st.search_hits += n;
        }
        if let Some(n) = telemetry.read_count.remove(sp.canonical_path()) {
            st.read_count += n;
        }
        let before = st.health;
        st.run_count += 1;
        st.lifetime_runs += 1;
        st.last_used_step = outcome.step;
        st.last_episode = outcome.episode;
        st.last_call_seq = outcome.call_seq;
        st.total_score_permille += i64::from(outcome.score_permille);
        st.weight_ppm =
            weight_ppm_of(st.run_count as i64, st.total_score_permille).clamp(-PPM, PPM);
        if outcome.aborted {
            st.aborts += 1;
        } else if outcome.success {
            st.successes += 1;
            st.consecutive_failures = 0;
            st.consecutive_successes += 1;
        } else {
            st.failures += 1;
            st.consecutive_failures += 1;
            st.consecutive_successes = 0;
            st.last_error_kind = outcome.error_kind.clone();
        }
        let judged = st.successes + st.failures;
        st.success_rate_permille = (st.successes * 1000).checked_div(judged).unwrap_or(0) as u32;
        let n = st.run_count;
        st.avg_duration_ms = (st.avg_duration_ms * (n - 1) + outcome.duration_ms) / n;
        st.health = next_health(before, &st, outcome);
        write_json(
            store,
            &sp.stats_file(),
            &st,
            crate::model::MAX_STATS_BYTES,
            "skill stats",
        )?;
        // Mirror health into the record status and catalog when it changed.
        let new_status = match st.health {
            HealthStatus::Healthy => SkillStatus::Active,
            HealthStatus::Degraded => SkillStatus::Degraded,
            HealthStatus::Quarantined => SkillStatus::Quarantined,
            HealthStatus::Stale => SkillStatus::Stale,
        };
        if rec.status != new_status && rec.status != SkillStatus::Deprecated {
            let mut r2 = rec;
            r2.status = new_status;
            store.put(&sp.record_file(), &r2.encode()?)?;
        }
        let known = self.known_with(store, sp.canonical_path())?;
        self.reindex(store, &BTreeSet::from([sp.category().to_owned()]), &known)?;
        Ok(OutcomeResult::Applied {
            health_before: before,
            health_after: st.health,
        })
    }

    /// Flush every buffered usage counter into `stats/*.json` (no health change).
    pub fn flush_telemetry<S: SkillStore + ?Sized>(
        &self,
        store: &mut S,
        telemetry: &mut Telemetry,
    ) -> Result<usize, EngineError> {
        let mut flushed = 0usize;
        let paths: BTreeSet<String> = telemetry
            .search_hits
            .keys()
            .chain(telemetry.read_count.keys())
            .cloned()
            .collect();
        for canonical in paths {
            let Some(rec) = self.effective(store, &canonical)? else {
                telemetry.search_hits.remove(&canonical);
                telemetry.read_count.remove(&canonical);
                continue;
            };
            let sp = rec.skill_path()?;
            let mut st = self
                .load_stats(store, &sp)?
                .unwrap_or_else(|| SkillStats::new(&sp.full(), rec.revision));
            if st.revision != rec.revision {
                st = SkillStats::new(&sp.full(), rec.revision);
            }
            st.search_hits += telemetry.search_hits.remove(&canonical).unwrap_or(0);
            st.read_count += telemetry.read_count.remove(&canonical).unwrap_or(0);
            write_json(
                store,
                &sp.stats_file(),
                &st,
                crate::model::MAX_STATS_BYTES,
                "skill stats",
            )?;
            flushed += 1;
        }
        Ok(flushed)
    }

    /// All effective live records (override-resolved), for maintenance scans.
    pub fn all_effective<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
    ) -> Result<Vec<SkillRecord>, EngineError> {
        let mut out = Vec::new();
        for c in self.known_paths(store)? {
            if let Some(r) = self.effective(store, &c)? {
                out.push(r);
            }
        }
        Ok(out)
    }
}

fn top(canonical: &str) -> String {
    canonical.split('/').next().unwrap_or_default().to_owned()
}

fn shard_path(cat: &str, n: usize) -> String {
    if n == 0 {
        format!("index/categories/{cat}.json")
    } else {
        format!("index/categories/{cat}.{n:03}.json")
    }
}

/// Cycle + depth check on a fully projected graph (used by pack import).
fn check_projected(graph: &DepGraph, root: &str) -> Result<(), EngineError> {
    fn walk(
        graph: &DepGraph,
        node: &str,
        depth: usize,
        stack: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        if depth > MAX_DEP_DEPTH {
            return Err(EngineError::DepGraph(format!(
                "depth exceeds {MAX_DEP_DEPTH}"
            )));
        }
        for k in graph.0.get(node).into_iter().flatten() {
            if stack.contains(k) {
                return Err(EngineError::DepGraph(format!("cycle through `{k}`")));
            }
            stack.push(k.clone());
            walk(graph, k, depth + 1, stack)?;
            stack.pop();
        }
        Ok(())
    }
    walk(graph, root, 0, &mut vec![root.to_owned()])
}

/// Deterministic `Healthy -> Degraded -> Quarantined` transitions with staged recovery.
fn next_health(before: HealthStatus, st: &SkillStats, outcome: &Outcome) -> HealthStatus {
    if outcome.aborted {
        return before;
    }
    if !outcome.success {
        return match before {
            HealthStatus::Quarantined => HealthStatus::Quarantined,
            _ if st.consecutive_failures >= QUARANTINE_AFTER => HealthStatus::Quarantined,
            _ if st.consecutive_failures >= DEGRADE_AFTER => HealthStatus::Degraded,
            other => other,
        };
    }
    // Success: every `RECOVER_AFTER_SUCCESSES` consecutive successes recover one level.
    if st.consecutive_successes == 0 || st.consecutive_successes % RECOVER_AFTER_SUCCESSES != 0 {
        return before;
    }
    match before {
        HealthStatus::Quarantined => HealthStatus::Degraded,
        HealthStatus::Degraded | HealthStatus::Stale => HealthStatus::Healthy,
        HealthStatus::Healthy => HealthStatus::Healthy,
    }
}
