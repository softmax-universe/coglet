//! [`CaosTreeStore`]: a [`SkillStore`] over a CAOS/Git working tree or plain directory.
//!
//! Layout (all relative to `root`): `skills/<cat>/<name>.json`, `local/<cat>/<name>.json`,
//! `stats/**`, `aliases/redirects.json`, and the derived `index/**`. Records are canonical compact JSON,
//! so two hosts that apply the same mutations produce byte-identical trees and Git merges stay
//! line-meaningful.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use coglet_actors::{CohortTag, CorpusRev, OptOut};
use coglet_skills::engine::{
    CatalogEntry, CategoryShard, DEP_GRAPH_PATH, DepGraph, MAX_CATEGORY_BYTES, MAX_DEP_DEPTH,
    MAX_DEP_GRAPH_BYTES, MAX_REDIRECT_BYTES, MAX_SUMMARY_BYTES, MAX_SUMMARY_CATEGORIES,
    OTHER_CATEGORY, REDIRECTS_PATH, Redirects, SUMMARY_PATH,
};
use coglet_skills::model::decode_json;
use coglet_skills::{
    ReadOnlySkillStore, SkillPath, SkillRecord, SkillStats, SkillStatus, SkillStore, SkillsIn,
    SkillsOut, StoreError, Summary, TOMBSTONE_BYTES, TreeChange,
};

use crate::guard::{atomic_write, check_rel, io, read_opt, resolve, walk};

const CATEGORIES_PATH: &str = "index/categories.json";

/// Native [`SkillStore`] rooted at a directory (typically a CAOS/Git working tree).
#[derive(Clone, Debug)]
pub struct CaosTreeStore {
    root: PathBuf,
}

impl CaosTreeStore {
    /// Opens (without creating) the tree at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    // ------------------------------------------------------------------ tree walking

    /// Every regular file under `prefix` (relative paths, UTF-8 byte order).
    fn files_under(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        let mut out = Vec::new();
        walk(&self.root, &resolve(&self.root, prefix)?, &mut out)?;
        Ok(out)
    }

    /// Every `skills/**/*.json` and `local/**/*.json` record file, sorted.
    fn record_files(&self) -> Result<Vec<String>, StoreError> {
        let mut files = Vec::new();
        for prefix in ["skills", "local"] {
            files.extend(
                self.files_under(prefix)?
                    .into_iter()
                    .filter(|p| p.ends_with(".json")),
            );
        }
        files.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        Ok(files)
    }

    fn corrupt(rel: &str, why: impl std::fmt::Display) -> StoreError {
        StoreError::Corrupt(format!("{rel}: {why}"))
    }

    /// Decodes and validates every record file; the file path must equal the record's own address.
    fn load_records(&mut self) -> Result<Vec<SkillRecord>, StoreError> {
        let mut records = Vec::new();
        for rel in self.record_files()? {
            let bytes = self
                .get_raw(&rel)?
                .ok_or_else(|| Self::corrupt(&rel, "vanished during scan"))?;
            if bytes.as_slice() == TOMBSTONE_BYTES {
                continue;
            }
            let rec = SkillRecord::decode(&bytes).map_err(|e| Self::corrupt(&rel, e))?;
            let sp = rec.skill_path().map_err(|e| Self::corrupt(&rel, e))?;
            if sp.record_file() != rel {
                return Err(Self::corrupt(
                    &rel,
                    format!(
                        "record addresses `{}` but lives at a different path",
                        rec.path
                    ),
                ));
            }
            records.push(rec);
        }
        Ok(records)
    }

    fn load_stats_for(&mut self, rec: &SkillRecord) -> Result<Option<SkillStats>, StoreError> {
        let sp = rec.skill_path().map_err(|e| Self::corrupt(&rec.path, e))?;
        let rel = sp.stats_file();
        match self.get(&rel)? {
            None => Ok(None),
            Some(b) => SkillStats::decode(&b)
                .map(Some)
                .map_err(|e| Self::corrupt(&rel, e)),
        }
    }

    fn load_redirects(&mut self) -> Result<Redirects, StoreError> {
        match self.get(REDIRECTS_PATH)? {
            None => Ok(Redirects::default()),
            Some(b) => decode_json(&b, MAX_REDIRECT_BYTES, "redirects")
                .map_err(|e| Self::corrupt(REDIRECTS_PATH, e)),
        }
    }

    // ------------------------------------------------------------------ index rebuild

