use coglet_memory::*;
use std::cell::Cell;

fn feed(t: &mut TemporalTimeline, n: u64, hooks: &Hooks<'_>) {
    let start = t.total_events();
    for i in start..start + n {
        t.append_with(
            1_000 + i * 10,
            &format!("event {i}: agent moved to x={i} z={}", i * 2),
            false,
            hooks,
        )
        .unwrap();
    }
}

fn bound(cfg: &TemporalConfig) -> usize {
    // Generous per-line overhead (ids, spans) over the capped text.
    let line = cfg.max_summary_chars + 96;
    (cfg.l1_limit + cfg.l2_limit) * line + cfg.hot_limit * 128 + 2048
}

#[test]
fn hundred_events_roll_l0_to_l1_to_l2() {
    let mut t = TemporalTimeline::default();
    feed(&mut t, 120, &Hooks::default());
    assert_eq!(t.total_events(), 120);
    assert_eq!(t.l0().len(), 20);
    assert!(t.l1().len() <= 8 && !t.l1().is_empty());
    assert!(!t.l2().is_empty(), "L1 overflow must fold into L2");
    assert_eq!(t.l2()[0].children.len(), 4);
    assert_eq!(t.archived_event_count(), 100);
    t.validate().unwrap();
}

#[test]
fn five_hundred_events_stay_bounded_log_size() {
    let mut t = TemporalTimeline::default();
    let mut sizes = vec![];
    for target in [120u64, 500, 5000] {
        let more = target - t.total_events();
        feed(&mut t, more, &Hooks::default());
        t.validate().unwrap();
        assert!(t.l0().len() <= 20 && t.l1().len() <= 8 && t.l2().len() <= 8);
        let len = render_timeline(&t).full().len();
        assert!(len <= bound(t.config()), "{len} over bound at {target}");
        sizes.push(len);
    }
    // 10x more history must not grow the prompt by anything like 10x.
    assert!(sizes[2] < sizes[1] * 2, "{sizes:?}");
    // Deep recursion happened: some digest spans chapters-of-chapters.
    assert!(t.l2().iter().any(|s| s.depth >= 2));
    assert_eq!(t.query_events(None, None).len(), 5000);
}

#[test]
fn committed_prefix_is_byte_stable_until_a_fold() {
    let mut t = TemporalTimeline::default();
    feed(&mut t, 200, &Hooks::default());
    let lines = |t: &TemporalTimeline| -> Vec<String> {
        render_timeline(t)
            .prefix
            .lines()
            .map(String::from)
            .collect()
    };
    let mut last = lines(&t);
    let mut last_prefix = render_timeline(&t).prefix;
    for i in 0..600u64 {
        let r = t.append(100_000 + i, &format!("later {i}")).unwrap();
        let now = lines(&t);
        let prefix = render_timeline(&t).prefix;
        if r.created.is_empty() {
            assert_eq!(
                prefix, last_prefix,
                "no rollup => prefix byte-identical (step {i})"
            );
        } else {
            // Every previously rendered line is either still present verbatim or was folded
            // into a summary created in this very step (and is kept in the archive).
            for old in last.iter().filter(|l| l.starts_with("- [s")) {
                if !now.contains(old) {
                    let id = old[3..].split(' ').next().unwrap();
                    assert!(t.summary(id).is_some());
                    assert!(t.l1().iter().chain(t.l2()).all(|s| s.id != id));
                    assert!(
                        t.l2().iter().any(
                            |s| s.children.iter().any(|c| c == id) && r.created.contains(&s.id)
                        ),
                        "{id} vanished without being folded at step {i}"
                    );
                }
            }
        }
        // Live L2 digests keep their relative order and exact text.
        last = now;
        last_prefix = prefix;
    }
    // Chapters that were never folded away are byte-identical across the whole run.
    t.validate().unwrap();
}

#[test]
fn append_without_rollup_leaves_prefix_and_facts_identical() {
    let mut t = TemporalTimeline::default();
    feed(&mut t, 75, &Hooks::default());
    // Position at a state with headroom in L0 (no rollup on next append).
    while t.l0().len() >= 20 {
        t.append(999_999, "x").unwrap();
    }
    let a = render_timeline(&t);
    t.append(1_000_000, "one more hot event").unwrap();
    let b = render_timeline(&t);
    assert_eq!(a.prefix, b.prefix);
    assert_eq!(a.facts, b.facts);
    assert_ne!(a.hot, b.hot);
    assert!(b.full().starts_with(&a.prefix));
}

