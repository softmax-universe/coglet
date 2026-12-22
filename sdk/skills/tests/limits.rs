//! Byte-ceiling and delta-fidelity regressions for `coglet-skills` persisted documents.

use coglet_actors::{CogAddr, Effects, Event, EventPayload};
use coglet_skills::engine::{
    MAX_META_BYTES, MAX_REPORTED, MAX_SUMMARY_BYTES, MAX_SUMMARY_CATEGORIES, MAX_TELEMETRY_BYTES,
    META_PATH, OTHER_CATEGORY, TELEMETRY_PATH,
};
use coglet_skills::{
    ConsolidationReason, MemStore, OverlayStore, QueryTelemetryDelta, ScopeProfile, SkillKind,
    SkillOrigin, SkillPath, SkillRecord, SkillStatus, SkillStore, SkillsCoglet, SkillsConfig,
    SkillsIn, SkillsOut, StepMeta, TOMBSTONE_BYTES, Telemetry,
};

fn rec(path: &str) -> SkillRecord {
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
        deps: vec![],
        origin: SkillOrigin::Local,
        status: SkillStatus::Active,
        revision: 1,
        code_sha256: None,
        runtime_target: None,
        inline_payload: Some("payload".into()),
    }
}

fn put_msg(path: &str) -> SkillsIn {
    SkillsIn::PutSkill {
        record: rec(path),
        expected_revision: None,
    }
}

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