    /// Re-derives `index/categories/*`, `index/categories.json`, `index/summary.json` and
    /// `index/dep_graph.json` from the record files, after a Git merge or a manual edit.
    ///
    /// Everything is validated first (records, alias table, dependency graph); nothing is written when
    /// validation fails. The output depends only on the tree content, never on directory enumeration
    /// order, so two hosts that merged the same inputs rebuild byte-identical indexes.
    pub fn rebuild_index(&mut self) -> Result<Summary, StoreError> {
        let records = self.load_records()?;
        let redirects = self.load_redirects()?;
        validate_redirects(&redirects)?;

        // ---- catalog entries per category (base and local variants, sorted by full path)
        let mut by_cat: BTreeMap<String, Vec<CatalogEntry>> = BTreeMap::new();
        let mut effective: BTreeMap<String, SkillRecord> = BTreeMap::new();
        let mut base_live: BTreeMap<String, SkillRecord> = BTreeMap::new();
        for rec in &records {
            let stats = self.load_stats_for(rec)?;
            by_cat
                .entry(rec.category.clone())
                .or_default()
                .push(entry_of(rec, stats.as_ref()));
            if rec.status.is_live() {
                let local = rec.path.starts_with("local/");
                if local {
                    effective.insert(rec.canonical_path.clone(), rec.clone());
                } else {
                    base_live.insert(rec.canonical_path.clone(), rec.clone());
                }
            }
        }
        for (canonical, rec) in base_live {
            effective.entry(canonical).or_insert(rec);
        }
        // Same order the engine's `reindex` produces: canonical path, base variant before `local/`.
        for entries in by_cat.values_mut() {
            entries.sort_by(|a, b| {
                a.canonical_path
                    .as_bytes()
                    .cmp(b.canonical_path.as_bytes())
                    .then_with(|| {
                        a.path
                            .starts_with("local/")
                            .cmp(&b.path.starts_with("local/"))
                    })
            });
        }

        // ---- dependency graph over effective records, validated
        let mut graph = DepGraph::default();
        for (canonical, rec) in &effective {
            if !rec.deps.is_empty() {
                graph.0.insert(canonical.clone(), rec.deps.clone());
            }
        }
        validate_graph(&graph)?;

        // ---- shards
        let mut shard_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut cats: Vec<String> = Vec::new();
        for (cat, entries) in &by_cat {
            let mut shards: Vec<CategoryShard> = vec![CategoryShard::default()];
            for e in entries {
                let cur = shards.last_mut().expect("non-empty");
                cur.entries.push(e.clone());
                let len = encode(cur, "category")?.len();
                if len > MAX_CATEGORY_BYTES && cur.entries.len() > 1 {
                    let spill = cur.entries.pop().expect("len > 1");
                    shards.push(CategoryShard {
                        entries: vec![spill],
                    });
                }
            }
            for (n, shard) in shards.iter().enumerate() {
                let bytes = encode(shard, "category")?;
                if bytes.len() > MAX_CATEGORY_BYTES {
                    return Err(StoreError::Corrupt(format!(
                        "category shard {cat} exceeds {MAX_CATEGORY_BYTES} bytes"
                    )));
                }
                shard_files.insert(shard_path(cat, n), bytes);
            }
            cats.push(cat.clone());
        }
        cats.sort();

        // ---- summary (unique effective canonical paths; quarantined counted separately)
        let summary = summarize(&records);
        let summary_bytes = encode(&summary, "summary")?;
        if summary_bytes.len() > MAX_SUMMARY_BYTES {
            return Err(StoreError::Corrupt(
                "summary exceeds its byte ceiling".into(),
            ));
        }
        let graph_bytes = encode(&graph, "dep_graph")?;
        if graph_bytes.len() > MAX_DEP_GRAPH_BYTES {
            return Err(StoreError::Corrupt(
                "dep_graph exceeds its byte ceiling".into(),
            ));
        }
        let cats_bytes = encode(&cats, "categories")?;

        // ---- all validation passed: drop stale shards, then write (idempotent)
        for rel in self.files_under("index/categories")? {
            if rel.ends_with(".json") && !shard_files.contains_key(&rel) {
                self.remove(&rel)?;
            }
        }
        for (rel, bytes) in &shard_files {
            self.write_if_changed(rel, bytes)?;
        }
        self.write_if_changed(CATEGORIES_PATH, &cats_bytes)?;
        self.write_if_changed(SUMMARY_PATH, &summary_bytes)?;
        self.write_if_changed(DEP_GRAPH_PATH, &graph_bytes)?;
        Ok(summary)
    }

    fn write_if_changed(&mut self, rel: &str, bytes: &[u8]) -> Result<(), StoreError> {
        if self.get_raw(rel)?.as_deref() == Some(bytes) {
            return Ok(());
        }
        self.put(rel, bytes)
    }

    // ------------------------------------------------------------------ corpus sync messages