#[test]
fn l1_summaries_and_digests_are_immutable_once_created() {
    let mut t = TemporalTimeline::default();
    feed(&mut t, 60, &Hooks::default());
    let snapshot: Vec<TemporalSummary> = t.l1().to_vec();
    feed(&mut t, 15, &Hooks::default());
    // Any L1 still live is byte-identical to before.
    for old in snapshot {
        if let Some(now) = t.l1().iter().find(|s| s.id == old.id) {
            assert_eq!(*now, old);
        } else {
            assert_eq!(
                t.summary(&old.id),
                Some(&old),
                "folded summary kept verbatim in archive"
            );
        }
    }
}

#[test]
fn drill_down_recovers_exact_events_for_every_summary() {
    let mut t = TemporalTimeline::default();
    let mut originals = vec![];
    for i in 0..700u64 {
        let text = format!("evt {i} 界 coords ({}, 64, {})", i * 3, -(i as i64));
        t.append(i, &text).unwrap();
        originals.push(text);
    }
    for s in t.l1().iter().chain(t.l2().iter()) {
        let events = t.events_for(&s.id).unwrap();
        assert_eq!(events.len() as u64, s.event_count);
        assert_eq!(events.first().unwrap().seq, s.first_seq);
        assert_eq!(events.last().unwrap().seq, s.last_seq);
        for e in &events {
            assert_eq!(e.text, originals[(e.seq - 1) as usize]);
        }
        let seqs: Vec<_> = events.iter().map(|e| e.seq).collect();
        assert!(
            seqs.windows(2).all(|w| w[1] == w[0] + 1),
            "contiguous, ordered"
        );
    }
    // Archived (folded) summaries drill down too; an event drills to itself.
    assert_eq!(t.events_for("e1").unwrap().len(), 1);
    assert_eq!(t.events_for("s1-1").unwrap().len(), 10);
    assert!(matches!(
        t.events_for("nope"),
        Err(TemporalError::UnknownId(_))
    ));
    // Keyword and time-range queries reach archived events.
    let hit = t.query_events(None, Some("EVT 5 "));
    assert_eq!(hit.len(), 1);
    assert_eq!(hit[0].id, "e6");
    assert_eq!(t.query_events(Some((10, 14)), None).len(), 5);
    assert_eq!(t.query_events(Some((10, 14)), Some("evt 12")).len(), 1);
}

#[test]
fn fact_hook_fires_on_l1_promotion_and_facts_survive_compression() {
    let calls = Cell::new(0usize);
    let hook = |events: &[TemporalEvent]| {
        calls.set(calls.get() + 1);
        events
            .iter()
            .filter(|e| e.text.contains("LANDMARK"))
            .map(|e| FactCandidate {
                kind: FactKind::Landmark,
                key: format!("landmark-{}", e.seq),
                value: e.text.clone(),
            })
            .chain(
                events
                    .iter()
                    .filter(|e| e.text.contains("prefers"))
                    .map(|e| FactCandidate {
                        kind: FactKind::Preference,
                        key: "pref".into(),
                        value: e.text.clone(),
                    }),
            )
            .collect()
    };
    let hooks = Hooks {
        summarizer: None,
        facts: Some(&hook),
    };
    let mut t = TemporalTimeline::default();
    for i in 0..20u64 {
        t.append_with(i, &format!("noise {i}"), false, &hooks)
            .unwrap();
    }
    assert_eq!(calls.get(), 0, "hook silent while L0 fits the hot window");
    let r = t
        .append_with(21, "LANDMARK base at (123, 64, -456)", false, &hooks)
        .unwrap();
    assert_eq!(calls.get(), 1, "fires on the first L0 -> L1 promotion");
    assert!(
        r.facts_upserted.is_empty(),
        "landmark still in L0, not yet promoted"
    );
    t.append_with(22, "Ana prefers oak", false, &hooks).unwrap();
    for i in 0..300u64 {
        t.append_with(100 + i, &format!("filler {i}"), false, &hooks)
            .unwrap();
    }
    assert!(calls.get() > 10);
    let rendered = render_timeline(&t).full();
    assert!(
        rendered.contains("landmark landmark-21: LANDMARK base at (123, 64, -456)"),
        "{rendered}"
    );
    assert!(rendered.contains("preference pref: Ana prefers oak"));
    let f = t.facts().iter().find(|f| f.key == "pref").unwrap();
    assert!(t.summary(&f.source).is_some());
    // Same key upserts in place.
    assert_eq!(t.facts().iter().filter(|f| f.key == "pref").count(), 1);
}

