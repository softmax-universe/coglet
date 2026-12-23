//! `<node_path>#<command>[<query>]` dispatch for [`SkillsEngine`].

use super::*;

/// Largest number of children listed by tree-node help (counts always cover all of them).
pub const MAX_HELP_CHILDREN: usize = 64;

// ---------------------------------------------------------------- uri replies

/// Everything a host needs to execute a script skill. Report the result with
/// [`Outcome`] using `resolved_from` as the path and `revision`.
///
/// `params` is only known to be a JSON object without duplicate keys: the host must validate it
/// against `params_schema` before executing.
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
// Always boxed inside `UriReply`.
#[allow(clippy::large_enum_variant)]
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
    /// At most [`MAX_SEARCH_LIMIT`] hits; `total` counts every visible skill below the node.
    Browse {
        hits: Vec<SearchHit>,
        total: u64,
    },
    Match(Vec<SearchHit>),
    Read(Box<ReadReply>),
    Help(Box<NodeHelp>),
    RunPlan(Box<RunPlan>),
    Delegated(Box<DelegatedCommand>),
}

impl SkillsEngine {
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

    /// The record `raw_path` would execute, and whether quarantine (by status or current-revision
    /// stats) blocks it. A quarantined `local/` override is reported as blocked instead of
    /// falling back to the base skill.
    fn run_target<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw_path: &str,
    ) -> Result<(SkillRecord, bool), EngineError> {
        let (sp, _) = self.redirected(store, raw_path)?;
        if let Some(local) = self.load_record_file(store, &sp.as_local())? {
            let blocked = self.is_quarantined(store, &local)?;
            if blocked || local.status.is_live() {
                return Ok((local, blocked));
            }
        }
        let base = if sp.is_local() {
            None
        } else {
            self.load_record_file(store, &sp)?
        };
        if let Some(record) = base {
            let blocked = self.is_quarantined(store, &record)?;
            if blocked || record.status.is_live() {
                return Ok((record, blocked));
            }
        }
        Err(EngineError::NotFound(raw_path.to_owned()))
    }

    fn is_quarantined<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        record: &SkillRecord,
    ) -> Result<bool, EngineError> {
        Ok(record.status == SkillStatus::Quarantined
            || (record.status.is_live()
                && self
                    .current_stats(store, record)?
                    .is_some_and(|s| s.health == HealthStatus::Quarantined)))
    }

    /// [`Self::run_target`], failing closed on quarantine.
    fn gated_record<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        raw_path: &str,
    ) -> Result<SkillRecord, EngineError> {
        match self.run_target(store, raw_path)? {
            (record, false) => Ok(record),
            (record, true) => Err(EngineError::Invalid(format!(
                "skill `{}` is quarantined",
                record.path
            ))),
        }
    }

    /// Dependency closure of a gated `record`. The record and every dependency must be within the
    /// caller's scope, and no dependency may be quarantined (there is no fallback to its base).
    fn gated_deps<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        record: &SkillRecord,
        scope: &CallerScope,
    ) -> Result<(ResolvedDeps, QueryTelemetryDelta), EngineError> {
        check_scope(&record.scope, scope)?;
        let (deps, delta) = self.resolve_deps(store, &record.path)?;
        for dep in &deps.deps {
            let dep = self.gated_record(store, dep)?;
            check_scope(&dep.scope, scope)?;
        }
        Ok((deps, delta))
    }

    /// The skill address of `node` when it is a leaf; `None` for the root and subtrees.
    ///
    /// Any record at a two-segment path, live or not, or an alias for it, makes it a leaf: a
    /// deprecated or quarantined skill never turns into the subtree of the same name (`#~` still
    /// searches below it). A `local/` node considers only `local/` records, and is a subtree only
    /// when live overrides exist below it, so a missing override stays `NotFound`.
    ///
    /// This also holds for canonical nodes that have only a `local/` record: it hides a base
    /// subtree of the same name from `#/`, which reads the (absent) base skill.
    fn leaf_of<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        node: &NodePath,
    ) -> Result<Option<SkillPath>, EngineError> {
        let Some(sp) = node.skill_path() else {
            return Ok(None);
        };
        // A two-segment path may name either a skill or a subtree.
        if sp.canonical_path().split('/').count() == 2
            && (sp.is_local() || store.get(&sp.record_file())?.is_none())
            && store.get(&sp.as_local().record_file())?.is_none()
            && !load_redirects(store)?.0.contains_key(sp.canonical_path())
            && (!sp.is_local()
                || !self
                    .visible_below(store, sp.canonical_path(), true)?
                    .is_empty())
        {
            return Ok(None);
        }
        Ok(Some(sp))
    }

    /// Live entries strictly below `prefix` (empty: all), a `local/` override shadowing its base.
    fn visible_below<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        prefix: &str,
        local_only: bool,
    ) -> Result<BTreeMap<String, CatalogEntry>, EngineError> {
        let cats = match prefix.split('/').next() {
            Some(c) if !c.is_empty() => vec![c.to_owned()],
            _ => self.category_list(store)?,
        };
        let mut visible: BTreeMap<String, CatalogEntry> = BTreeMap::new();
        for cat in cats {
            for e in self.category_entries(store, &cat)? {
                if !e.status.is_live()
                    || (local_only && !e.path.starts_with("local/"))
                    || e.canonical_path == prefix
                    || !prefix_matches(prefix, &e.canonical_path)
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
        Ok(visible)
    }

    /// Scoped Tier-1 search below `node`; a `local/` node searches overrides only. An empty query
    /// is browsing: it lists up to the maximum and records neither search hits nor a miss.
    /// Listing is for discovery and filters less strictly than [`check_scope`], so a listed skill
    /// may still be refused by `#!`.
    fn search_node<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        node: &NodePath,
        query: &str,
        scope: &CallerScope,
    ) -> Result<(Vec<SearchHit>, u64, QueryTelemetryDelta), EngineError> {
        let browsing = query.is_empty();
        let (hits, total, delta) = self.search_in(
            store,
            &SearchRequest {
                query: query.to_owned(),
                prefix: node.canonical(),
                limit: if browsing { MAX_SEARCH_LIMIT as u8 } else { 0 },
                adapter_kind: scope.adapter_kind.clone(),
                advertised_ops: scope.advertised_ops.clone(),
                domain_tags: scope.domain_tags.clone(),
            },
            node.is_local(),
        )?;
        let delta = if browsing { Default::default() } else { delta };
        Ok((hits, total, delta))
    }

    fn tree_help<S: ReadOnlySkillStore + ?Sized>(
        &self,
        store: &mut S,
        node: &NodePath,
    ) -> Result<NodeHelp, EngineError> {
        let prefix = node.canonical().unwrap_or_default();
        let visible = self.visible_below(store, &prefix, node.is_local())?;
        let namespace = if node.is_local() { "/local" } else { "" };
        if visible.is_empty() && *node != NodePath::Root {
            return Err(EngineError::NotFound(node.to_string()));
        }
        let depth = prefix.split('/').filter(|s| !s.is_empty()).count();
        // child -> (its own description when it is a skill, skills below it)
        let mut children: BTreeMap<String, (Option<String>, u64)> = BTreeMap::new();
        for (canonical, e) in &visible {
            let segs: Vec<&str> = canonical.split('/').collect();
            let child = children.entry(segs[..=depth].join("/")).or_default();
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
                    node: format!("{namespace}/{path}"),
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
        let record = self.gated_record(store, &sp.full())?;
        if record.kind != SkillKind::Script {
            return Err(not_runnable());
        }
        let (deps, mut delta) = self.gated_deps(store, &record, scope)?;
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
                let (hits, _, delta) = self.search_node(store, &node, &q, &scope)?;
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
                    let (hits, total, delta) = self.search_node(store, &node, "", &scope)?;
                    Ok((UriReply::Browse { hits, total }, delta))
                }
            }
            NodeCommand::Help(_) => {
                let (help, delta) = if let Some(sp) = self.leaf_of(store, &node)? {
                    // Describe the record `#!` would act on, including a quarantined one.
                    let (r, blocked) = self.run_target(store, &sp.full())?;
                    let stats = self.current_stats(store, &r)?;
                    let health = if blocked {
                        HealthStatus::Quarantined
                    } else {
                        stats.as_ref().map_or(
                            match r.status {
                                SkillStatus::Degraded => HealthStatus::Degraded,
                                SkillStatus::Stale => HealthStatus::Stale,
                                _ => HealthStatus::Healthy,
                            },
                            |s| s.health,
                        )
                    };
                    let delta = QueryTelemetryDelta {
                        reads: vec![r.canonical_path.clone()],
                        ..Default::default()
                    };
                    let help = NodeHelp::Leaf {
                        node: node.to_string(),
                        description: r.description,
                        params_schema: r.params_schema,
                        scope: r.scope,
                        deps: r.deps,
                        revision: r.revision,
                        stats,
                        health,
                        commands: commands(r.kind == SkillKind::Script && !blocked),
                    };
                    (help, delta)
                } else {
                    (self.tree_help(store, &node)?, Default::default())
                };
                Ok((UriReply::Help(Box::new(help)), delta))
            }
            NodeCommand::Skill { path, query } => {
                // Delegation hands the skill to the host to execute, so it passes the `#!` gate.
                let record = self.gated_record(store, &path.full())?;
                self.gated_deps(store, &record, &scope)?;
                let (read, delta) = self.read_with_options(store, &path.full(), true)?;
                let command = format!("/{}", path.full());
                Ok((delegated(command, query, Some(Box::new(read)))?, delta))
            }
            NodeCommand::External { uri, query } => {
                Ok((delegated(uri, query, None)?, Default::default()))
            }
        }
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
