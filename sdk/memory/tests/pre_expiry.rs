use coglet_memory::context::pre_expiry::{
    MAX_PREFIX_BYTES, Occupancy, PrefixController, PrefixDecision, PrefixError, ProducedSummary,
};
use coglet_memory::context::{MAX_SUMMARY_BYTES, MAX_SUMMARY_CHARS, render_timeline};
use coglet_memory::temporal::{TemporalConfig, TemporalTimeline};

fn occupancy(used: u64) -> Occupancy {
    Occupancy {
        used,
        capacity: 100,
    }
}
fn controller() -> PrefixController {
    PrefixController::new("old α\nKEEP\n", "old α\n".len(), 10, 100, 9000).unwrap()
}
fn summary(c: &PrefixController) -> ProducedSummary {
    ProducedSummary::new(c.binding(), "digest\n").unwrap()
}
fn snapshot(c: &PrefixController) -> Vec<u8> {
    serde_json::to_vec(c).unwrap()
}

#[test]
fn exact_warm_bytes_and_expiry_activation_once() {
    let mut c = controller();
    let original = c.prefix().to_owned();
    let job = summary(&c);
    c.stage(11, job.clone()).unwrap();
    for now in [11, 50, 99] {
        assert_eq!(
            c.observe(now, occupancy(89)).unwrap(),
            PrefixDecision::Preserved
        );
        assert_eq!(c.prefix().as_bytes(), original.as_bytes());
    }
    assert_eq!(
        c.observe(100, occupancy(89)).unwrap(),
        PrefixDecision::Activated
    );
    assert_eq!(c.prefix(), "digest\nKEEP\n");
    let activated = c.prefix().to_owned();
    assert_eq!(
        c.observe(100, occupancy(89)).unwrap(),
        PrefixDecision::NeedsSummary
    );
    assert_eq!(
        c.observe(101, occupancy(100)).unwrap(),
        PrefixDecision::NeedsSummary
    );
    assert_eq!(c.prefix(), activated);
    let before = snapshot(&c);
    assert_eq!(c.stage(101, job), Err(PrefixError::WrongBinding));
    assert_eq!(snapshot(&c), before);
}

#[test]
fn ceiling_boundary_activates_without_waiting_for_expiry() {
    let mut c = controller();
    c.stage(10, summary(&c)).unwrap();
    assert_eq!(
        c.observe(10, occupancy(89)).unwrap(),
        PrefixDecision::Preserved
    );
    assert_eq!(
        c.observe(10, occupancy(90)).unwrap(),
        PrefixDecision::Activated
    );
    assert_eq!(c.prefix(), "digest\nKEEP\n");
}

#[test]
fn missing_summary_is_explicit_not_fabricated() {
    for (now, used) in [(100, 1), (10, 90)] {
        let mut c = controller();
        let prefix = c.prefix().to_owned();
        assert_eq!(
            c.observe(now, occupancy(used)).unwrap(),
            PrefixDecision::NeedsSummary
        );
        assert_eq!(c.prefix(), prefix);
        c.stage(now, summary(&c)).unwrap();
        assert_eq!(c.prefix(), prefix); // staging alone never activates
        assert_eq!(
            c.observe(now, occupancy(used)).unwrap(),
            PrefixDecision::Activated
        );
    }
}

#[test]
fn wrong_prefix_cut_and_generation_are_refused_atomically() {
    let mut c = controller();
    for other in [
        PrefixController::new("old β\nKEEP\n", "old β\n".len(), 10, 100, 9000).unwrap(),
        PrefixController::new(c.prefix(), 3, 10, 100, 9000).unwrap(),
    ] {
        let before = snapshot(&c);
        assert_eq!(c.stage(50, summary(&other)), Err(PrefixError::WrongBinding));
        assert_eq!(snapshot(&c), before);
    }
    // Even byte-identical replacement consumes the generation.
    let old_job = ProducedSummary::new(c.binding(), c.binding().input().unwrap()).unwrap();
    c.stage(10, old_job.clone()).unwrap();
    c.observe(100, occupancy(1)).unwrap();
    let before = snapshot(&c);
    assert_eq!(c.stage(100, old_job), Err(PrefixError::WrongBinding));
    assert_eq!(snapshot(&c), before);
}

#[test]
fn invalid_inputs_and_regressing_time_reject_without_mutation() {
    let mut c = controller();
    c.stage(20, summary(&c)).unwrap();
    let before = snapshot(&c);
    assert_eq!(
        c.observe(19, occupancy(90)),
        Err(PrefixError::ClockRegressed)
    );
    assert_eq!(c.stage(19, summary(&c)), Err(PrefixError::ClockRegressed));
    assert_eq!(c.set_expiry(19, 500), Err(PrefixError::ClockRegressed));
    for occupancy in [
        Occupancy {
            used: 0,
            capacity: 0,
        },
        Occupancy {
            used: 101,
            capacity: 100,
        },
    ] {
        assert!(c.observe(100, occupancy).is_err());
        assert_eq!(snapshot(&c), before);
    }
    assert!(c.stage(50, summary(&c)).is_err());
    assert_eq!(snapshot(&c), before);
    assert!(ProducedSummary::new(c.binding(), "x".repeat(MAX_SUMMARY_BYTES + 1)).is_err());
    assert!(ProducedSummary::new(c.binding(), "x".repeat(MAX_SUMMARY_CHARS + 1)).is_err());
    assert!(ProducedSummary::new(c.binding(), " \n").is_err());
    assert_eq!(snapshot(&c), before);
    assert_eq!(
        c.observe(20, occupancy(90)).unwrap(),
        PrefixDecision::Activated
    );
}

