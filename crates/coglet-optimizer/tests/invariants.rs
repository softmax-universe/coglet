use coglet_llm::Ledger;
use coglet_optimizer::{orchestrator::*, scanner::*, stall::*};
use serde_json::json;

fn step(
    goal_id: u64,
    situation_hash: u64,
    action_hash: u64,
    verified: bool,
    progress: bool,
) -> StepSeen {
    StepSeen {
        goal_id,
        situation_hash,
        action_hash,
        verified,
        progress,
    }
}
fn off() -> StallThresholds {
    StallThresholds {
        same_situation: 0,
        same_action_in_same_situation: 0,
        not_verified_in_a_row: 0,
        not_verified_of_newest: None,
        steps_without_progress: 0,
    }
}
#[test]
fn recurrence_is_not_consecutive_and_pair_requires_both_hashes() {
    let mut d = StallDetector::new(StallThresholds {
        same_situation: 2,
        ..off()
    })
    .unwrap();
    assert!(d.observe(step(1, 1, 1, true, true)).is_none());
    assert!(d.observe(step(1, 2, 1, true, true)).is_none());
    assert_eq!(
        d.observe(step(1, 1, 2, true, true)).unwrap().reason(),
        StallReason::SameSituation
    );
    let mut d = StallDetector::new(StallThresholds {
        same_action_in_same_situation: 2,
        ..off()
    })
    .unwrap();
    for s in [
        step(1, 1, 1, true, true),
        step(1, 2, 1, true, true),
        step(1, 1, 2, true, true),
    ] {
        assert!(d.observe(s).is_none());
    }
    assert_eq!(
        d.observe(step(1, 1, 1, true, true)).unwrap().reason(),
        StallReason::SameActionInSameSituation
    );
}
#[test]
fn verification_and_progress_reset_only_their_goal() {
    for (thresholds, reason) in [
        (
            StallThresholds {
                not_verified_in_a_row: 2,
                ..off()
            },
            StallReason::NotVerifiedInARow,
        ),
        (
            StallThresholds {
                steps_without_progress: 2,
                ..off()
            },
            StallReason::StepsWithoutProgress,
        ),
    ] {
        let mut d = StallDetector::new(thresholds).unwrap();
        assert!(d.observe(step(1, 1, 1, false, false)).is_none());
        assert!(d.observe(step(2, 1, 1, true, true)).is_none());
        assert_eq!(
            d.observe(step(1, 1, 1, false, false)).unwrap().reason(),
            reason
        );
        assert!(d.observe(step(1, 1, 1, true, true)).is_none());
        assert!(d.observe(step(1, 1, 1, false, false)).is_none());
        assert_eq!(
            d.observe(step(1, 1, 1, false, false)).unwrap().reason(),
            reason
        );
    }
}
#[test]
fn recurrence_window_expires_and_disabled_lines_never_fire() {
    let mut d = StallDetector::new(StallThresholds {
        same_situation: 2,
        ..off()
    })
    .unwrap();
    d.observe(step(1, 0, 0, true, true));
    for i in 1..=MAX_WINDOW as u64 {
        assert!(d.observe(step(1, i, i, true, true)).is_none());
    }
    assert!(d.observe(step(1, 0, 0, true, true)).is_none());
    let mut d = StallDetector::new(off()).unwrap();
    for _ in 0..1000 {
        assert!(d.observe(step(1, 1, 1, false, false)).is_none());
    }
}
#[test]
fn thresholds_validate_and_failed_update_is_atomic() {
    let mut d = StallDetector::new(off()).unwrap();
    let before = d.clone();
    for bad in [
        StallThresholds {
            same_situation: MAX_WINDOW as u32 + 1,
            ..off()
        },
        StallThresholds {
            same_action_in_same_situation: MAX_WINDOW as u32 + 1,
            ..off()
        },
        StallThresholds {
            not_verified_in_a_row: MAX_COUNTER + 1,
            ..off()
        },
        StallThresholds {
            steps_without_progress: MAX_COUNTER + 1,
            ..off()
        },
        StallThresholds {
            not_verified_of_newest: Some(Newest { k: 0, n: 2 }),
            ..off()
        },
        StallThresholds {
            not_verified_of_newest: Some(Newest {
                k: 1,
                n: MAX_WINDOW as u32 + 1,
            }),
            ..off()
        },
    ] {
        assert!(StallDetector::new(bad).is_err());
        assert!(d.set_thresholds(bad).is_err());
        assert_eq!(d, before);
    }
}
#[test]
fn persistence_rejects_oversized_and_invalid_detector_state() {
    let mut d = StallDetector::new(off()).unwrap();
    d.observe(step(1, 1, 1, true, true));
    let value = serde_json::to_value(&d).unwrap();
    let mut cooldown = value.clone();
    cooldown["goals"][0]["cooldown"] = json!(MAX_COOLDOWN + 1);
    let mut counter = value.clone();
    counter["goals"][0]["unverified"] = json!(MAX_COUNTER + 1);
    let mut threshold = value.clone();
    threshold["thresholds"]["same_situation"] = json!(MAX_WINDOW + 1);
    for v in [cooldown, counter, threshold] {
        assert!(serde_json::from_value::<StallDetector>(v).is_err());
    }
    let mut v = value.clone();
    v["goals"] = json!(vec![v["goals"][0].clone(); MAX_GOALS + 1]);
    assert!(serde_json::from_value::<StallDetector>(v).is_err());
    let mut v = value.clone();
    v["goals"][0]["history"] = json!(vec![
        serde_json::to_value(step(1, 1, 1, true, true)).unwrap();
        MAX_WINDOW + 1
    ]);
    assert!(serde_json::from_value::<StallDetector>(v).is_err());
    let mut v = value;
    v["goals"][0]["history"][0]["goal_id"] = json!(2);
    assert!(serde_json::from_value::<StallDetector>(v).is_err());
}
#[test]
fn slice_bounds_infinite_iterator_and_escaped_text() {
    let mut d = StallDetector::new(StallThresholds {
        same_situation: 1,
        ..off()
    })
    .unwrap();
    let stall = d.observe(step(1, 1, 1, true, true)).unwrap();
    let slice = Slice::new(
        stall.clone(),
        std::iter::repeat_with(|| TraceStep {
            step: step(1, 1, 1, true, true),
            detail: String::new(),
        }),
    );
    assert_eq!(slice.steps().len(), MAX_SLICE_STEPS);
    let slice = Slice::new(
        stall,
        [TraceStep {
            step: step(1, 1, 1, true, true),
            detail: "\u{0000}".repeat(MAX_SLICE_BYTES / 2),
        }],
    );
    assert!(slice.steps().is_empty());
    assert!(serde_json::to_vec(&slice).unwrap().len() <= MAX_SLICE_BYTES);
}
#[test]
fn parser_rejects_extra_fields_for_every_variant_and_all_off() {
    for value in [
        json!({"kind":"cooldown","steps":20,"x":0}),
        json!({"kind":"change_policy","brief":"valid","x":0}),
        json!({"kind":"escalate","reason":"valid","x":0}),
        json!({"kind":"change_thresholds","thresholds":StallThresholds::default(),"x":0}),
        json!({"kind":"change_thresholds","thresholds":off()}),
        json!({"kind":"escalate","reason":"x".repeat(MAX_BRIEF_BYTES+1)}),
    ] {
        assert!(parse_verdict(&value.to_string()).is_err());
    }
    assert!(parse_verdict(&" ".repeat(MAX_VERDICT_BYTES + 1)).is_err());
    assert!(parse_verdict(r#"{"kind":"cooldown","steps":20,"steps":21}"#).is_err());
    assert!(parse_verdict(r#"{"kind":"nothing"} {}"#).is_err());
}
#[test]
fn rule_scanner_handles_verification_and_no_progress() {
    for (thresholds, escalate) in [
        (
            StallThresholds {
                not_verified_in_a_row: 1,
                ..off()
            },
            true,
        ),
        (
            StallThresholds {
                not_verified_of_newest: Some(Newest { k: 1, n: 2 }),
                ..off()
            },
            true,
        ),
        (
            StallThresholds {
                steps_without_progress: 1,
                ..off()
            },
            false,
        ),
    ] {
        let stall = StallDetector::new(thresholds)
            .unwrap()
            .observe(step(1, 1, 1, false, false))
            .unwrap();
        let verdict = RuleScanner.scan(&Slice::new(stall, []));
        assert_eq!(matches!(verdict, ScannerVerdict::Escalate(_)), escalate);
        if !escalate {
            assert_eq!(verdict, ScannerVerdict::Cooldown(20));
        }
    }
}
struct Money;
impl SpendLedger for Money {
    fn ledger(&self, _: &str) -> Result<Ledger, String> {
        Ok(Ledger {
            budget: i64::MAX,
            spent: 0,
            reserved: 0,
        })
    }
}
struct Broken;
impl SpendLedger for Broken {
    fn ledger(&self, _: &str) -> Result<Ledger, String> {
        Err("sqlite unavailable".into())
    }
}
fn req(key: &str) -> Request {
    Request {
        asker: Asker::Sleep,
        urgency: Urgency::Deferred,
        about: key.into(),
        brief: "look at this".into(),
        estimated_cost: 1,
    }
}
#[test]
fn errors_bounds_and_estimate_overflow_do_not_mutate_scheduler() {
    let mut o = Orchestrator::new("test", None).unwrap();
    let before = o.clone();
    assert!(o.ask(req("a"), 0, &Broken).is_err());
    assert_eq!(o, before);
    let mut invalid = req("a");
    invalid.estimated_cost = u64::MAX;
    assert!(o.ask(invalid, 0, &Money).is_err());
    assert_eq!(o, before);
    let mut invalid = req("a");
    invalid.brief = "x".repeat(MAX_BRIEF_BYTES + 1);
    assert!(o.ask(invalid, 0, &Money).is_err());
    assert_eq!(o, before);
    o.ask(req("a"), 0, &Money).unwrap();
    for i in 0..MAX_REQUESTS {
        o.ask(req(&format!("pending-{i}")), 0, &Money).unwrap();
    }
    let before = o.clone();
    assert!(o.ask(req("excess"), 0, &Money).is_err());
    assert_eq!(o, before);
    let mut o = Orchestrator::new("test", None).unwrap();
    o.ask(req("a"), 0, &Money).unwrap();
    let mut r = req("b");
    r.estimated_cost = i64::MAX as u64;
    o.ask(r, 0, &Money).unwrap();
    let before = o.clone();
    assert!(o.ask(req("c"), 0, &Money).is_err());
    assert_eq!(o, before);
}
#[test]
fn restored_used_window_requires_anchor_and_compatible_clock() {
    let mut o = Orchestrator::new(
        "test",
        Some(WindowCap {
            duration_ms: 100,
            microunits: 1,
        }),
    )
    .unwrap();
    let Ruling::Start(t) = o.ask(req("a"), 0, &Money).unwrap() else {
        panic!()
    };
    o.complete(t.id, 1, &Money).unwrap();
    let snapshot = serde_json::to_value(&o).unwrap();
    for field in ["window_start", "last_ms"] {
        let mut missing = snapshot.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<Orchestrator>(missing).is_err());
        let mut null = snapshot.clone();
        null[field] = json!(null);
        assert!(serde_json::from_value::<Orchestrator>(null).is_err());
    }
    let mut future = snapshot.clone();
    future["window_start"] = json!(2);
    assert!(serde_json::from_value::<Orchestrator>(future).is_err());
    let mut restored: Orchestrator = serde_json::from_value(snapshot).unwrap();
    assert_eq!(
        restored.ask(req("b"), 2, &Money).unwrap(),
        Ruling::CapReached
    );
    assert!(matches!(
        restored.ask(req("b"), 100, &Money).unwrap(),
        Ruling::Start(_)
    ));
    let fresh = Orchestrator::new(
        "test",
        Some(WindowCap {
            duration_ms: 100,
            microunits: 1,
        }),
    )
    .unwrap();
    assert_eq!(
        serde_json::from_value::<Orchestrator>(serde_json::to_value(&fresh).unwrap()).unwrap(),
        fresh
    );
}
#[test]
fn merged_and_preempted_costs_cannot_bypass_window_cap() {
    let mut o = Orchestrator::new(
        "test",
        Some(WindowCap {
            duration_ms: 1000,
            microunits: 2,
        }),
    )
    .unwrap();
    o.ask(req("a"), 0, &Money).unwrap();
    let mut urgent = req("b");
    urgent.urgency = Urgency::StalledNow;
    let before = o.clone();
    assert_eq!(o.ask(urgent, 1, &Money).unwrap(), Ruling::CapReached);
    assert_eq!(o, before);
    o.ask(req("b"), 1, &Money).unwrap();
    let id = o.running().unwrap().id;
    assert!(matches!(
        o.complete(id, 2, &Money).unwrap(),
        Some(Ruling::Start(_))
    ));
    let id = o.running().unwrap().id;
    o.complete(id, 3, &Money).unwrap();
    assert_eq!(o.ask(req("c"), 4, &Money).unwrap(), Ruling::CapReached);
}
#[test]
fn serialization_replay_keeps_waiting_preemption_and_window_usage() {
    let mut o = Orchestrator::new(
        "test",
        Some(WindowCap {
            duration_ms: 100,
            microunits: 100,
        }),
    )
    .unwrap();
    o.ask(req("a"), 0, &Money).unwrap();
    o.ask(req("b"), 1, &Money).unwrap();
    let mut restored: Orchestrator =
        serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
    let mut urgent = req("c");
    urgent.urgency = Urgency::StalledNow;
    assert_eq!(
        o.ask(urgent.clone(), 2, &Money),
        restored.ask(urgent, 2, &Money)
    );
    assert_eq!(o, restored);
    let id = o.running().unwrap().id;
    assert_eq!(o.complete(id, 3, &Money), restored.complete(id, 3, &Money));
    let mut bad = serde_json::to_value(&o).unwrap();
    bad["cap"]["duration_ms"] = json!(0);
    assert!(serde_json::from_value::<Orchestrator>(bad).is_err());
}