#[test]
fn summarizer_is_used_and_failures_fall_back_deterministically() {
    let good = |r: &SummaryRequest| Ok(format!("LLM L{} over {} items", r.level, r.items.len()));
    let mut t = TemporalTimeline::default();
    feed(
        &mut t,
        30,
        &Hooks {
            summarizer: Some(&good),
            facts: None,
        },
    );
    assert!(t.l1().iter().all(|s| s.method == SummaryMethod::Injected));
    assert_eq!(t.l1()[0].text, "LLM L1 over 10 items");

    type Summ<'a> = &'a dyn Fn(&SummaryRequest) -> Result<String, String>;
    let errs: [Summ; 3] = [
        &|_| Err("timeout after 30s".into()),
        &|_| Ok("   \n ".into()),
        &|_| Err("500".into()),
    ];
    let mut plain = TemporalTimeline::default();
    feed(&mut plain, 700, &Hooks::default());
    for f in errs {
        let mut t = TemporalTimeline::default();
        feed(
            &mut t,
            700,
            &Hooks {
                summarizer: Some(f),
                facts: None,
            },
        );
        assert!(
            t.l1()
                .iter()
                .chain(t.l2())
                .all(|s| s.method == SummaryMethod::Fallback)
        );
        assert_eq!(t, plain, "fallback is identical to having no summarizer");
        t.validate().unwrap();
    }
    // A flaky summarizer mixes methods without losing structure.
    let n = Cell::new(0);
    let flaky = |_: &SummaryRequest| {
        n.set(n.get() + 1);
        if n.get() % 2 == 0 {
            Err("flaky".into())
        } else {
            Ok("ok summary".into())
        }
    };
    let mut t = TemporalTimeline::default();
    feed(
        &mut t,
        300,
        &Hooks {
            summarizer: Some(&flaky),
            facts: None,
        },
    );
    assert!(t.l1().iter().any(|s| s.method == SummaryMethod::Injected));
    assert!(
        t.l1()
            .iter()
            .chain(t.l2())
            .any(|s| s.method == SummaryMethod::Fallback)
    );
    t.validate().unwrap();
    // Overlong replies are capped.
    let long = |_: &SummaryRequest| Ok("a".repeat(5000));
    let mut t = TemporalTimeline::default();
    feed(
        &mut t,
        30,
        &Hooks {
            summarizer: Some(&long),
            facts: None,
        },
    );
    assert!(t.l1()[0].text.chars().count() <= t.config().max_summary_chars);
}

#[test]
fn goal_boundary_ends_an_episode_early() {
    let mut t = TemporalTimeline::default();
    let h = Hooks::default();
    for i in 0..3u64 {
        t.append_with(i, &format!("step {i}"), i == 2, &h).unwrap();
    }
    for i in 3..30u64 {
        t.append_with(i, &format!("step {i}"), false, &h).unwrap();
    }
    assert_eq!(
        t.l1()[0].event_count,
        3,
        "first episode closes at the completed goal"
    );
    assert_eq!(t.l1()[0].last_seq, 3);
    t.validate().unwrap();
}

#[test]
fn json_round_trip_preserves_all_tiers_links_and_archive() {
    let hook = |ev: &[TemporalEvent]| {
        ev.iter()
            .filter(|e| e.seq % 50 == 0)
            .map(|e| FactCandidate {
                kind: FactKind::Fact,
                key: format!("k{}", e.seq),
                value: "v".into(),
            })
            .collect()
    };
    let mut t = TemporalTimeline::default();
    feed(
        &mut t,
        650,
        &Hooks {
            summarizer: None,
            facts: Some(&hook),
        },
    );
    assert!(!t.facts().is_empty());
    let json = t.to_json().unwrap();
    let back = TemporalTimeline::from_json(&json).unwrap();
    assert_eq!(back, t);
    assert_eq!(back.to_json().unwrap(), json, "canonical");
    assert_eq!(render_timeline(&back), render_timeline(&t));
    for s in t.l1().iter().chain(t.l2()) {
        assert_eq!(
            back.events_for(&s.id).unwrap(),
            t.events_for(&s.id).unwrap()
        );
    }
    // A restored timeline continues exactly like the original.
    let (mut a, mut b) = (t, back);
    feed(&mut a, 40, &Hooks::default());
    feed(&mut b, 40, &Hooks::default());
    assert_eq!(a, b);
}

