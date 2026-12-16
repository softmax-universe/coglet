use coglet_surface_rust::recall_reinforcement::*;
use coglet_surface_rust::recall_selection::{self as selection, RecallQuery, DAY_MS};

fn initial(id: &str, kind: RecallMemoryKind, weight: u32) -> RecallInitialRecord {
    RecallInitialRecord {
        id: id.into(),
        text: "weekly owner review".into(),
        tags: vec!["owner".into()],
        weight_permille: weight,
        pinned: false,
        kind,
    }
}
fn start() -> RecallReinforcementSnapshot {
    initialize_recall_reinforcement(&[initial("ep", RecallMemoryKind::Episode, 1000)], 0).unwrap()
}

#[test]
fn episode_and_fact_initialization_matches_go_vectors() {
    use RecallMemoryKind::*;
    // Same independently specified integer vectors as Surface Go's
    // TestRecallReinforcementEpisodeFactInitialization.
    for (kind, weight, stability) in [
        (Episode, 1000, DAY_MS),
        (Fact, 1000, 4 * DAY_MS),
        (Episode, 1, 86_400),
        (Fact, 500, 2 * DAY_MS),
        (Fact, 100_000, 400 * DAY_MS),
    ] {
        let mut input = vec![initial("m", kind, weight)];
        input[0].pinned = true;
        let mut s = initialize_recall_reinforcement(&input, 17).unwrap();
        assert_eq!(s.clock_ms, 17);
        let row = &s.records[0];
        assert_eq!(
            (row.created_ms, row.record.last_used_ms, row.uses),
            (17, 17, 0)
        );
        assert_eq!(
            (row.kind, row.record.stability_ms, row.record.pinned),
            (kind, stability, true)
        );
        s.records[0].record.tags[0] = "changed".into();
        assert_eq!(input[0].tags[0], "owner");
    }
    for weight in [0, 100_001, u32::MAX] {
        assert!(initialize_recall_reinforcement(&[initial("m", Episode, weight)], 0).is_err());
    }
    let good = initial("ok", Episode, 1000);
    for bad in [
        good.clone(),
        initial("\n", Fact, 1000),
        RecallInitialRecord {
            text: String::new(),
            ..initial("bad", Fact, 1000)
        },
    ] {
        let input = vec![good.clone(), bad];
        let before = input.clone();
        assert!(initialize_recall_reinforcement(&input, 0).is_err());
        assert_eq!(input, before);
    }
}

#[test]
fn touch_growth_matches_fixed_point_vectors_and_ten_year_cap() {
    // Go TestRecallReinforcementRustGrowthVectors: exact sqrt/floor values,
    // including scaled elapsed saturation, zero forgetfulness and the ceiling.
    for (stability, now, forget, chance, grown) in [
        (DAY_MS, 0, 1000, 1_000_000, 86_400_000),
        (DAY_MS, DAY_MS, 1000, 900_000, 216_000_000),
        (DAY_MS, 7 * DAY_MS, 1000, 615_227, 585_065_808),
        (DAY_MS, 10 * DAY_MS, 1000, 546_711, 673_862_544),
        (4 * DAY_MS, 10 * DAY_MS, 1000, 793_945, 1_413_789_120),
        (DAY_MS, 10 * DAY_MS, 500, 678_400, 503_193_600),
        (DAY_MS, 10 * DAY_MS, 0, 1_000_000, 86_400_000),
        (1, u64::MAX, 1_000_000, 0, 16),
        (MAX_STABILITY_MS, u64::MAX, 1000, 269, MAX_STABILITY_MS),
    ] {
        let mut s = start();
        s.records[0].record.stability_ms = stability;
        let before = s.clone();
        let elapsed =
            (u128::from(now) * u128::from(forget) / 1000).min(u128::from(u64::MAX)) as u64;
        assert_eq!(selection::chance_ppm(elapsed, stability), chance);
        let n = touch_recall(&s, &["ep"], now, forget).unwrap();
        assert_eq!(
            (
                n.clock_ms,
                n.records[0].record.last_used_ms,
                n.records[0].uses
            ),
            (now, now, 1)
        );
        assert_eq!(n.records[0].record.stability_ms, grown);
        assert_eq!(s, before);
    }
    let mut s = start();
    for week in 1..=8 {
        s = touch_recall(&s, &["ep"], week * 7 * DAY_MS, 1000).unwrap();
    }
    assert!(selection::chance_ppm(90 * DAY_MS, s.records[0].record.stability_ms) > 750_000);
    s.records[0].uses = u32::MAX - 1;
    s = touch_recall(&s, &["ep"], u64::MAX, 1000).unwrap();
    assert_eq!(s.records[0].uses, u32::MAX);
    assert_eq!(
        touch_recall(&s, &["ep"], u64::MAX, 1000).unwrap().records[0].uses,
        u32::MAX
    );
}

