//! Pure, deterministic skills engine over a path-addressed [`SkillStore`].
//!
//! Queries (`summary`, `search`, `read`, `resolve_deps`) take a read-only store and return a reply plus a
//! [`QueryTelemetryDelta`]; they never write. Mutations (`put_skill`, `deprecate_skill`, `import_pack`,
//! `rename_or_merge`, `record_outcome`) take a mutable store and keep the derived indexes in step.

use std::collections::{BTreeMap, BTreeSet};

use coglet_actors::parse_json_rejecting_duplicate_keys;
use coglet_memory::influence::PPM;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::docs::*;
use crate::docs::{
    load_dep_graph, load_redirects, ranked_score, read_json, relevance, tokens, write_json,
};
use crate::model::{
    HealthStatus, ModelError, ScopeProfile, SkillKind, SkillPath, SkillRecord, SkillStats,
    SkillStatus,
};
use crate::store::{ReadOnlySkillStore, SkillStore};
use crate::uri::{CallerScope, MAX_COMMAND_HOPS, NodeCommand, NodePath, SkillUri, UriError};

/// Largest number of children listed by tree-node help (counts always cover all of them).
pub const MAX_HELP_CHILDREN: usize = 64;

// ---------------------------------------------------------------- uri replies

/// Everything a host needs to execute a script skill. Report the result with
/// [`Outcome`] using `resolved_from` as the path and `revision`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunPlan {
    pub resolved_from: String,
    pub revision: u64,
    pub code_sha256: String,
    pub runtime_target: Option<String>,
    pub params: Value,
    pub params_schema: Value,
    pub deps: ResolvedDeps,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildHelp {
    pub node: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NodeHelp {
    Leaf {
        node: String,
        description: String,
        params_schema: Value,
        scope: ScopeProfile,
        deps: Vec<String>,
        revision: u64,
        stats: Option<SkillStats>,
        health: HealthStatus,
        commands: Vec<String>,
    },
    Tree {
        node: String,
        skills: u64,
        subtrees: u64,
        children: Vec<ChildHelp>,
        commands: Vec<String>,
    },
}

/// A command the host must carry out, resubmitting any follow-up URI with `hop`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DelegatedCommand {
    pub node: String,
    /// `/<skill_path>` or an external URI, without the query.
    pub command: String,
    pub query: Option<String>,
    pub hop: u8,
    /// The implementing skill; `None` for external schemes.
    pub command_skill: Option<Box<ReadReply>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum UriReply {
    Summary(Summary),
    Browse(Vec<SearchHit>),
    Match(Vec<SearchHit>),
    Read(Box<ReadReply>),
    Help(Box<NodeHelp>),
    RunPlan(Box<RunPlan>),
    Delegated(Box<DelegatedCommand>),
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
        if let Some(local) = self.load_record_file(store, &sp.as_local())?
            && local.status.is_live()
        {
            return Ok(Some(local));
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
            if let Some(p) = &req.prefix
                && !prefix_matches(p, &canonical)
            {
                continue;
            }
            if let Some(kind) = &req.adapter_kind
                && !e.adapter_kinds.is_empty()
                && !e.adapter_kinds.contains(kind)
            {
                continue;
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

    // ------------------------------------------------------------ uri addressing

    /// Stats of `record`, ignoring those left over from another revision.
    fn current_stats<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        record: &SkillRecord,
    ) -> Result<Option<SkillStats>, EngineError> {
        Ok(self
            .load_stats(store, &record.skill_path()?)?
            .filter(|s| s.revision == record.revision))
    }

    /// Single-hop alias resolution that keeps the `local/` flag of `raw_path`.
    fn redirected<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw_path: &str,
    ) -> Result<(SkillPath, Option<String>), EngineError> {
        let requested = SkillPath::parse(raw_path)?;
        match load_redirects(store)?.0.get(requested.canonical_path()) {
            None => Ok((requested, None)),
            Some(target) => {
                let sp = SkillPath::canonical(target)?;
                let sp = if requested.is_local() {
                    sp.as_local()
                } else {
                    sp
                };
                Ok((sp, Some(requested.canonical_path().to_owned())))
            }
        }
    }

    /// Like [`Self::read`], but strict: a `local/` path reads only the override (no fallback), and
    /// a canonical path reads only `skills/` unless `include_local`. Only live records are returned
    /// and stale-revision stats are dropped.
    pub fn read_with_options<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw_path: &str,
        include_local: bool,
    ) -> Result<(ReadReply, QueryTelemetryDelta), EngineError> {
        let (sp, via) = self.redirected(store, raw_path)?;
        let record = if !sp.is_local() && include_local {
            self.effective(store, sp.canonical_path())?
        } else {
            self.load_record_file(store, &sp)?
                .filter(|r| r.status.is_live())
        };
        let record = record.ok_or_else(|| EngineError::NotFound(raw_path.to_owned()))?;
        let stats = self.current_stats(store, &record)?;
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

    /// The record `#!` may execute. A quarantined `local/` override fails closed instead of
    /// falling back to the base skill.
    fn runnable_record<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw_path: &str,
    ) -> Result<SkillRecord, EngineError> {
        let (sp, _) = self.redirected(store, raw_path)?;
        let quarantined = |p: &str| EngineError::Invalid(format!("skill `{p}` is quarantined"));
        let local = self.load_record_file(store, &sp.as_local())?;
        if let Some(l) = &local
            && (l.status == SkillStatus::Quarantined
                || (l.status.is_live() && self.stats_quarantined(store, l)?))
        {
            return Err(quarantined(&l.path));
        }
        let record = match local.filter(|r| r.status.is_live()) {
            Some(l) => Some(l),
            None if sp.is_local() => None,
            None => self.load_record_file(store, &sp)?,
        };
        let record = record.ok_or_else(|| EngineError::NotFound(raw_path.to_owned()))?;
        if record.status == SkillStatus::Quarantined || self.stats_quarantined(store, &record)? {
            return Err(quarantined(&record.path));
        }
        if !record.status.is_live() {
            return Err(EngineError::NotFound(raw_path.to_owned()));
        }
        Ok(record)
    }

    fn stats_quarantined<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        record: &SkillRecord,
    ) -> Result<bool, EngineError> {
        Ok(self
            .current_stats(store, record)?
            .is_some_and(|s| s.health == HealthStatus::Quarantined))
    }

    /// The skill address of `node` when it is a leaf; `None` for the root and subtrees.
    fn leaf_of<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        node: &NodePath,
    ) -> Result<Option<SkillPath>, EngineError> {
        let Some(sp) = node.skill_path() else {
            return Ok(None);
        };
        // A two-segment canonical path may name either a skill or a subtree.
        if !sp.is_local()
            && sp.canonical_path().split('/').count() == 2
            && store.get(&sp.record_file())?.is_none()
            && store.get(&sp.as_local().record_file())?.is_none()
            && !load_redirects(store)?.0.contains_key(sp.canonical_path())
        {
            return Ok(None);
        }
        Ok(Some(sp))
    }

    /// Scoped Tier-1 search below `node`.
    fn search_node<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        node: &NodePath,
        query: &str,
        scope: &CallerScope,
    ) -> Result<(Vec<SearchHit>, QueryTelemetryDelta), EngineError> {
        let (hits, mut delta) = self.search(
            store,
            &SearchRequest {
                query: query.to_owned(),
                prefix: node.canonical(),
                limit: 0,
                adapter_kind: scope.adapter_kind.clone(),
                advertised_ops: scope.advertised_ops.clone(),
                domain_tags: scope.domain_tags.clone(),
            },
        )?;
        // Browsing an empty subtree is not a query gap.
        if query.is_empty() {
            delta.miss = None;
        }
        Ok((hits, delta))
    }

    fn tree_help<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        node: &NodePath,
    ) -> Result<NodeHelp, EngineError> {
        let prefix = node.canonical().unwrap_or_default();
        let cats = match prefix.split('/').next() {
            Some(c) if !c.is_empty() => vec![c.to_owned()],
            _ => self.category_list(store)?,
        };
        let mut visible: BTreeMap<String, CatalogEntry> = BTreeMap::new();
        for cat in cats {
            for e in self.category_entries(store, &cat)? {
                if !e.status.is_live()
                    || e.canonical_path == prefix
                    || !prefix_matches(&prefix, &e.canonical_path)
                {
                    continue;
                }
                match visible.get(&e.canonical_path) {
                    Some(prev) if prev.path.starts_with("local/") => {}
                    _ => {
                        visible.insert(e.canonical_path.clone(), e);
                    }
                }
            }
        }
        if visible.is_empty() && *node != NodePath::Root {
            return Err(EngineError::NotFound(node.to_string()));
        }
        let depth = prefix.split('/').filter(|s| !s.is_empty()).count();
        // child -> (its own description when it is a skill, skills below it)
        let mut children: BTreeMap<String, (Option<String>, u64)> = BTreeMap::new();
        for (canonical, e) in &visible {
            let segs: Vec<&str> = canonical.split('/').collect();
            let child = children
                .entry(segs[..=depth].join("/"))
                .or_default();
            if segs.len() == depth + 1 {
                child.0 = Some(e.description.lines().next().unwrap_or_default().to_owned());
            } else {
                child.1 += 1;
            }
        }
        let subtrees = children.values().filter(|c| c.0.is_none()).count() as u64;
        Ok(NodeHelp::Tree {
            node: node.to_string(),
            skills: visible.len() as u64,
            subtrees,
            children: children
                .into_iter()
                .take(MAX_HELP_CHILDREN)
                .map(|(path, (description, below))| ChildHelp {
                    node: format!("/{path}"),
                    description: description.unwrap_or_else(|| format!("{below} skills")),
                })
                .collect(),
            commands: commands(false),
        })
    }

    fn run_plan<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        node: &NodePath,
        query: &str,
        scope: &CallerScope,
    ) -> Result<(RunPlan, QueryTelemetryDelta), EngineError> {
        let not_runnable = || EngineError::Invalid("node not runnable".into());
        let sp = self.leaf_of(store, node)?.ok_or_else(not_runnable)?;
        let params = if query.is_empty() {
            Value::Object(Default::default())
        } else {
            parse_json_rejecting_duplicate_keys(query)
                .map_err(|e| EngineError::Invalid(format!("run arguments: {e}")))?
        };
        if !params.is_object() {
            return Err(EngineError::Invalid(
                "run arguments must be a JSON object".into(),
            ));
        }
        let record = self.runnable_record(store, &sp.full())?;
        if record.kind != SkillKind::Script {
            return Err(not_runnable());
        }
        check_scope(&record.scope, scope)?;
        let (deps, mut delta) = self.resolve_deps(store, &record.path)?;
        for dep in &deps.deps {
            self.runnable_record(store, dep)?;
        }
        delta.reads.insert(0, record.canonical_path.clone());
        let code_sha256 = record.code_sha256.ok_or_else(not_runnable)?;
        Ok((
            RunPlan {
                resolved_from: record.path,
                revision: record.revision,
                code_sha256,
                runtime_target: record.runtime_target,
                params,
                params_schema: record.params_schema,
                deps,
            },
            delta,
        ))
    }

    /// Resolve `<node_path>#<command>[<query>]`. A missing `scope` advertises nothing.
    pub fn dispatch_uri<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw: &str,
        scope: Option<&CallerScope>,
        hop: u8,
    ) -> Result<(UriReply, QueryTelemetryDelta), EngineError> {
        let invalid = |e: UriError| EngineError::Invalid(e.to_string());
        if hop > MAX_COMMAND_HOPS {
            return Err(invalid(UriError::HopLimit));
        }
        let SkillUri { node, command } = SkillUri::parse(raw).map_err(invalid)?;
        let scope = scope.cloned().unwrap_or_default();
        let delegated = |command: String, query, command_skill| {
            if hop >= MAX_COMMAND_HOPS {
                return Err(invalid(UriError::HopLimit));
            }
            Ok(UriReply::Delegated(Box::new(DelegatedCommand {
                node: node.to_string(),
                command,
                query,
                hop: hop + 1,
                command_skill,
            })))
        };
        match command {
            NodeCommand::Run(q) => {
                let (plan, delta) = self.run_plan(store, &node, &q, &scope)?;
                Ok((UriReply::RunPlan(Box::new(plan)), delta))
            }
            NodeCommand::Match(q) => {
                let (hits, delta) = self.search_node(store, &node, &q, &scope)?;
                Ok((UriReply::Match(hits), delta))
            }
            NodeCommand::Base(_) => {
                if node == NodePath::Root {
                    let (summary, delta) = self.summary(store)?;
                    Ok((UriReply::Summary(summary), delta))
                } else if let Some(sp) = self.leaf_of(store, &node)? {
                    // A canonical address is the base skill; overrides are addressed explicitly.
                    let (read, delta) = self.read_with_options(store, &sp.full(), false)?;
                    Ok((UriReply::Read(Box::new(read)), delta))
                } else {
                    let (hits, delta) = self.search_node(store, &node, "", &scope)?;
                    Ok((UriReply::Browse(hits), delta))
                }
            }
            NodeCommand::Help(_) => {
                let (help, delta) = if let Some(sp) = self.leaf_of(store, &node)? {
                    let (read, delta) = self.read_with_options(store, &sp.full(), true)?;
                    let (r, stats) = (read.record, read.stats);
                    let health = stats.as_ref().map_or(
                        match r.status {
                            SkillStatus::Degraded => HealthStatus::Degraded,
                            SkillStatus::Stale => HealthStatus::Stale,
                            _ => HealthStatus::Healthy,
                        },
                        |s| s.health,
                    );
                    let help = NodeHelp::Leaf {
                        node: node.to_string(),
                        description: r.description,
                        params_schema: r.params_schema,
                        scope: r.scope,
                        deps: r.deps,
                        revision: r.revision,
                        stats,
                        health,
                        commands: commands(r.kind == SkillKind::Script),
                    };
                    (help, delta)
                } else {
                    (self.tree_help(store, &node)?, Default::default())
                };
                Ok((UriReply::Help(Box::new(help)), delta))
            }
            NodeCommand::Skill { path, query } => {
                let (read, delta) = self.read_with_options(store, &path.full(), true)?;
                let command = format!("/{}", path.full());
                Ok((delegated(command, query, Some(Box::new(read)))?, delta))
            }
            NodeCommand::External { uri, query } => {
                Ok((delegated(uri, query, None)?, Default::default()))
            }
        }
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
        s.cap_categories();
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
        if let Some(inc) = incoming
            && inc.canonical_path == canonical
            && inc.status.is_live()
        {
            return Ok(inc.deps.clone());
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
        // Counters are only *peeked* here; they are drained from the in-memory buffer after every
        // fallible write below has succeeded, so an error cannot drop buffered counts.
        let pending_hits = telemetry
            .search_hits
            .get(sp.canonical_path())
            .copied()
            .unwrap_or(0);
        let pending_reads = telemetry
            .read_count
            .get(sp.canonical_path())
            .copied()
            .unwrap_or(0);
        st.search_hits += pending_hits;
        st.read_count += pending_reads;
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
        telemetry.search_hits.remove(sp.canonical_path());
        telemetry.read_count.remove(sp.canonical_path());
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

fn commands(runnable: bool) -> Vec<String> {
    let run = runnable.then_some("#!");
    run.into_iter()
        .chain(["#~", "#/", "#?"])
        .map(str::to_owned)
        .collect()
}

/// Execution is fail-closed: every restriction the skill declares must be met by the caller.
/// `adapter_kinds` is any-of; capabilities and domain tags are all-of.
fn check_scope(skill: &ScopeProfile, caller: &CallerScope) -> Result<(), EngineError> {
    let deny = |what: &str| Err(EngineError::Invalid(format!("caller scope: {what}")));
    if !skill.adapter_kinds.is_empty()
        && !caller
            .adapter_kind
            .as_ref()
            .is_some_and(|k| skill.adapter_kinds.contains(k))
    {
        return deny("adapter kind not supported");
    }
    if skill
        .required_capabilities
        .iter()
        .any(|c| !caller.advertised_ops.contains(c))
    {
        return deny("missing required capability");
    }
    if skill
        .domain_tags
        .iter()
        .any(|t| !caller.domain_tags.contains(t))
    {
        return deny("missing domain tag");
    }
    if skill
        .negative_exclusions
        .iter()
        .any(|x| caller.domain_tags.contains(x))
    {
        return deny("excluded domain");
    }
    Ok(())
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
    if st.consecutive_successes == 0
        || !st
            .consecutive_successes
            .is_multiple_of(RECOVER_AFTER_SUCCESSES)
    {
        return before;
    }
    match before {
        HealthStatus::Quarantined => HealthStatus::Degraded,
        HealthStatus::Degraded | HealthStatus::Stale => HealthStatus::Healthy,
        HealthStatus::Healthy => HealthStatus::Healthy,
    }
}
