//! Coglet, `ManagedCell`, `CogletGroup` and `SelfOptimizing` acceptance tests for `coglet-skills`.

use std::collections::BTreeMap;

use coglet_actors::{
    Actor, ActorException, AdaptedMember, AlarmKind, AlarmSeverity, CodeTreeHash, CogAddr, Coglet,
    CogletBundle, CogletGroup, CohortTag, Effects, Event, EventPayload, FactoryGateReport,
    ForkPolicy, GroupIn, GroupOut, GroupPatchEnvelope, GroupPatchPlan, ManagedCell, Manifest,
    MemberMutation, MemberWiring, MemoryWrite, OptIn, OptOut, PortSchema, ReplicaPolicy,
    SelfOptimizing, StepContext,
};
use coglet_skills::engine::{META_PATH, TELEMETRY_PATH};
use coglet_skills::{
    ConsolidationReason, MemStore, Outcome, ReadOnlySkillStore, ScopeProfile, SearchRequest,
    SkillKind, SkillOrigin, SkillPath, SkillRecord, SkillStats, SkillStatus, SkillsCoglet,
    SkillsConfig, SkillsIn, SkillsOut, StepMeta, Telemetry,
};

fn rec(path: &str, deps: &[&str]) -> SkillRecord {
    let sp = SkillPath::parse(path).unwrap();
    SkillRecord {
        path: path.to_owned(),
        canonical_path: sp.canonical_path().to_owned(),
        category: sp.category().to_owned(),
        title: format!("Title {}", sp.canonical_path().replace('/', " ")),
        description: format!("does {} things", sp.canonical_path().replace('/', " ")),
        tags: vec![],
        kind: SkillKind::Recipe,
        params_schema: serde_json::json!({"type":"object","properties":{}}),
        scope: ScopeProfile::default(),
        optional_ops: vec![],
        deps: deps.iter().map(|d| (*d).to_owned()).collect(),
        origin: SkillOrigin::Local,
        status: SkillStatus::Active,
        revision: 1,
        code_sha256: None,
        runtime_target: None,
        inline_payload: Some("payload".into()),
    }
}

fn outcome(path: &str, rev: u64, seq: u64, ok: bool) -> Outcome {
    Outcome {
        path: path.into(),
        revision: rev,
        episode: 1,
        call_seq: seq,
        success: ok,
        aborted: false,
        score_permille: if ok { 800 } else { -500 },
        duration_ms: 10,
        error_kind: if ok { None } else { Some("boom".into()) },
        step: seq,
    }
}

// ------------------------------------------------------------------ coglet

fn cfg() -> SkillsConfig {
    SkillsConfig::new(CogAddr::new("cog://test/skills"))
}

fn ev(step: u64, t: u64, msg: SkillsIn) -> Event<EventPayload<SkillsIn>> {
    Event::msg(format!("e{step}"), step, t, step + 100, None, msg)
}

fn step_store(
    c: &SkillsCoglet,
    s: &mut MemStore,
    evs: &[Event<EventPayload<SkillsIn>>],
) -> Effects<SkillsOut> {
    let meta = StepMeta::from_events(evs, 0);
    c.handle_with_store(evs, s, meta).unwrap()
}

/// Outputs other than the bookkeeping `TreeDelta` (meta/telemetry upserts).
fn domain_outputs(fx: &Effects<SkillsOut>) -> Vec<&SkillsOut> {
    fx.outputs
        .iter()
        .filter(|o| !matches!(o, SkillsOut::TreeDelta { .. }))
        .collect()
}