#[test]
fn pinned_touch_updates_use_metadata_without_growth() {
    let mut s = start();
    s.records[0].record.pinned = true;
    s.records[0].uses = u32::MAX;
    let mut n = touch_recall(&s, &["ep"], u64::MAX, 1_000_000).unwrap();
    assert_eq!(n.records[0].record.stability_ms, DAY_MS);
    assert_eq!(n.records[0].record.last_used_ms, u64::MAX);
    assert_eq!(n.records[0].uses, u32::MAX);
    n.records[0].record.tags[0] = "changed".into();
    assert_eq!(s.records[0].record.tags[0], "owner");
    assert_eq!(s.records[0].record.last_used_ms, 0);
}

#[test]
fn invalid_untouched_row_or_touch_id_refuses_atomically() {
    type Mutation = fn(&mut RecallReinforcementSnapshot);
    let mutations: &[Mutation] = &[
        |s| s.records[1].record.last_used_ms = 1,
        |s| s.records[1].created_ms = 1,
        |s| s.records[1].record.stability_ms = 0,
        |s| s.records[1].record.stability_ms = MAX_STABILITY_MS + 1,
        |s| s.records[1].record.id = "ep".into(),
        |s| s.records[1].record.id = "\u{85}".into(),
        |s| s.records[1].record.id = "x".repeat(129),
        |s| s.records[1].record.text.clear(),
        |s| s.records[1].record.text = "x".repeat(2049),
        |s| s.records[1].record.weight_permille = 0,
        |s| s.records[1].record.weight_permille = 100_001,
        |s| s.records[1].record.tags = vec!["a b c d e f g h i".into()],
        |s| s.records[1].record.tags = vec!["x".repeat(129)],
        |s| s.records[1].record.tags = vec!["x".into(); 9],
        |s| s.records = vec![s.records[0].clone(); selection::MAX_RECORDS + 1],
    ];
    for change in mutations {
        let mut s = initialize_recall_reinforcement(
            &[
                initial("ep", RecallMemoryKind::Episode, 1000),
                initial("untouched", RecallMemoryKind::Fact, 1000),
            ],
            0,
        )
        .unwrap();
        change(&mut s);
        let before = s.clone();
        assert!(touch_recall(&s, &["ep"], DAY_MS, 1000).is_err());
        assert!(touch_recall(&s, &[], DAY_MS, 1000).is_err());
        assert_eq!(s, before);
    }
    let s = start();
    for ids in [
        vec!["ep", "missing"],
        vec!["ep", "ep"],
        vec![""],
        vec!["\n"],
        vec!["\u{85}"],
        vec!["ep"; 2049],
    ] {
        let before = s.clone();
        let before_ids = ids.clone();
        assert!(touch_recall(&s, &ids, DAY_MS, 1000).is_err());
        assert_eq!(s, before);
        assert_eq!(ids, before_ids);
    }
    assert!(touch_recall(&s, &[&"x".repeat(129)], 0, 0).is_err());
    assert!(touch_recall(&s, &[], 0, 1_000_001).is_err());
    let input: Vec<_> = (0..selection::MAX_RECORDS)
        .map(|i| initial(&format!("m{i}"), RecallMemoryKind::Episode, 1000))
        .collect();
    let s = initialize_recall_reinforcement(&input, 0).unwrap();
    let ids: Vec<_> = input.iter().map(|r| r.id.as_str()).collect();
    let n = touch_recall(&s, &ids, DAY_MS, 1000).unwrap();
    assert!(n.records.iter().all(|r| r.uses == 1));
    let oversized = vec![input[0].clone(); selection::MAX_RECORDS + 1];
    assert!(initialize_recall_reinforcement(&oversized, 0).is_err());
}

#[test]
fn selection_does_not_reinforce_and_empty_touch_preserves_clock_order() {
    let s = start();
    let before = s.clone();
    let records = vec![s.records[0].record.clone()];
    let q = RecallQuery {
        text: "owner".into(),
        tags: vec![],
        seed: 42,
        limit: 1,
        forgetfulness_permille: 1000,
    };
    let hits = selection::select_recall(&records, &q, 0).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits, selection::select_recall(&records, &q, 0).unwrap());
    assert_eq!(s, before);
    let mut empty = touch_recall(&s, &[], 10, 1000).unwrap();
    assert_eq!(empty.clock_ms, 10);
    assert_eq!(empty.records, s.records);
    assert!(touch_recall(&empty, &[], 9, 1000).is_err());
    assert!(touch_recall(&empty, &["ep"], 9, 1000).is_err());
    assert!(touch_recall(&empty, &[], 10, 1000).is_ok());
    empty.records[0].record.tags[0] = "changed".into();
    assert_eq!(s.records[0].record.tags[0], "owner");
    let none = initialize_recall_reinforcement(&[], 17).unwrap();
    let none = touch_recall(&none, &[], 18, 0).unwrap();
    assert!(touch_recall(&none, &[], 17, 0).is_err());
    let a = touch_recall(&s, &[hits[0].id.as_str()], 10 * DAY_MS, 1000).unwrap();
    let b = touch_recall(&s.clone(), &["ep"], 10 * DAY_MS, 1000).unwrap();
    assert_eq!(a, b);
}
