//! `SkillsCoglet`: zero-heap-state, `CoWForkable` actor over a path-addressed [`SkillStore`].
//!
//! The coglet value holds only an immutable [`SkillsConfig`]; every persistent fact (corpus revision,
//! maintenance deadline, last step, buffered telemetry) lives in the store (`index/meta.json`,
//! `index/telemetry.json`). A fork is therefore a plain `Clone`, and `ManagedCell` rollback of `/data`
//! on an `ActorException` rolls back all skill state with it.

use std::collections::BTreeSet;

use coglet_actors::actor::{LlmError, LlmTurn, TimerRequest};
use coglet_actors::{
    Actor, ActorException, Alarm, AlarmKind, AlarmSeverity, CogAddr, Effects, Event, EventPayload,
    ExceptionKind, StepContext,
};
use serde::{Deserialize, Serialize};

use crate::engine::{
    EngineError, Meta, Outcome, OutcomeResult, QueryTelemetryDelta, ReadReply, ResolvedDeps,
    SearchHit, SearchRequest, SkillsEngine, Summary, Telemetry, UriReply, load_meta,
    load_telemetry, save_meta, save_telemetry,
};
use crate::model::{HealthStatus, SkillRecord};
use crate::store::{SkillStore, StepContextStore};
use crate::uri::CallerScope;

/// Longest corpus revision label accepted.
const MAX_REV_BYTES: usize = 256;
/// Serialized bytes of proposals one tick may emit. The rest stay unreported, their counters
/// buffered, for a later tick.
pub const MAX_PROPOSAL_BYTES: usize = 64 * 1024;
/// Most paths a `CategoryBloat` proposal names.
const MAX_PROPOSAL_PATHS: usize = 128;
/// Longest query text a `GapDetected` carries.
const MAX_GAP_QUERY_BYTES: usize = 512;

/// Maintenance cadence and consolidation thresholds. Immutable, `Clone + Send + 'static`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillsConfig {
    pub addr: CogAddr,
    pub maintenance_interval_ms: u64,
    pub category_bloat_threshold: usize,
    /// Duplicate overlap threshold in permille (`700` == 0.70).
    pub duplicate_overlap_permille: u32,
    pub co_usage_macro_threshold: u64,
    pub miss_gap_threshold: u64,
}

impl SkillsConfig {
    pub fn new(addr: CogAddr) -> Self {
        Self {
            addr,
            maintenance_interval_ms: 60_000,
            category_bloat_threshold: 24,
            duplicate_overlap_permille: 700,
            co_usage_macro_threshold: 8,
            miss_gap_threshold: 3,
        }
    }
}

/// Per-step deterministic context handed to `handle_with_store`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepMeta {
    pub step: u64,
    pub logical_time: u64,
    pub seed: u64,
}