#[test]
fn coglet_holds_zero_heap_state_and_meta_lives_in_the_store() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(1, 1_000, SkillsIn::BootSync { rev: "rev1".into() })],
    );
    assert!(
        fx.outputs
            .iter()
            .any(|o| matches!(o, SkillsOut::Synced { rev } if rev == "rev1"))
    );
    let meta: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    assert_eq!(meta["last_corpus_rev"], "rev1");
    assert_eq!(meta["last_step"], 1);
    // A second, freshly built coglet sees the same persistent state (nothing lives on the value).
    let c2 = SkillsCoglet::new(cfg());
    let fx = step_store(
        &c2,
        &mut s,
        &[ev(
            2,
            2_000,
            SkillsIn::NotifyCorpusUpdated {
                rev: "rev1".into(),
                source_changed: true,
            },
        )],
    );
    assert!(domain_outputs(&fx).is_empty(), "unchanged rev is a no-op");
    let fx = step_store(
        &c2,
        &mut s,
        &[ev(
            3,
            3_000,
            SkillsIn::NotifyCorpusUpdated {
                rev: "rev2".into(),
                source_changed: true,
            },
        )],
    );
    assert!(matches!(&fx.outputs[0], SkillsOut::Synced { rev } if rev == "rev2"));
}

#[test]
fn coglet_mutation_emits_typed_tree_delta_and_never_adapter_actions() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    assert!(fx.adapter_actions.is_empty() && fx.adapter_reads.is_empty());
    assert!(matches!(&fx.outputs[0], SkillsOut::Put { revision: 1, .. }));
    let delta = fx.outputs.iter().find_map(|o| match o {
        SkillsOut::TreeDelta { upserted, removed } => Some((upserted, removed)),
        _ => None,
    });
    let (up, rm) = delta.expect("TreeDelta emitted");
    assert!(up.iter().any(|c| c.path == "skills/git/pr.json"));
    assert!(up.iter().any(|c| c.path == "index/summary.json"));
    assert!(rm.is_empty());
    // read-only queries produce no TreeDelta for the tree itself (only buffered telemetry/meta)
    let fx = step_store(
        &c,
        &mut s,
        &[ev(
            2,
            20,
            SkillsIn::Read {
                path: "git/pr".into(),
            },
        )],
    );
    let up: Vec<_> = fx
        .outputs
        .iter()
        .filter_map(|o| match o {
            SkillsOut::TreeDelta { upserted, .. } => {
                Some(upserted.iter().map(|c| c.path.clone()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert!(
        up.iter().all(|p| p == TELEMETRY_PATH || p == META_PATH),
        "{up:?}"
    );
    // rejected mutations roll their partial writes back
    let before = s.clone();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(
            3,
            30,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    assert!(matches!(&fx.outputs[0], SkillsOut::Rejected { .. }));
    let mut after = s.clone();
    for p in [META_PATH, TELEMETRY_PATH] {
        after.files.remove(p);
    }
    let mut b = before.clone();
    for p in [META_PATH, TELEMETRY_PATH] {
        b.files.remove(p);
    }
    assert_eq!(after, b);
}

#[test]
fn telemetry_is_buffered_in_one_file_and_flushed_on_maintenance_and_outcome() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    let stats_before = s.files.keys().filter(|k| k.starts_with("stats/")).count();
    let fx = step_store(
        &c,
        &mut s,
        &[
            ev(
                2,
                20,
                SkillsIn::Read {
                    path: "git/pr".into(),
                },
            ),
            ev(
                3,
                21,
                SkillsIn::Search(SearchRequest {
                    query: "git".into(),
                    limit: 4,
                    ..Default::default()
                }),
            ),
            ev(
                4,
                22,
                SkillsIn::Search(SearchRequest {
                    query: "nothingmatches".into(),
                    limit: 4,
                    ..Default::default()
                }),
            ),
        ],
    );
    assert_eq!(
        s.files.keys().filter(|k| k.starts_with("stats/")).count(),
        stats_before,
        "no stats write on query"
    );
    let tel: Telemetry = serde_json::from_slice(&s.files[TELEMETRY_PATH]).unwrap();
    assert_eq!(tel.read_count["git/pr"], 1);
    assert_eq!(tel.search_hits["git/pr"], 1);
    assert_eq!(tel.query_misses["nothingmatches"], 1);
    // the maintenance timer the first step armed fires: counters flush into stats/*.json
    let timer = fx
        .timers
        .first()
        .map(|t| t.timer_id.clone())
        .or_else(|| {
            let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
            m["pending_timer"].as_str().map(str::to_owned)
        })
        .expect("timer armed");
    let fx = step_store(&c, &mut s, &[Event::timer("t1", 5, 100_000, 7, timer)]);
    let st = SkillStats::decode(&s.files["stats/git/pr.json"]).unwrap();
    assert_eq!((st.read_count, st.search_hits), (1, 1));
    let tel: Telemetry = serde_json::from_slice(&s.files[TELEMETRY_PATH]).unwrap();
    assert!(tel.read_count.is_empty() && tel.search_hits.is_empty());
    assert_eq!(fx.timers.len(), 1, "re-arms while work remains");
    // RecordQueryBatch folds external deltas
    step_store(
        &c,
        &mut s,
        &[ev(
            6,
            100_001,
            SkillsIn::RecordQueryBatch {
                deltas: vec![coglet_skills::QueryTelemetryDelta {
                    reads: vec!["git/pr".into()],
                    ..Default::default()
                }],
            },
        )],
    );
    let tel: Telemetry = serde_json::from_slice(&s.files[TELEMETRY_PATH]).unwrap();
    assert_eq!(tel.read_count["git/pr"], 1);
    // RecordOutcome flushes the remaining buffer for that skill
    step_store(
        &c,
        &mut s,
        &[ev(
            7,
            100_002,
            SkillsIn::RecordOutcome(outcome("git/pr", 1, 1, true)),
        )],
    );
    let st = SkillStats::decode(&s.files["stats/git/pr.json"]).unwrap();
    assert_eq!(st.read_count, 2);
    assert_eq!(st.successes, 1);
}

#[test]
fn degrade_and_quarantine_emit_alarms_and_repair_suggestions() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    let mut alarms = vec![];
    let mut repairs = 0;
    for seq in 1..=6 {
        let fx = step_store(
            &c,
            &mut s,
            &[ev(
                10 + seq,
                100 + seq,
                SkillsIn::RecordOutcome(outcome("git/pr", 1, seq, false)),
            )],
        );
        alarms.extend(fx.alarms.clone());
        repairs += fx
            .outputs
            .iter()
            .filter(|o| matches!(o, SkillsOut::RepairSuggested { .. }))
            .count();
    }
    assert_eq!(alarms.len(), 2, "{alarms:?}");
    assert_eq!(alarms[0].kind, AlarmKind::Custom("skill_degraded".into()));
    assert_eq!(alarms[0].severity, AlarmSeverity::Warning);
    assert_eq!(
        alarms[1].kind,
        AlarmKind::Custom("skill_quarantined".into())
    );
    assert_eq!(alarms[1].severity, AlarmSeverity::Critical);
    assert_eq!(repairs, 2);
}

#[test]
fn consolidation_triggers_fire_once_and_idle_ticks_do_not_churn() {
    let mut config = cfg();
    config.category_bloat_threshold = 3;
    config.co_usage_macro_threshold = 2;
    config.miss_gap_threshold = 2;
    let c = SkillsCoglet::new(config);
    let mut s = MemStore::new();
    // empty corpus: arm timer, tick, and nothing is re-armed or written beyond meta
    let fx = step_store(&c, &mut s, &[ev(1, 10, SkillsIn::Summary)]);
    let timer = fx.timers[0].timer_id.clone();
    let fx = step_store(&c, &mut s, &[Event::timer("t", 2, 100_000, 1, timer)]);
    assert!(domain_outputs(&fx).is_empty() && fx.alarms.is_empty());
    assert!(fx.timers.is_empty(), "idle: no re-arm");

    // bloat: 4 skills in one category > 3, plus near-duplicate pair
    for (i, name) in ["dup/aa", "dup/bb", "dup/cc", "dup/dd"].iter().enumerate() {
        let mut r = rec(name, &[]);
        r.title = "Alpha beta gamma delta epsilon".into();
        r.description = "alpha beta gamma delta epsilon zeta".into();
        step_store(
            &c,
            &mut s,
            &[ev(
                10 + i as u64,
                200 + i as u64,
                SkillsIn::PutSkill {
                    record: r,
                    expected_revision: None,
                },
            )],
        );
    }
    // co-usage macro + gaps through query traffic
    for i in 0..2 {
        step_store(
            &c,
            &mut s,
            &[ev(
                30 + i,
                300 + i,
                SkillsIn::RecordQueryBatch {
                    deltas: vec![coglet_skills::QueryTelemetryDelta {
                        reads: vec!["dup/aa".into(), "dup/bb".into()],
                        miss: Some("no such thing".into()),
                        ..Default::default()
                    }],
                },
            )],
        );
    }
    let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    let timer = m["pending_timer"].as_str().unwrap().to_owned();
    let fx = step_store(&c, &mut s, &[Event::timer("t2", 40, 400_000, 2, timer)]);
    let kinds: Vec<_> = fx
        .outputs
        .iter()
        .filter_map(|o| match o {
            SkillsOut::ConsolidationProposed { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect();
    assert!(kinds.contains(&ConsolidationReason::CategoryBloat));
    assert!(kinds.contains(&ConsolidationReason::DuplicateOverlap));
    assert!(kinds.contains(&ConsolidationReason::CoUsageMacro));
    assert!(
        fx.outputs
            .iter()
            .any(|o| matches!(o, SkillsOut::GapDetected { misses: 2, .. }))
    );
    // next tick: already reported -> no repeat proposals (zero churn)
    let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    let timer = m["pending_timer"].as_str().unwrap().to_owned();
    let fx = step_store(&c, &mut s, &[Event::timer("t3", 41, 500_000, 3, timer)]);
    assert!(!fx.outputs.iter().any(|o| matches!(
        o,
        SkillsOut::ConsolidationProposed { .. } | SkillsOut::GapDetected { .. }
    )));
    // a stale/unknown timer id is ignored entirely
    let fx = step_store(&c, &mut s, &[Event::timer("t4", 42, 600_000, 4, "bogus")]);
    assert!(domain_outputs(&fx).is_empty() && fx.timers.is_empty());
}

#[test]
fn meta_reported_is_bounded_so_many_distinct_gap_keys_never_wedge_the_coglet() {
    let mut config = cfg();
    config.miss_gap_threshold = 1;
    let c = SkillsCoglet::new(config);
    let mut s = MemStore::new();
    step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    // Far more distinct gap keys than `MAX_REPORTED`, each with a long query string.
    let total = coglet_skills::engine::MAX_REPORTED + 200;
    let mut step = 2u64;
    for chunk in 0..(total / 50 + 1) {
        let deltas: Vec<_> = (0..50)
            .map(|i| coglet_skills::QueryTelemetryDelta {
                miss: Some(format!("missing-capability-number-{:04}-{}", chunk * 50 + i, "x".repeat(40))),
                ..Default::default()
            })
            .collect();
        step_store(
            &c,
            &mut s,
            &[ev(step, 100 + step, SkillsIn::RecordQueryBatch { deltas })],
        );
        step += 1;
        let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
        let timer = m["pending_timer"].as_str().unwrap().to_owned();
        let tick = [Event::timer(format!("t{step}"), step, 1_000_000 * step, 9, timer)];
        let meta = StepMeta::from_events(&tick, step);
        c.handle_with_store(&tick, &mut s, meta)
            .expect("maintenance must never wedge on meta size");
        step += 1;
    }
    let raw = &s.files[META_PATH];
    assert!(raw.len() <= coglet_skills::engine::MAX_META_BYTES, "{}", raw.len());
    let m: serde_json::Value = serde_json::from_slice(raw).unwrap();
    assert_eq!(
        m["reported"].as_array().unwrap().len(),
        coglet_skills::engine::MAX_REPORTED
    );
    // The coglet still serves requests afterwards.
    let fx = step_store(&c, &mut s, &[ev(step, 9_999_999_999, SkillsIn::Summary)]);
    assert!(matches!(&fx.outputs[0], SkillsOut::Summary(_)));
}

#[test]
fn summary_stays_under_its_ceiling_with_many_categories() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    for i in 0..60u64 {
        // 32-char category names are the worst case for the summary document.
        let cat = format!("category-with-a-long-name-{i:06}");
        assert_eq!(cat.len(), 32);
        let fx = step_store(
            &c,
            &mut s,
            &[ev(
                1 + i,
                10 + i,
                SkillsIn::PutSkill {
                    record: rec(&format!("{cat}/skill"), &[]),
                    expected_revision: None,
                },
            )],
        );
        assert!(
            matches!(&fx.outputs[0], SkillsOut::Put { .. }),
            "put {i} rejected: {:?}",
            fx.outputs
        );
    }
    let fx = step_store(&c, &mut s, &[ev(100, 1_000, SkillsIn::Summary)]);
    let SkillsOut::Summary(sum) = &fx.outputs[0] else {
        panic!("expected summary, got {:?}", fx.outputs)
    };
    assert_eq!(sum.total_active, 60);
    assert!(sum.categories.len() <= coglet_skills::engine::MAX_SUMMARY_CATEGORIES);
    assert_eq!(sum.categories.values().sum::<u64>(), 60);
    assert!(sum.categories.contains_key(coglet_skills::engine::OTHER_CATEGORY));
    assert!(s.files["index/summary.json"].len() <= coglet_skills::engine::MAX_SUMMARY_BYTES);
}

fn put_msg(path: &str) -> SkillsIn {
    SkillsIn::PutSkill {
        record: rec(path, &[]),
        expected_revision: None,
    }
}

#[test]
fn tombstoned_paths_do_not_emit_spurious_removals_in_tree_delta() {
    use coglet_skills::{OverlayStore, SkillStore};
    // A host-side overlay where the upper layer already holds a tombstone for a path: removing it
    // again within a step is not a change in the host's view, so no `removed` entry is reported.
    let mut base = MemStore::new();
    let c = SkillsCoglet::new(cfg());
    step_store(&c, &mut base, &[ev(1, 10, put_msg("git/pr"))]);
    let mut upper = MemStore::new();
    upper
        .put("index/categories/git.json", coglet_skills::TOMBSTONE_BYTES)
        .unwrap();
    let mut store = OverlayStore::new(base, upper);
    let step = [ev(2, 20, SkillsIn::DeprecateSkill { path: "git/pr".into() })];
    let fx = c
        .handle_with_store(&step, &mut store, StepMeta::from_events(&step, 2))
        .unwrap();
    for o in &fx.outputs {
        if let SkillsOut::TreeDelta { removed, .. } = o {
            assert!(!removed.contains(&"index/categories/git.json".to_owned()), "{removed:?}");
        }
    }
}

#[test]
fn message_plane_tick_and_llm_reply_are_handled_like_native_events() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    step_store(
        &c,
        &mut s,
        &[ev(
            2,
            20,
            SkillsIn::Read {
                path: "git/pr".into(),
            },
        )],
    );
    let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    let timer = m["pending_timer"].as_str().unwrap().to_owned();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(3, 90_000, SkillsIn::MaintenanceTick { timer_id: timer })],
    );
    assert!(
        s.files.contains_key("stats/git/pr.json"),
        "message-plane tick flushes telemetry"
    );
    assert_eq!(fx.timers.len(), 1);
    let reply = SkillsIn::LlmCompleted {
        request_id: "r".into(),
        correlation_id: "c".into(),
        reply: Err(coglet_actors::actor::LlmError {
            code: "x".into(),
            message: "y".into(),
            retryable: false,
        }),
    };
    assert!(
        step_store(&c, &mut s, &[ev(4, 90_001, reply)])
            .alarms
            .is_empty()
    );
    let native = Event {
        event_id: "n".into(),
        step: 5,
        logical_time: 90_002,
        seed: 1,
        sender: None,
        payload: EventPayload::LlmReply {
            request_id: "r".into(),
            correlation_id: "c".into(),
            reply: Err(coglet_actors::actor::LlmError {
                code: "x".into(),
                message: "y".into(),
                retryable: false,
            }),
        },
    };
    assert!(step_store(&c, &mut s, &[native]).alarms.is_empty());
}

// ------------------------------------------------------------------ actor / cell / group / optimizing

/// An actor that mutates skills and then raises, to prove `/data` rollback.
#[derive(Clone)]
struct Tripwire {
    inner: SkillsCoglet,
}

impl Actor for Tripwire {
    type In = SkillsIn;
    type Out = SkillsOut;
    fn handle(
        &mut self,
        events: &[Event<EventPayload<SkillsIn>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<SkillsOut>, ActorException> {
        let fx = self.inner.handle(events, ctx)?;
        if events.iter().any(|e| e.event_id == "boom") {
            return Err(ActorException {
                kind: coglet_actors::ExceptionKind::InvariantViolation,
                message: "boom after mutation".into(),
                retryable: false,
            });
        }
        Ok(fx)
    }
}

fn hash(tag: &str) -> CodeTreeHash {
    CodeTreeHash::from_bytes_sha256(tag.as_bytes())
}

#[test]
fn managed_cell_rolls_back_skill_state_on_actor_exception() {
    let mut cell = ManagedCell::new(
        CogAddr::new("cog://test/skills"),
        Manifest::minimal("skills"),
        hash("r0"),
        Tripwire {
            inner: SkillsCoglet::new(cfg()),
        },
    );
    cell.step(&[ev(
        1,
        10,
        SkillsIn::PutSkill {
            record: rec("git/pr", &[]),
            expected_revision: None,
        },
    )])
    .unwrap();
    assert!(cell.read_data("skills/git/pr.json").is_some());
    let snapshot_meta = cell.read_data(META_PATH).map(<[u8]>::to_vec);
    let mut boom = ev(
        2,
        20,
        SkillsIn::PutSkill {
            record: rec("git/branch", &[]),
            expected_revision: None,
        },
    );
    boom.event_id = "boom".into();
    assert!(cell.step(&[boom]).is_err());
    assert!(
        cell.read_data("skills/git/branch.json").is_none(),
        "mutation rolled back"
    );
    assert_eq!(cell.read_data(META_PATH).map(<[u8]>::to_vec), snapshot_meta);
    assert!(
        cell.read_data("skills/git/pr.json").is_some(),
        "prior committed state kept"
    );
    // Actor impl works directly against StepContext as well.
    let mut ctx = StepContext::new(CogAddr::new("cog://x"), 0, 5, 1, BTreeMap::new());
    let mut actor = SkillsCoglet::new(cfg());
    let fx = actor
        .handle(
            &[ev(
                1,
                5,
                SkillsIn::PutSkill {
                    record: rec("a/b", &[]),
                    expected_revision: None,
                },
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(fx.outputs[0], SkillsOut::Put { .. }));
    assert!(ctx.read_data("skills/a/b.json").is_some());
}

fn group_with_skills() -> CogletGroup<SkillsIn, SkillsOut> {
    let r0 = hash("g0");
    let mut group = CogletGroup::<SkillsIn, SkillsOut>::new(
        CogAddr::new("cog://test/group"),
        Manifest::minimal("group"),
        r0.clone(),
    );
    let schema = PortSchema {
        in_schema: "SkillsIn".into(),
        out_schema: "SkillsOut".into(),
    };
    group.insert_member(
        "skills",
        CogletBundle {
            code_rev: r0.clone(),
            manifest: Manifest::minimal("skills"),
            port_schema: schema,
        },
        ReplicaPolicy::Singleton,
        ForkPolicy::CoWForkable,
        Box::new(AdaptedMember::new(
            ManagedCell::new(
                CogAddr::new("cog://test/group/skills"),
                Manifest::minimal("skills"),
                r0,
                SkillsCoglet::new(cfg()),
            ),
            |m: &SkillsIn| Some(m.clone()),
            |o| o,
        )),
    );
    group
}

#[test]
fn coglet_group_delivers_maintenance_tick_and_llm_completed_on_the_message_plane() {
    let mut group = group_with_skills();
    let send = |g: &mut CogletGroup<SkillsIn, SkillsOut>, step: u64, t: u64, msg: SkillsIn| {
        g.step(&[Event::msg(
            format!("g{step}"),
            step,
            t,
            step,
            None,
            GroupIn::Targeted {
                member_id: "skills".into(),
                slot_id: None,
                msg,
            },
        )])
        .unwrap()
    };
    send(
        &mut group,
        0,
        10,
        SkillsIn::PutSkill {
            record: rec("git/pr", &[]),
            expected_revision: None,
        },
    );
    let fx = send(
        &mut group,
        1,
        20,
        SkillsIn::Read {
            path: "git/pr".into(),
        },
    );
    // the member armed a timer through its own effects; discover its id from the first step's timers
    assert!(fx.outputs.iter().any(|o| matches!(
        o,
        GroupOut::Domain {
            out: SkillsOut::Read(_),
            ..
        }
    )));
    let first = send(&mut group, 2, 30, SkillsIn::Summary);
    let _ = first;
    // a MaintenanceTick with an unknown id is a harmless no-op through the group
    let fx = send(
        &mut group,
        3,
        40,
        SkillsIn::MaintenanceTick {
            timer_id: "unknown".into(),
        },
    );
    assert!(fx.alarms.is_empty());
    let fx = send(
        &mut group,
        4,
        50,
        SkillsIn::LlmCompleted {
            request_id: "r".into(),
            correlation_id: "c".into(),
            reply: Err(coglet_actors::actor::LlmError {
                code: "x".into(),
                message: "m".into(),
                retryable: false,
            }),
        },
    );
    assert!(
        fx.outputs
            .iter()
            .all(|o| !matches!(o, GroupOut::MemberFaulted { .. }))
    );
}

#[test]
fn self_optimizing_canary_isolates_cow_fork_and_tags_tree_deltas_by_cohort() {
    let group = group_with_skills();
    let mut opt: SelfOptimizing<CogletGroup<SkillsIn, SkillsOut>, String> =
        SelfOptimizing::for_group(
            CogAddr::new("cog://test/self_opt"),
            group,
            |w: MemoryWrite| SkillsIn::BootSync { rev: w.record },
        );
    let msg = |m: SkillsIn| GroupIn::Targeted {
        member_id: "skills".into(),
        slot_id: None,
        msg: m,
    };
    // seed the LKG tree
    let seed = opt
        .step(&[Event::msg(
            "s0",
            0,
            10,
            1,
            None,
            OptIn::Domain {
                variant: None,
                msg: msg(SkillsIn::PutSkill {
                    record: rec("git/pr", &[]),
                    expected_revision: None,
                }),
            },
        )])
        .unwrap();
    assert!(seed.outputs.iter().any(|o| matches!(
        o,
        OptOut::Domain {
            variant_tag: CohortTag::Lkg(_),
            ..
        }
    )));

    let r1 = hash("g1");
    let schema = PortSchema {
        in_schema: "SkillsIn".into(),
        out_schema: "SkillsOut".into(),
    };
    let plan = GroupPatchEnvelope::ApplyGroupPlan(GroupPatchPlan {
        generation: 1,
        candidate_group_rev: r1.clone(),
        mutations: vec![MemberMutation::AddMember {
            member_id: "extra".into(),
            bundle: CogletBundle {
                code_rev: r1,
                manifest: Manifest::minimal("extra"),
                port_schema: schema,
            },
            replicas: ReplicaPolicy::Singleton,
            fork_policy: ForkPolicy::CoWForkable,
            wiring: MemberWiring::default(),
        }],
        updated_routes: BTreeMap::new(),
    });
    opt.start_group_canary(
        1,
        plan,
        &FactoryGateReport {
            candidate_id: "c".into(),
            build_passed: true,
            journal_replay_passed: true,
            cache_hit_preserved: true,
        },
        None,
    )
    .unwrap();

    // a canary-tagged mutation lands only in the CoW fork
    let out = opt
        .step(&[Event::msg(
            "c1",
            1,
            20,
            2,
            None,
            OptIn::Domain {
                variant: Some(CohortTag::Canary(1)),
                msg: msg(SkillsIn::PutSkill {
                    record: rec("canary/only", &[]),
                    expected_revision: None,
                }),
            },
        )])
        .unwrap();
    let delta_paths = |tag_is_canary: bool| -> Vec<String> {
        out.outputs
            .iter()
            .filter_map(|o| match o {
                OptOut::Domain {
                    variant_tag,
                    out:
                        GroupOut::Domain {
                            out: SkillsOut::TreeDelta { upserted, .. },
                            ..
                        },
                } if matches!(variant_tag, CohortTag::Canary(_)) == tag_is_canary => {
                    Some(upserted.iter().map(|c| c.path.clone()).collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect()
    };
    assert!(
        delta_paths(true).contains(&"skills/canary/only.json".to_owned()),
        "canary TreeDelta tagged Canary"
    );
    assert!(
        delta_paths(false).is_empty(),
        "nothing leaks into the LKG cohort"
    );

    // LKG reads do not see the canary-only skill
    let lkg = opt
        .step(&[Event::msg(
            "l1",
            2,
            30,
            3,
            None,
            OptIn::Domain {
                variant: None,
                msg: msg(SkillsIn::Read {
                    path: "canary/only".into(),
                }),
            },
        )])
        .unwrap();
    assert!(lkg.outputs.iter().any(|o| matches!(
        o,
        OptOut::Domain {
            variant_tag: CohortTag::Lkg(_),
            out: GroupOut::Domain {
                out: SkillsOut::Rejected { .. },
                ..
            }
        }
    )));
    // while the canary does
    let can = opt
        .step(&[Event::msg(
            "c2",
            3,
            40,
            4,
            None,
            OptIn::Domain {
                variant: Some(CohortTag::Canary(1)),
                msg: msg(SkillsIn::Read {
                    path: "canary/only".into(),
                }),
            },
        )])
        .unwrap();
    assert!(can.outputs.iter().any(|o| matches!(
        o,
        OptOut::Domain {
            variant_tag: CohortTag::Canary(1),
            out: GroupOut::Domain {
                out: SkillsOut::Read(_),
                ..
            }
        }
    )));
    // and the CoW fork inherited the LKG tree
    let can = opt
        .step(&[Event::msg(
            "c3",
            4,
            50,
            5,
            None,
            OptIn::Domain {
                variant: Some(CohortTag::Canary(1)),
                msg: msg(SkillsIn::Read {
                    path: "git/pr".into(),
                }),
            },
        )])
        .unwrap();
    assert!(can.outputs.iter().any(|o| matches!(
        o,
        OptOut::Domain {
            variant_tag: CohortTag::Canary(1),
            out: GroupOut::Domain {
                out: SkillsOut::Read(_),
                ..
            }
        }
    )));
}

#[test]
fn crate_has_no_forbidden_dependencies() {
    let manifest = include_str!("../Cargo.toml");
    for banned in [
        "rusqlite",
        "coglet-db",
        "coglet-hub",
        "coglet-llm",
        "tokio",
        "reqwest",
        "chrono",
    ] {
        assert!(
            !manifest.contains(banned),
            "{banned} must not be a dependency"
        );
    }
    let _ = ActorException {
        kind: coglet_actors::ExceptionKind::CorruptState,
        message: String::new(),
        retryable: false,
    };
    let _: Option<&dyn ReadOnlySkillStore> = None;
    let _ = SkillStatus::Active;
}