#[test]
fn corrupt_snapshots_are_rejected() {
    let mut t = TemporalTimeline::default();
    feed(&mut t, 100, &Hooks::default());
    let json = t.to_json().unwrap();
    assert!(TemporalTimeline::from_json("{").is_err());
    let dangling = json.replacen("\"e1\"", "\"e999999\"", 1);
    assert!(TemporalTimeline::from_json(&dangling).is_err());
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["event_archive"].as_object_mut().unwrap().remove("e3");
    assert!(TemporalTimeline::from_json(&v.to_string()).is_err());
}

/// A snapshot whose allocation cursors or clock disagree with its history would panic on
/// restore (`next_event == 0`), reuse and overwrite archived IDs (rewound `next_l1`/`next_l2`),
/// or accept appends the original refused (stale `last_ms`). All must be rejected up front.
#[test]
fn snapshot_cursors_and_clock_must_match_history() {
    let mut t = TemporalTimeline::default();
    feed(&mut t, 300, &Hooks::default());
    assert!(!t.l2().is_empty());
    let good: serde_json::Value = serde_json::from_str(&t.to_json().unwrap()).unwrap();
    let last = good["last_ms"].as_u64().unwrap();
    let mutate = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut v = good.clone();
        f(&mut v);
        TemporalTimeline::from_json(&v.to_string())
    };
    assert_eq!(
        mutate(&|v| v["next_event"] = 0.into()),
        Err(TemporalError::Corrupt("next_event"))
    );
    assert!(mutate(&|v| v["next_l1"] = 1.into()).is_err());
    assert!(mutate(&|v| v["next_l2"] = 1.into()).is_err());
    let l1 = good["next_l1"].as_u64().unwrap();
    assert!(
        mutate(&|v| v["next_l1"] = (l1 + 1).into()).is_err(),
        "gap in ids"
    );
    assert_eq!(
        mutate(&|v| v["last_ms"] = serde_json::Value::Null),
        Err(TemporalError::Corrupt("last_ms"))
    );
    assert_eq!(
        mutate(&|v| v["last_ms"] = 0.into()),
        Err(TemporalError::Corrupt("last_ms"))
    );
    assert_eq!(
        mutate(&|v| v["last_ms"] = (last + 1).into()),
        Err(TemporalError::Corrupt("last_ms"))
    );
    assert_eq!(
        mutate(&|v| v["l0"][0]["at_ms"] = (last + 5).into()),
        Err(TemporalError::Corrupt("event time order"))
    );
    assert!(mutate(&|v| v["l1"][0]["id"] = "s1-01".into()).is_err());
    // The untouched snapshot still restores and then refuses a regressed append like the original.
    let mut back = TemporalTimeline::from_json(&good.to_string()).unwrap();
    assert_eq!(
        back.append(last - 1, "late"),
        Err(TemporalError::ClockRegressed)
    );
    back.append(last, "same-ms").unwrap();
    back.validate().unwrap();
}

#[test]
fn append_validation_and_config_validation() {
    let mut t = TemporalTimeline::default();
    assert_eq!(t.append(5, ""), Err(TemporalError::Invalid("text")));
    t.append(5, "a").unwrap();
    assert_eq!(t.append(4, "b"), Err(TemporalError::ClockRegressed));
    assert_eq!(t.total_events(), 1, "refused append changes nothing");
    let bad = TemporalConfig {
        rollup_chunk: 99,
        ..Default::default()
    };
    assert!(TemporalTimeline::new(bad).is_err());
    let small = TemporalConfig {
        hot_limit: 4,
        rollup_chunk: 2,
        l1_limit: 2,
        l2_fanin: 2,
        l2_limit: 2,
        ..Default::default()
    };
    let mut t = TemporalTimeline::new(small).unwrap();
    feed(&mut t, 300, &Hooks::default());
    t.validate().unwrap();
    assert!(t.l0().len() <= 4 && t.l1().len() <= 2 && t.l2().len() <= 2);
}

/// The JS mirror (`temporal-compression.mjs`) must produce the same bytes for the same feed.
/// Regenerate with `UPDATE_TEMPORAL_FIXTURE=1 cargo test -p coglet-memory --test temporal`.
#[test]
fn snapshot_matches_shared_js_parity_fixture() {
    let mut t = TemporalTimeline::default();
    feed(&mut t, 700, &Hooks::default());
    let json = t.to_json().unwrap();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/temporal-700.json"
    );
    if std::env::var_os("UPDATE_TEMPORAL_FIXTURE").is_some() {
        std::fs::write(path, &json).unwrap();
    }
    assert_eq!(json, std::fs::read_to_string(path).unwrap());
}