#[test]
fn size_utf8_and_integer_boundaries() {
    for cut in [0, 5, 999] {
        // 5 splits α
        assert!(PrefixController::new("old α\n", cut, 0, 1, 9000).is_err());
    }
    for bps in [0, 10001] {
        assert!(PrefixController::new("x", 1, 0, 1, bps).is_err());
    }
    assert!(PrefixController::new("x".repeat(MAX_PREFIX_BYTES + 1), 1, 0, 1, 9000).is_err());
    let mut c = PrefixController::new("x".repeat(MAX_PREFIX_BYTES), 1, 0, u64::MAX, 10000).unwrap();
    let before = snapshot(&c);
    assert!(
        c.stage(0, ProducedSummary::new(c.binding(), "xx").unwrap())
            .is_err()
    );
    assert_eq!(snapshot(&c), before);
    c.stage(0, ProducedSummary::new(c.binding(), "y").unwrap())
        .unwrap();
    assert_eq!(
        c.observe(
            0,
            Occupancy {
                used: u64::MAX - 1,
                capacity: u64::MAX
            }
        )
        .unwrap(),
        PrefixDecision::Preserved
    );
    assert_eq!(
        c.observe(
            0,
            Occupancy {
                used: u64::MAX,
                capacity: u64::MAX
            }
        )
        .unwrap(),
        PrefixDecision::Activated
    );
    assert_eq!(c.prefix().len(), MAX_PREFIX_BYTES);
}

#[test]
fn trusted_expiry_update_does_not_rewrite_or_discard_staged_work() {
    let mut c = controller();
    c.stage(10, summary(&c)).unwrap();
    c.set_expiry(90, 200).unwrap();
    assert_eq!(
        c.observe(100, occupancy(89)).unwrap(),
        PrefixDecision::Preserved
    );
    assert_eq!(
        c.observe(200, occupancy(89)).unwrap(),
        PrefixDecision::Activated
    );
}

#[test]
fn replay_and_restart_equality_before_and_after_activation() {
    let mut uninterrupted = controller();
    uninterrupted.stage(11, summary(&uninterrupted)).unwrap();
    let mut replayed = controller();
    replayed.stage(11, summary(&replayed)).unwrap();
    for (now, used) in [(12, 89), (99, 89), (100, 89), (101, 90), (200, 1)] {
        replayed = serde_json::from_slice(&snapshot(&replayed)).unwrap();
        assert_eq!(
            uninterrupted.observe(now, occupancy(used)),
            replayed.observe(now, occupancy(used))
        );
        assert_eq!(snapshot(&uninterrupted), snapshot(&replayed));
    }
}

#[test]
fn corrupt_snapshots_fail_closed() {
    let mut c = controller();
    c.stage(11, summary(&c)).unwrap();
    let value = serde_json::to_value(&c).unwrap();
    for (field, replacement) in [
        ("cut_bytes", serde_json::json!(999)),
        (
            "prefix",
            serde_json::json!("x".repeat(MAX_PREFIX_BYTES + 1)),
        ),
        ("hard_ceiling_bps", serde_json::json!(0)),
        ("generation", serde_json::json!(u64::MAX)),
    ] {
        let mut invalid = value.clone();
        invalid[field] = replacement;
        assert!(serde_json::from_value::<PrefixController>(invalid).is_err());
    }
    let mut invalid = value.clone();
    invalid["staged"]["binding"]["cut_bytes"] = serde_json::json!(3);
    assert!(serde_json::from_value::<PrefixController>(invalid).is_err());
    let mut invalid = value;
    invalid["staged"]["text"] = serde_json::json!("");
    assert!(serde_json::from_value::<PrefixController>(invalid).is_err());
}

#[test]
fn real_timeline_render_keeps_hot_tail_and_archive_unchanged() {
    let mut timeline = TemporalTimeline::new(TemporalConfig {
        hot_limit: 4,
        rollup_chunk: 2,
        ..TemporalConfig::default()
    })
    .unwrap();
    for i in 0..5 {
        timeline.append(i, &format!("event {i}")).unwrap();
    }
    let initial = render_timeline(&timeline);
    assert!(!initial.prefix.is_empty());
    let mut c = PrefixController::new(&initial.prefix, initial.prefix.len(), 5, 100, 9000).unwrap();
    c.stage(5, summary(&c)).unwrap();
    timeline.append(6, "new verbatim tail").unwrap(); // no new promotion
    let current = render_timeline(&timeline);
    let archived = timeline.clone();
    assert_eq!(
        c.observe(6, occupancy(89)).unwrap(),
        PrefixDecision::Preserved
    );
    let warm = c.apply_to(&current).unwrap();
    assert_eq!(warm.prefix.as_bytes(), initial.prefix.as_bytes());
    assert_eq!(warm.hot, current.hot);
    assert_eq!(warm.facts, current.facts);
    assert!(warm.full().contains("new verbatim tail"));
    assert_eq!(
        c.observe(100, occupancy(89)).unwrap(),
        PrefixDecision::Activated
    );
    let compacted = c.apply_to(&render_timeline(&timeline)).unwrap();
    assert_eq!(compacted.prefix, "digest\n");
    assert_eq!(compacted.hot, current.hot);
    assert_eq!(compacted.facts, current.facts);
    assert_eq!(timeline, archived);
    assert_eq!(render_timeline(&timeline), current); // default untouched
    timeline.append(7, "promotion changes source").unwrap();
    let before = snapshot(&c);
    assert_eq!(
        c.apply_to(&render_timeline(&timeline)),
        Err(PrefixError::WrongBinding)
    );
    assert_eq!(snapshot(&c), before);
}