    /// `SkillsIn::BootSync` for a freshly opened tree at corpus revision `rev`.
    pub fn build_boot_sync(&self, rev: CorpusRev) -> Result<SkillsIn, StoreError> {
        Ok(SkillsIn::BootSync { rev: rev.0 })
    }

    /// Compares the live tree against `snapshot` (the tree as of the previously synced revision) and
    /// returns `SkillsIn::NotifyCorpusUpdated` whose `source_changed` reports whether any record file
    /// (`skills/**`, `local/**`) was added, removed or modified.
    pub fn diff_since_snapshot(
        &self,
        rev: CorpusRev,
        snapshot: &BTreeMap<String, Vec<u8>>,
    ) -> Result<SkillsIn, StoreError> {
        let (upserted, removed) = self.diff_against(snapshot)?;
        Ok(SkillsIn::NotifyCorpusUpdated {
            rev: rev.0,
            source_changed: !upserted.is_empty() || !removed.is_empty(),
        })
    }

    /// Captures the current record files as a snapshot for a later [`Self::diff_since_snapshot`].
    pub fn snapshot_records(&self) -> Result<BTreeMap<String, Vec<u8>>, StoreError> {
        let mut out = BTreeMap::new();
        for rel in self.record_files()? {
            if let Some(b) = read_opt(&resolve(&self.root, &rel)?)? {
                out.insert(rel, b);
            }
        }
        Ok(out)
    }

    /// `(upserted, removed)` record paths relative to `snapshot`, deterministic order.
    pub fn diff_against(
        &self,
        snapshot: &BTreeMap<String, Vec<u8>>,
    ) -> Result<(Vec<TreeChange>, Vec<String>), StoreError> {
        let now = self.snapshot_records()?;
        let upserted = now
            .iter()
            .filter(|(p, b)| snapshot.get(*p) != Some(*b))
            .map(|(p, b)| TreeChange {
                path: p.clone(),
                bytes: b.clone(),
            })
            .collect();
        let removed = snapshot
            .keys()
            .filter(|p| !now.contains_key(*p))
            .cloned()
            .collect();
        Ok((upserted, removed))
    }

    // ------------------------------------------------------------------ cohort-aware delta application

    /// Applies one optimizer output to the live tree. Only `SkillsOut::TreeDelta` tagged
    /// `CohortTag::Lkg(_)` mutates the tree; canary deltas and every other output are ignored.
    /// Returns whether the tree was mutated.
    pub fn apply_opt_output<G>(&mut self, out: &OptOut<SkillsOut, G>) -> Result<bool, StoreError> {
        match out {
            OptOut::Domain {
                variant_tag,
                out: SkillsOut::TreeDelta { upserted, removed },
            } => self.apply_lkg_delta(
                variant_tag.clone(),
                &TreeDelta {
                    upserted: upserted.clone(),
                    removed: removed.clone(),
                },
            ),
            _ => Ok(false),
        }
    }

    /// Applies `delta` iff `tag` is `CohortTag::Lkg(_)`; a `CohortTag::Canary(_)` delta is isolated
    /// (never touches the live tree) and reported as `Ok(false)`. The delta is validated in full
    /// (every path) before the first write, so a bad path applies nothing.
    pub fn apply_lkg_delta(
        &mut self,
        tag: CohortTag,
        delta: &TreeDelta,
    ) -> Result<bool, StoreError> {
        if !matches!(tag, CohortTag::Lkg(_)) {
            return Ok(false);
        }
        for c in &delta.upserted {
            resolve(&self.root, &c.path)?;
        }
        for p in &delta.removed {
            resolve(&self.root, p)?;
        }
        for c in &delta.upserted {
            self.put(&c.path, &c.bytes)?;
        }
        for p in &delta.removed {
            self.remove(p)?;
        }
        Ok(!delta.is_empty())
    }
}

/// The payload of `SkillsOut::TreeDelta`: net file upserts and removals of one coglet step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeDelta {
    pub upserted: Vec<TreeChange>,
    pub removed: Vec<String>,
}

impl TreeDelta {
    pub fn is_empty(&self) -> bool {
        self.upserted.is_empty() && self.removed.is_empty()
    }
}

impl ReadOnlySkillStore for CaosTreeStore {
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        read_opt(&resolve(&self.root, rel_path)?)
    }
}

impl SkillStore for CaosTreeStore {
    fn put(&mut self, rel_path: &str, bytes: &[u8]) -> Result<(), StoreError> {
        atomic_write(&resolve(&self.root, rel_path)?, bytes)
    }

    fn remove(&mut self, rel_path: &str) -> Result<(), StoreError> {
        let path = resolve(&self.root, rel_path)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(())
            }
            Err(e) => Err(io("remove", &path, &e)),
        }
    }
}