impl StepMeta {
    pub fn from_events<P>(events: &[Event<P>], fallback_step: u64) -> Self {
        Self {
            step: events.first().map_or(fallback_step, |e| e.step),
            logical_time: events.last().map_or(0, |e| e.logical_time),
            seed: events.first().map_or(0, |e| e.seed),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
// `PutSkill` carries a whole record by value; boxing it would change the wire/message API.
#[allow(clippy::large_enum_variant)]
pub enum SkillsIn {
    Summary,
    Search(SearchRequest),
    /// `<node_path>#<command>[<query>]`; `hop` counts the delegations that led here.
    Uri {
        raw: String,
        #[serde(default)]
        scope: Option<CallerScope>,
        #[serde(default)]
        hop: u8,
    },
    Read {
        path: String,
    },
    ResolveDeps {
        path: String,
    },
    PutSkill {
        record: SkillRecord,
        expected_revision: Option<u64>,
    },
    DeprecateSkill {
        path: String,
    },
    ImportPack {
        pack_id: String,
        records: Vec<SkillRecord>,
    },
    RenameOrMerge {
        old: String,
        new: String,
    },
    RecordOutcome(Outcome),
    RecordQueryBatch {
        deltas: Vec<QueryTelemetryDelta>,
    },
    BootSync {
        rev: String,
    },
    NotifyCorpusUpdated {
        rev: String,
        source_changed: bool,
    },
    /// Message-plane delivery of a maintenance timer (for `CogletGroup` / `SelfOptimizing`).
    MaintenanceTick {
        timer_id: String,
    },
    /// Message-plane delivery of an LLM reply (for `CogletGroup` / `SelfOptimizing`).
    LlmCompleted {
        request_id: String,
        correlation_id: String,
        reply: Result<LlmTurn, LlmError>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConsolidationReason {
    CategoryBloat,
    DuplicateOverlap,
    CoUsageMacro,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeChange {
    pub path: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SkillsOut {
    Summary(Summary),
    SearchResult(Vec<SearchHit>),
    UriResult(Box<UriReply>),
    Read(Box<ReadReply>),
    Deps(ResolvedDeps),
    Put {
        path: String,
        revision: u64,
    },
    Deprecated {
        path: String,
    },
    PackImported {
        pack_id: String,
        count: usize,
    },
    Renamed {
        old: String,
        new: String,
    },
    Outcome {
        path: String,
        result: String,
    },
    Synced {
        rev: String,
    },
    Ack,
    Rejected {
        reason: String,
    },
    RepairSuggested {
        path: String,
        reason: String,
    },
    GapDetected {
        query: String,
        misses: u64,
    },
    ConsolidationProposed {
        reason: ConsolidationReason,
        paths: Vec<String>,
    },
    /// Typed tree mutation record; the host (not `adapter_actions`) applies/tags it per cohort.
    TreeDelta {
        upserted: Vec<TreeChange>,
        removed: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub struct SkillsCoglet {
    config: SkillsConfig,
}

impl SkillsCoglet {
    pub fn new(config: SkillsConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &SkillsConfig {
        &self.config
    }

    pub fn handle_with_store<S: SkillStore>(
        &self,
        events: &[Event<EventPayload<SkillsIn>>],
        store: &mut S,
        meta: StepMeta,
    ) -> Result<Effects<SkillsOut>, ActorException> {
        let mut fx = Effects::new();
        let engine = SkillsEngine::new();
        let mut tracker = Tracker::new(store);
        let mut m = load_meta(&mut tracker).map_err(corrupt)?;
        let mut tel = load_telemetry(&mut tracker).map_err(corrupt)?;
        let tel_before = tel.clone();
        let mut meta_dirty = false;

        for ev in events {
            let now = ev.logical_time;
            if now > m.last_logical_ms {
                m.last_logical_ms = now;
                meta_dirty = true;
            }
            if ev.step > m.last_step {
                m.last_step = ev.step;
                meta_dirty = true;
            }
            match &ev.payload {
                EventPayload::Msg(msg) => {
                    self.handle_msg(
                        &engine,
                        msg,
                        ev,
                        &mut tracker,
                        &mut m,
                        &mut tel,
                        &mut fx,
                        &mut meta_dirty,
                    )?;
                }
                EventPayload::Timer { timer_id, .. } => {
                    self.handle_tick(
                        &engine,
                        timer_id,
                        ev.logical_time,
                        &mut tracker,
                        &mut m,
                        &mut tel,
                        &mut fx,
                        &mut meta_dirty,
                    )?;
                }
                EventPayload::LlmReply { request_id, .. } => {
                    self.handle_llm(request_id, &mut fx);
                }
                _ => {}
            }
        }

        // Arm the maintenance timer lazily when a *request* arrives and none is pending. A step that
        // only delivered a timer never re-arms here (an idle tick must not churn). A timer a whole
        // interval overdue is taken as lost (an aborted step consumes it) and replaced.
        let had_request = events.iter().any(|e| {
            matches!(&e.payload, EventPayload::Msg(m) if !matches!(m, SkillsIn::MaintenanceTick { .. }))
        });
        let lost = m.last_logical_ms
            > m.next_maintenance_ms
                .saturating_add(self.config.maintenance_interval_ms);
        if (m.pending_timer.is_none() || lost)
            && self.config.maintenance_interval_ms > 0
            && had_request
        {
            let deliver = m
                .last_logical_ms
                .saturating_add(self.config.maintenance_interval_ms);
            let id = StepContext::derive_id("skills-maint", meta.seed, meta.step, m.counter as u32);
            m.counter += 1;
            m.pending_timer = Some(id.clone());
            m.next_maintenance_ms = deliver;
            fx.timers.push(TimerRequest {
                timer_id: id,
                deliver_at_ms: deliver,
            });
            meta_dirty = true;
        }

        if tel != tel_before {
            save_telemetry(&mut tracker, &mut tel).map_err(corrupt)?;
        }
        if meta_dirty {
            save_meta(&mut tracker, &m).map_err(corrupt)?;
        }
        let (upserted, removed) = tracker.into_delta();
        if !upserted.is_empty() || !removed.is_empty() {
            fx.outputs.push(SkillsOut::TreeDelta { upserted, removed });
        }
        Ok(fx)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_msg<S: SkillStore>(
        &self,
        engine: &SkillsEngine,
        msg: &SkillsIn,
        ev: &Event<EventPayload<SkillsIn>>,
        store: &mut Tracker<'_, S>,
        m: &mut Meta,
        tel: &mut Telemetry,
        fx: &mut Effects<SkillsOut>,
        meta_dirty: &mut bool,
    ) -> Result<(), ActorException> {
        let rejected = |e: EngineError| SkillsOut::Rejected {
            reason: e.to_string(),
        };
        match msg {
            SkillsIn::Summary => match engine.summary(store) {
                Ok((s, _)) => fx.outputs.push(SkillsOut::Summary(s)),
                Err(e) => fx.outputs.push(rejected(e)),
            },
            SkillsIn::Search(req) => match engine.search(store, req) {
                Ok((hits, d)) => {
                    tel.apply(&d);
                    fx.outputs.push(SkillsOut::SearchResult(hits));
                }
                Err(e) => fx.outputs.push(rejected(e)),
            },
            SkillsIn::Uri { raw, scope, hop } => {
                match engine.dispatch_uri(store, raw, scope.as_ref(), *hop) {
                    Ok((r, d)) => {
                        tel.apply(&d);
                        fx.outputs.push(SkillsOut::UriResult(Box::new(r)));
                    }
                    Err(e) => fx.outputs.push(rejected(e)),
                }
            }
            SkillsIn::Read { path } => match engine.read(store, path) {
                Ok((r, d)) => {
                    tel.apply(&d);
                    fx.outputs.push(SkillsOut::Read(Box::new(r)));
                }
                Err(e) => fx.outputs.push(rejected(e)),
            },
            SkillsIn::ResolveDeps { path } => match engine.resolve_deps(store, path) {
                Ok((r, d)) => {
                    tel.apply(&d);
                    fx.outputs.push(SkillsOut::Deps(r));
                }
                Err(e) => fx.outputs.push(rejected(e)),
            },
            SkillsIn::PutSkill {
                record,
                expected_revision,
            } => {
                let mark = store.checkpoint();
                match engine.put_skill(store, record.clone(), *expected_revision) {
                    Ok(r) => fx.outputs.push(SkillsOut::Put {
                        path: r.path,
                        revision: r.revision,
                    }),
                    Err(EngineError::Store(e)) => return Err(corrupt(EngineError::Store(e))),
                    Err(e) => {
                        store.rollback(mark)?;
                        fx.outputs.push(rejected(e));
                    }
                }
            }
            SkillsIn::DeprecateSkill { path } => {
                let mark = store.checkpoint();
                match engine.deprecate_skill(store, path) {
                    Ok(()) => fx
                        .outputs
                        .push(SkillsOut::Deprecated { path: path.clone() }),
                    Err(EngineError::Store(e)) => return Err(corrupt(EngineError::Store(e))),
                    Err(e) => {
                        store.rollback(mark)?;
                        fx.outputs.push(rejected(e));
                    }
                }
            }
            SkillsIn::ImportPack { pack_id, records } => {
                let mark = store.checkpoint();
                match engine.import_pack(store, pack_id, records.clone()) {
                    Ok(count) => fx.outputs.push(SkillsOut::PackImported {
                        pack_id: pack_id.clone(),
                        count,
                    }),
                    Err(EngineError::Store(e)) => return Err(corrupt(EngineError::Store(e))),
                    Err(e) => {
                        store.rollback(mark)?;
                        fx.outputs.push(rejected(e));
                    }
                }
            }
            SkillsIn::RenameOrMerge { old, new } => {
                let mark = store.checkpoint();
                match engine.rename_or_merge(store, old, new) {
                    Ok(()) => fx.outputs.push(SkillsOut::Renamed {
                        old: old.clone(),
                        new: new.clone(),
                    }),
                    Err(EngineError::Store(e)) => return Err(corrupt(EngineError::Store(e))),
                    Err(e) => {
                        store.rollback(mark)?;
                        fx.outputs.push(rejected(e));
                    }
                }
            }
            SkillsIn::RecordOutcome(outcome) => {
                let mark = store.checkpoint();
                match engine.record_outcome(store, tel, outcome) {
                    Ok(OutcomeResult::Applied {
                        health_before,
                        health_after,
                    }) => {
                        fx.outputs.push(SkillsOut::Outcome {
                            path: outcome.path.clone(),
                            result: "applied".into(),
                        });
                        if health_before != health_after {
                            self.health_transition(&outcome.path, health_before, health_after, fx);
                        }
                    }
                    Ok(OutcomeResult::Duplicate) => {
                        fx.outputs.push(SkillsOut::Outcome {
                            path: outcome.path.clone(),
                            result: "duplicate".into(),
                        });
                    }
                    Ok(OutcomeResult::StaleRevision { actual }) => {
                        fx.outputs.push(SkillsOut::Outcome {
                            path: outcome.path.clone(),
                            result: format!("stale_revision:{actual}"),
                        });
                    }
                    Ok(OutcomeResult::UnknownSkill) => {
                        fx.outputs.push(SkillsOut::Outcome {
                            path: outcome.path.clone(),
                            result: "unknown_skill".into(),
                        });
                    }
                    Err(EngineError::Store(e)) => return Err(corrupt(EngineError::Store(e))),
                    Err(e) => {
                        store.rollback(mark)?;
                        fx.outputs.push(rejected(e));
                    }
                }
            }
            SkillsIn::RecordQueryBatch { deltas } => {
                for d in deltas {
                    tel.apply(d);
                }
                fx.outputs.push(SkillsOut::Ack);
            }
            SkillsIn::BootSync { rev } | SkillsIn::NotifyCorpusUpdated { rev, .. }
                if rev.len() > MAX_REV_BYTES =>
            {
                // `rev` is kept in `index/meta.json`, which has a fixed budget.
                fx.outputs.push(SkillsOut::Rejected {
                    reason: format!("rev exceeds {MAX_REV_BYTES} bytes"),
                });
            }
            SkillsIn::BootSync { rev } => {
                m.last_corpus_rev = Some(rev.clone());
                *meta_dirty = true;
                fx.outputs.push(SkillsOut::Synced { rev: rev.clone() });
            }
            SkillsIn::NotifyCorpusUpdated {
                rev,
                source_changed,
            } => {
                if *source_changed && m.last_corpus_rev.as_deref() != Some(rev.as_str()) {
                    m.last_corpus_rev = Some(rev.clone());
                    *meta_dirty = true;
                    fx.outputs.push(SkillsOut::Synced { rev: rev.clone() });
                }
            }
            SkillsIn::MaintenanceTick { timer_id } => {
                self.handle_tick(
                    engine,
                    timer_id,
                    ev.logical_time,
                    store,
                    m,
                    tel,
                    fx,
                    meta_dirty,
                )?;
            }
            SkillsIn::LlmCompleted { request_id, .. } => {
                self.handle_llm(request_id, fx);
            }
        }
        Ok(())
    }

    fn health_transition(
        &self,
        path: &str,
        before: HealthStatus,
        after: HealthStatus,
        fx: &mut Effects<SkillsOut>,
    ) {
        let (sev, kind, word) = match after {
            HealthStatus::Degraded if before == HealthStatus::Healthy => {
                (AlarmSeverity::Warning, "skill_degraded", "degraded")
            }
            HealthStatus::Quarantined => {
                (AlarmSeverity::Critical, "skill_quarantined", "quarantined")
            }
            _ => return,
        };
        fx.alarms.push(Alarm {
            source: self.config.addr.clone(),
            severity: sev,
            kind: AlarmKind::Custom(kind.into()),
            summary: format!("skill `{path}` {word}"),
        });
        fx.outputs.push(SkillsOut::RepairSuggested {
            path: path.to_owned(),
            reason: format!("health {before:?} -> {after:?}"),
        });
    }

    fn handle_llm(&self, _request_id: &str, _fx: &mut Effects<SkillsOut>) {
        // Phase 1a issues no LLM requests; replies (native or message-plane) are accepted as no-ops.
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_tick<S: SkillStore>(
        &self,
        engine: &SkillsEngine,
        timer_id: &str,
        now_ms: u64,
        store: &mut Tracker<'_, S>,
        m: &mut Meta,
        tel: &mut Telemetry,
        fx: &mut Effects<SkillsOut>,
        meta_dirty: &mut bool,
    ) -> Result<(), ActorException> {
        // Only our own outstanding timer fires maintenance; stale/unknown ids are ignored.
        if m.pending_timer.as_deref() != Some(timer_id) {
            return Ok(());
        }
        m.pending_timer = None;
        *meta_dirty = true;
        engine.flush_telemetry(store, tel).map_err(corrupt)?;
        self.consolidation_scan(engine, store, m, tel, fx)?;
        // Re-arm only when there is something left to watch: no idle churn on an empty corpus.
        let busy = !engine.all_effective(store).map_err(corrupt)?.is_empty() || !tel.is_empty();
        if busy {
            let deliver = now_ms
                .max(m.last_logical_ms)
                .saturating_add(self.config.maintenance_interval_ms);
            let id = StepContext::derive_id(
                "skills-maint",
                m.last_step,
                m.last_logical_ms,
                m.counter as u32,
            );
            m.counter += 1;
            m.pending_timer = Some(id.clone());
            m.next_maintenance_ms = deliver;
            fx.timers.push(TimerRequest {
                timer_id: id,
                deliver_at_ms: deliver,
            });
        }
        Ok(())
    }

    fn consolidation_scan<S: SkillStore>(
        &self,
        engine: &SkillsEngine,
        store: &mut Tracker<'_, S>,
        m: &mut Meta,
        tel: &mut Telemetry,
        fx: &mut Effects<SkillsOut>,
    ) -> Result<(), ActorException> {
        let cfg = &self.config;
        let records = engine.all_effective(store).map_err(corrupt)?;

        let mut proposals = Proposals {
            meta: m,
            fx,
            left: MAX_PROPOSAL_BYTES,
        };
        // Telemetry-derived proposals go first: the corpus cannot reproduce them.

        // 1. Query-miss gaps.
        let gaps: Vec<(String, u64)> = tel
            .query_misses
            .iter()
            .filter(|(_, n)| **n >= cfg.miss_gap_threshold)
            .map(|(k, n)| (k.clone(), *n))
            .collect();
        for (q, n) in gaps {
            let mut end = q.len().min(MAX_GAP_QUERY_BYTES);
            while !q.is_char_boundary(end) {
                end -= 1;
            }
            let out = SkillsOut::GapDetected {
                query: q[..end].to_owned(),
                misses: n,
            };
            if proposals.offer(&format!("gap:{q}"), out) != Offer::NoRoom {
                tel.query_misses.remove(&q);
            }
        }

        // 2. Co-usage macro candidates.
        let hot: Vec<String> = tel
            .co_usage
            .iter()
            .filter(|(_, n)| **n >= cfg.co_usage_macro_threshold)
            .map(|(k, _)| k.clone())
            .collect();
        for pair in hot {
            let out = SkillsOut::ConsolidationProposed {
                reason: ConsolidationReason::CoUsageMacro,
                paths: pair.split('|').map(str::to_owned).collect(),
            };
            if proposals.offer(&format!("macro:{pair}"), out) != Offer::NoRoom {
                tel.co_usage.remove(&pair);
            }
        }

        // 3. Category bloat.
        let mut per_cat: std::collections::BTreeMap<&str, Vec<&SkillRecord>> = Default::default();
        for r in &records {
            per_cat.entry(r.category.as_str()).or_default().push(r);
        }
        for (cat, rs) in &per_cat {
            if rs.len() > cfg.category_bloat_threshold {
                let out = SkillsOut::ConsolidationProposed {
                    reason: ConsolidationReason::CategoryBloat,
                    paths: rs
                        .iter()
                        .take(MAX_PROPOSAL_PATHS)
                        .map(|r| r.canonical_path.clone())
                        .collect(),
                };
                proposals.offer(&format!("bloat:{cat}"), out);
            }
        }

        // 4. Duplicate overlap (integer Jaccard over title+description+tags tokens, per category).
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        for rs in per_cat.values() {
            // Token sets are computed once per record, not once per pair.
            let sets: Vec<BTreeSet<String>> = rs.iter().map(|r| token_set(r)).collect();
            for i in 0..rs.len() {
                for j in (i + 1)..rs.len() {
                    let a = &sets[i];
                    let b = &sets[j];
                    let inter = a.intersection(b).count() as u64;
                    let uni = a.union(b).count() as u64;
                    if uni == 0 {
                        continue;
                    }
                    let permille = (inter * 1000 / uni) as u32;
                    if permille >= cfg.duplicate_overlap_permille {
                        pairs.push((&rs[i].canonical_path, &rs[j].canonical_path));
                    }
                }
            }
        }
        // There can be more pairs than `MAX_REPORTED` remembers, so each pair is visited once per
        // pass, over as many ticks as the budget needs. A changed pair set starts a new pass from
        // where the last one got to, so that steady changes cannot starve the later pairs.
        if pairs.is_empty() {
            proposals.meta.dup_pass = None;
            return Ok(());
        }
        pairs.sort_unstable();
        let digest = pairs_digest(&pairs);
        let mut pass = proposals.meta.dup_pass.take().unwrap_or_default();
        if pass.digest != digest {
            pass.digest = digest;
            pass.left = pairs.len() as u64;
        }
        let start = pass.after.as_ref().map_or(0, |(x, y)| {
            pairs.partition_point(|p| *p <= (x.as_str(), y.as_str()))
        });
        let left = usize::try_from(pass.left).unwrap_or(usize::MAX);
        for &(x, y) in pairs.iter().cycle().skip(start).take(left) {
            let out = SkillsOut::ConsolidationProposed {
                reason: ConsolidationReason::DuplicateOverlap,
                paths: vec![x.to_owned(), y.to_owned()],
            };
            if !proposals.offer(&format!("dup:{x}|{y}"), out) {
                break;
            }
            pass.after = Some((x.to_owned(), y.to_owned()));
            pass.left -= 1;
        }
        proposals.meta.dup_pass = Some(pass);
        Ok(())
    }
}

/// One tick's proposals. Only an emitted key is marked reported.
struct Proposals<'a> {
    meta: &'a mut Meta,
    fx: &'a mut Effects<SkillsOut>,
    left: usize,
}

impl Proposals<'_> {
    /// `false` when `out` does not fit this tick. An already reported key needs no room.
    fn offer(&mut self, key: &str, out: SkillsOut) -> bool {
        if self.meta.is_reported(key) {
            return true;
        }
        let len = serde_json::to_vec(&out).map_or(usize::MAX, |b| b.len());
        if len > self.left {
            return false;
        }
        self.left -= len;
        self.meta.mark_reported(key);
        self.fx.outputs.push(out);
        true
    }
}

fn token_set(r: &SkillRecord) -> BTreeSet<String> {
    format!("{} {} {}", r.title, r.description, r.tags.join(" "))
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() > 1)
        .map(str::to_ascii_lowercase)
        .collect()
}

fn corrupt(e: EngineError) -> ActorException {
    ActorException {
        kind: ExceptionKind::CorruptState,
        message: e.to_string(),
        retryable: false,
    }
}

impl Actor for SkillsCoglet {
    type In = SkillsIn;
    type Out = SkillsOut;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<SkillsIn>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<SkillsOut>, ActorException> {
        let meta = StepMeta {
            step: ctx.step(),
            logical_time: ctx.logical_time(),
            seed: ctx.seed(),
        };
        let mut store = StepContextStore::new(ctx);
        self.handle_with_store(events, &mut store, meta)
    }
}

// ---------------------------------------------------------------- change tracking store wrapper

/// Wraps a store, recording every write/remove so the step can emit one typed `TreeDelta`, and
/// supporting an in-step rollback of a failed multi-file mutation.
struct Tracker<'a, S: SkillStore> {
    inner: &'a mut S,
    /// Ordered undo log: (path, previous raw bytes).
    undo: Vec<(String, Option<Vec<u8>>)>,
}

impl<'a, S: SkillStore> Tracker<'a, S> {
    fn new(inner: &'a mut S) -> Self {
        Self {
            inner,
            undo: Vec::new(),
        }
    }

    fn checkpoint(&self) -> usize {
        self.undo.len()
    }

    fn rollback(&mut self, mark: usize) -> Result<(), ActorException> {
        while self.undo.len() > mark {
            let (path, prev) = self.undo.pop().expect("len > mark");
            let r = match prev {
                Some(b) => self.inner.put(&path, &b),
                None => self.inner.remove(&path),
            };
            r.map_err(|e| corrupt(EngineError::Store(e)))?;
        }
        Ok(())
    }

    /// Net change set against the pre-step state.
    fn into_delta(self) -> (Vec<TreeChange>, Vec<String>) {
        let mut first: std::collections::BTreeMap<String, Option<Vec<u8>>> = Default::default();
        for (p, prev) in self.undo {
            first.entry(p).or_insert(prev);
        }
        let inner = self.inner;
        let mut upserted = Vec::new();
        let mut removed = Vec::new();
        for (path, before) in first {
            // Compare in the host's view: a tombstone reads as absent on both sides.
            let before_visible = before
                .as_deref()
                .filter(|b| *b != crate::store::TOMBSTONE_BYTES);
            let after = inner.get(&path).ok().flatten();
            match after {
                Some(bytes) => {
                    if before_visible != Some(bytes.as_slice()) {
                        upserted.push(TreeChange { path, bytes });
                    }
                }
                None => {
                    if before_visible.is_some() {
                        removed.push(path);
                    }
                }
            }
        }
        (upserted, removed)
    }
}

impl<S: SkillStore> crate::store::ReadOnlySkillStore for Tracker<'_, S> {
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, crate::store::StoreError> {
        self.inner.get_raw(rel_path)
    }
}

impl<S: SkillStore> SkillStore for Tracker<'_, S> {
    fn put(&mut self, rel_path: &str, bytes: &[u8]) -> Result<(), crate::store::StoreError> {
        let prev = self.inner.get_raw(rel_path)?;
        self.inner.put(rel_path, bytes)?;
        self.undo.push((rel_path.to_owned(), prev));
        Ok(())
    }
    fn remove(&mut self, rel_path: &str) -> Result<(), crate::store::StoreError> {
        let prev = self.inner.get_raw(rel_path)?;
        self.inner.remove(rel_path)?;
        self.undo.push((rel_path.to_owned(), prev));
        Ok(())
    }
}