#[test]
fn meta_reported_is_bounded_so_many_distinct_gap_keys_never_wedge_the_coglet() {
    let mut config = cfg();
    config.miss_gap_threshold = 1;
    let c = SkillsCoglet::new(config);
    let mut s = MemStore::new();
    step_store(&c, &mut s, &[ev(1, 10, put_msg("git/pr"))]);
    // Far more distinct gap keys than `MAX_REPORTED`, each with a long query string.
    let total = MAX_REPORTED + 200;
    let mut step = 2u64;
    for chunk in 0..(total / 50 + 1) {
        let deltas: Vec<QueryTelemetryDelta> = (0..50)
            .map(|i| QueryTelemetryDelta {
                miss: Some(format!(
                    "missing-capability-number-{:04}-{}",
                    chunk * 50 + i,
                    "x".repeat(40)
                )),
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
        let tick = [Event::timer(
            format!("t{step}"),
            step,
            1_000_000 * step,
            9,
            timer,
        )];
        let meta = StepMeta::from_events(&tick, step);
        c.handle_with_store(&tick, &mut s, meta)
            .expect("maintenance must never wedge on meta size");
        step += 1;
    }
    let raw = &s.files[META_PATH];
    assert!(raw.len() <= MAX_META_BYTES, "{}", raw.len());
    let m: serde_json::Value = serde_json::from_slice(raw).unwrap();
    assert_eq!(m["reported"].as_array().unwrap().len(), MAX_REPORTED);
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
            &[ev(1 + i, 10 + i, put_msg(&format!("{cat}/skill")))],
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
    assert!(sum.categories.len() <= MAX_SUMMARY_CATEGORIES);
    assert_eq!(sum.categories.values().sum::<u64>(), 60);
    assert!(sum.categories.contains_key(OTHER_CATEGORY));
    assert!(s.files["index/summary.json"].len() <= MAX_SUMMARY_BYTES);
}

#[test]
fn tombstoned_paths_do_not_emit_spurious_removals_in_tree_delta() {
    let c = SkillsCoglet::new(cfg());
    // Seed a base tree with one skill; the upper layer has already tombstoned its category shard.
    let mut base = MemStore::new();
    step_store(&c, &mut base, &[ev(1, 10, put_msg("git/pr"))]);
    let mut upper = MemStore::new();
    upper
        .put("index/categories/git.json", TOMBSTONE_BYTES)
        .unwrap();
    let mut store = OverlayStore::new(base, upper);
    // Deprecating clears that shard again: from the host's view it was already absent, so it
    // must not be reported as a removal.
    let step = [ev(
        2,
        20,
        SkillsIn::DeprecateSkill {
            path: "git/pr".into(),
        },
    )];
    let fx = c
        .handle_with_store(&step, &mut store, StepMeta::from_events(&step, 2))
        .unwrap();
    for o in &fx.outputs {
        if let SkillsOut::TreeDelta { removed, .. } = o {
            assert!(
                !removed.contains(&"index/categories/git.json".to_owned()),
                "{removed:?}"
            );
        }
    }
}

#[test]
fn proposals_past_one_ticks_budget_are_delivered_by_later_ticks() {
    let mut config = cfg();
    config.miss_gap_threshold = 1;
    let c = SkillsCoglet::new(config);
    let mut s = MemStore::new();
    // 80 near-duplicates: 3160 pairs, more than one tick's budget and than `MAX_REPORTED`.
    for i in 0..80u64 {
        let msg = put_msg(&format!("dup/s{i:02}"));
        let SkillsIn::PutSkill { mut record, .. } = msg else {
            unreachable!()
        };
        record.title = "Alpha beta gamma delta epsilon".into();
        record.description = "alpha beta gamma delta epsilon zeta".into();
        step_store(
            &c,
            &mut s,
            &[ev(
                1 + i,
                10 + i,
                SkillsIn::PutSkill {
                    record,
                    expected_revision: None,
                },
            )],
        );
    }
    let miss = coglet_skills::QueryTelemetryDelta {
        miss: Some("no such thing".into()),
        ..Default::default()
    };
    step_store(
        &c,
        &mut s,
        &[ev(
            100,
            100,
            SkillsIn::RecordQueryBatch { deltas: vec![miss] },
        )],
    );
    let mut seen = std::collections::BTreeSet::new();
    for tick in 0..6u64 {
        let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
        let timer = m["pending_timer"].as_str().unwrap().to_owned();
        let now = 100_000 * (tick + 1);
        let fx = step_store(&c, &mut s, &[Event::timer("t", 200 + tick, now, 1, timer)]);
        let mut bytes = 0;
        for out in &fx.outputs {
            match out {
                SkillsOut::ConsolidationProposed { reason, paths } => {
                    bytes += serde_json::to_vec(out).unwrap().len();
                    if *reason == ConsolidationReason::DuplicateOverlap {
                        assert!(seen.insert(paths.clone()), "repeated {paths:?}");
                    }
                }
                SkillsOut::GapDetected { .. } => assert_eq!(tick, 0),
                _ => {}
            }
        }
        assert!(bytes <= coglet_skills::MAX_PROPOSAL_BYTES, "{bytes}");
        if tick == 0 {
            assert!(
                fx.outputs
                    .iter()
                    .any(|o| matches!(o, SkillsOut::GapDetected { .. }))
            );
            assert!(seen.len() < 3160);
        }
    }
    assert_eq!(seen.len(), 80 * 79 / 2);

    // The pass is complete: an unchanged corpus proposes nothing more, of any kind.
    for tick in 6..10u64 {
        let fx = fire(&c, &mut s, 200 + tick, 100_000 * (tick + 1));
        assert_eq!(proposals(&fx), 0, "tick {tick}");
    }

    // A new duplicate starts one more pass, which also ends.
    let mut record = rec("dup/zz");
    record.title = "Alpha beta gamma delta epsilon".into();
    record.description = "alpha beta gamma delta epsilon zeta".into();
    let put = SkillsIn::PutSkill {
        record,
        expected_revision: None,
    };
    step_store(&c, &mut s, &[ev(300, 1_100_000, put)]);
    let counts: Vec<usize> = (0..12u64)
        .map(|tick| {
            let now = 1_200_000 + 100_000 * tick;
            proposals(&fire(&c, &mut s, 301 + tick, now))
        })
        .collect();
    assert!(counts[0] > 0, "{counts:?}");
    assert!(counts[8..].iter().all(|n| *n == 0), "{counts:?}");
}

/// Delivers the pending maintenance timer.
fn fire(c: &SkillsCoglet, s: &mut MemStore, step: u64, now: u64) -> Effects<SkillsOut> {
    let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    let timer = m["pending_timer"].as_str().unwrap().to_owned();
    step_store(c, s, &[Event::timer("t", step, now, 1, timer)])
}

fn proposals(fx: &Effects<SkillsOut>) -> usize {
    fx.outputs
        .iter()
        .filter(|o| matches!(o, SkillsOut::ConsolidationProposed { .. }))
        .count()
}

#[test]
fn a_query_batch_with_very_many_reads_stays_bounded() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    let deltas: Vec<QueryTelemetryDelta> = (0..20)
        .map(|d| QueryTelemetryDelta {
            reads: (0..200).map(|i| format!("r/{d:02}-{i:03}")).collect(),
            ..Default::default()
        })
        .collect();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(1, 10, SkillsIn::RecordQueryBatch { deltas })],
    );
    assert!(matches!(&fx.outputs[0], SkillsOut::Ack));
    let raw = &s.files[TELEMETRY_PATH];
    assert!(raw.len() <= MAX_TELEMETRY_BYTES, "{}", raw.len());
    let tel: Telemetry = serde_json::from_slice(raw).unwrap();
    // Only the first 16 reads of a delta are paired, and trimming keeps what fits.
    assert!(!tel.co_usage.is_empty());
    assert!(tel.co_usage.keys().all(|k| !k.contains("-016")));
}

#[test]
fn a_long_error_kind_is_bounded_in_the_stats() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    step_store(&c, &mut s, &[ev(1, 10, put_msg("git/pr"))]);
    let outcome = SkillsIn::RecordOutcome(coglet_skills::Outcome {
        path: "git/pr".into(),
        revision: 1,
        episode: 1,
        call_seq: 1,
        success: false,
        aborted: false,
        score_permille: 0,
        duration_ms: 1,
        error_kind: Some("e".repeat(2048)),
        step: 2,
    });
    step_store(&c, &mut s, &[ev(2, 20, outcome)]);
    let stats: serde_json::Value = serde_json::from_slice(&s.files["stats/git/pr.json"]).unwrap();
    assert_eq!(stats["last_error_kind"], "e".repeat(64));
}