// ---------------------------------------------------------------------- pure helpers

fn shard_path(cat: &str, n: usize) -> String {
    if n == 0 {
        format!("index/categories/{cat}.json")
    } else {
        format!("index/categories/{cat}.{n:03}.json")
    }
}

fn encode<T: serde::Serialize>(v: &T, what: &str) -> Result<Vec<u8>, StoreError> {
    serde_json::to_vec(v).map_err(|e| StoreError::Corrupt(format!("encode {what}: {e}")))
}

fn entry_of(r: &SkillRecord, stats: Option<&SkillStats>) -> CatalogEntry {
    CatalogEntry {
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

/// Mirrors the engine's summary: unique canonical paths, a live local override shadowing its base.
fn summarize(records: &[SkillRecord]) -> Summary {
    let mut seen: BTreeMap<&str, &SkillRecord> = BTreeMap::new();
    for r in records {
        if !r.status.is_live() && r.status != SkillStatus::Quarantined {
            continue;
        }
        let local = r.path.starts_with("local/");
        match seen.get(r.canonical_path.as_str()) {
            Some(prev) if prev.path.starts_with("local/") && !local => {}
            _ => {
                seen.insert(r.canonical_path.as_str(), r);
            }
        }
    }
    let mut s = Summary::default();
    for (canonical, r) in &seen {
        let top = canonical.split('/').next().unwrap_or_default().to_owned();
        match r.status {
            SkillStatus::Quarantined => s.quarantined += 1,
            SkillStatus::Degraded => {
                s.degraded += 1;
                s.total_active += 1;
                *s.categories.entry(top).or_default() += 1;
            }
            _ => {
                s.total_active += 1;
                *s.categories.entry(top).or_default() += 1;
            }
        }
    }
    cap_categories(&mut s);
    s
}

/// Same policy as the engine: keep the largest `MAX_SUMMARY_CATEGORIES - 1`, fold the rest.
fn cap_categories(s: &mut Summary) {
    if s.categories.len() <= MAX_SUMMARY_CATEGORIES {
        return;
    }
    let mut ranked: Vec<(String, u64)> = std::mem::take(&mut s.categories).into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut other = 0u64;
    for (i, (name, n)) in ranked.into_iter().enumerate() {
        if i < MAX_SUMMARY_CATEGORIES - 1 {
            s.categories.insert(name, n);
        } else {
            other += n;
        }
    }
    s.categories.insert(OTHER_CATEGORY.to_owned(), other);
}

/// Alias table sanity: valid canonical paths, no self-alias, no chains longer than one hop.
fn validate_redirects(r: &Redirects) -> Result<(), StoreError> {
    for (from, to) in &r.0 {
        for p in [from, to] {
            SkillPath::canonical(p).map_err(|e| StoreError::Corrupt(format!("redirects: {e}")))?;
        }
        if from == to {
            return Err(StoreError::Corrupt(format!(
                "redirects: `{from}` aliases itself"
            )));
        }
        if r.0.contains_key(to) {
            return Err(StoreError::Corrupt(format!(
                "redirects: `{from}` -> `{to}` is not path-compressed (`{to}` is itself aliased)"
            )));
        }
    }
    Ok(())
}

/// Acyclic with chain depth <= `MAX_DEP_DEPTH` (edges counted from any node).
fn validate_graph(g: &DepGraph) -> Result<(), StoreError> {
    fn depth(
        g: &DepGraph,
        node: &str,
        stack: &mut Vec<String>,
        memo: &mut BTreeMap<String, usize>,
    ) -> Result<usize, StoreError> {
        if let Some(d) = memo.get(node) {
            return Ok(*d);
        }
        let mut deepest = 0usize;
        for k in g.0.get(node).into_iter().flatten() {
            if stack.iter().any(|s| s == k) {
                return Err(StoreError::Corrupt(format!(
                    "dep_graph: cycle through `{k}`"
                )));
            }
            stack.push(k.clone());
            let d = depth(g, k, stack, memo)?;
            stack.pop();
            deepest = deepest.max(d + 1);
        }
        memo.insert(node.to_owned(), deepest);
        Ok(deepest)
    }
    let mut memo = BTreeMap::new();
    let nodes: BTreeSet<&String> = g.0.keys().collect();
    for n in nodes {
        let d = depth(g, n, &mut vec![n.clone()], &mut memo)?;
        if d > MAX_DEP_DEPTH {
            return Err(StoreError::Corrupt(format!(
                "dep_graph: chain below `{n}` has depth {d} > {MAX_DEP_DEPTH}"
            )));
        }
    }
    Ok(())
}
