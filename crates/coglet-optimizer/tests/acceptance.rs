use coglet_llm::{Gateway, Ledger};
use coglet_optimizer::{orchestrator::*, scanner::*, stall::*};
use serde_json::json;
use std::collections::BTreeMap;

fn step(i: u64) -> StepSeen {
    StepSeen {
        situation_hash: i,
        action_hash: i,
        verified: true,
        progress: true,
        goal_id: 1,
    }
}
fn disabled() -> StallThresholds {
    StallThresholds {
        same_situation: 0,
        same_action_in_same_situation: 0,
        not_verified_in_a_row: 0,
        not_verified_of_newest: None,
        steps_without_progress: 0,
    }
}
fn threshold_case(reason: StallReason) {
    let mut t = disabled();
    match reason {
        StallReason::SameSituation => t.same_situation = 3,
        StallReason::SameActionInSameSituation => t.same_action_in_same_situation = 3,
        StallReason::NotVerifiedInARow => t.not_verified_in_a_row = 3,
        StallReason::NotVerifiedOfNewest => t.not_verified_of_newest = Some(Newest { k: 3, n: 4 }),
        StallReason::StepsWithoutProgress => t.steps_without_progress = 3,
    }
    let mut d = StallDetector::new(t).unwrap();
    for i in 0..3 {
        let s = StepSeen {
            situation_hash: 7,
            action_hash: 8,
            verified: false,
            progress: false,
            ..step(i)
        };
        let result = d.observe(s);
        if i < 2 {
            assert_eq!(result, None);
        } else {
            assert_eq!(result.unwrap().reason(), reason);
        }
    }
}
#[test]
fn same_situation_boundary() {
    threshold_case(StallReason::SameSituation);
}
#[test]
fn same_pair_boundary() {
    threshold_case(StallReason::SameActionInSameSituation);
}
#[test]
fn unverified_run_boundary() {
    threshold_case(StallReason::NotVerifiedInARow);
}
#[test]
fn newest_k_of_n_boundary() {
    threshold_case(StallReason::NotVerifiedOfNewest);
}
#[test]
fn progress_boundary() {
    threshold_case(StallReason::StepsWithoutProgress);
}

#[test]
fn goal_lru_bound_and_isolation() {
    let mut t = disabled();
    t.same_situation = 2;
    let mut d = StallDetector::new(t).unwrap();
    for goal_id in 0..MAX_GOALS as u64 {
        assert!(d.observe(StepSeen { goal_id, ..step(0) }).is_none());
    }
    assert!(
        d.observe(StepSeen {
            goal_id: 0,
            ..step(1)
        })
        .is_none()
    ); // touch oldest
    d.observe(StepSeen {
        goal_id: 99,
        ..step(0)
    });
    assert_eq!(d.goal_ids().len(), MAX_GOALS);
    assert!(!d.goal_ids().contains(&1));
    assert!(d.goal_ids().contains(&0));
    assert!(
        d.observe(StepSeen {
            goal_id: 1,
            ..step(0)
        })
        .is_none()
    );
}
#[test]
fn rolling_memory_and_resets() {
    let mut t = disabled();
    t.not_verified_of_newest = Some(Newest { k: 2, n: 3 });
    let mut d = StallDetector::new(t).unwrap();
    assert!(
        d.observe(StepSeen {
            verified: false,
            ..step(0)
        })
        .is_none()
    );
    for i in 1..4 {
        assert!(d.observe(step(i)).is_none());
    }
    assert!(
        d.observe(StepSeen {
            verified: false,
            ..step(4)
        })
        .is_none()
    );
    assert!(
        d.observe(StepSeen {
            verified: false,
            ..step(5)
        })
        .is_some()
    );
    for i in 0..10_000 {
        d.observe(step(i));
    }
    assert!(serde_json::to_vec(&d).unwrap().len() < 50_000);
}
#[test]
fn cooldown_suppresses_exact_number_of_goal_steps() {
    let mut t = disabled();
    t.same_situation = 1;
    let mut d = StallDetector::new(t).unwrap();
    d.observe(step(0));
    d.cooldown(1, 0);
    for _ in 0..20 {
        assert!(d.observe(step(0)).is_none());
    }
    assert!(d.observe(step(0)).is_some());
    d.cooldown(1, u32::MAX);
    for _ in 0..MAX_COOLDOWN {
        assert!(d.observe(step(0)).is_none());
    }
    assert!(d.observe(step(0)).is_some());
}
fn stall() -> Stall {
    let mut t = disabled();
    t.same_situation = 1;
    StallDetector::new(t).unwrap().observe(step(0)).unwrap()
}
#[test]
fn slice_caps_steps_and_serialized_bytes() {
    let s = Slice::new(
        stall(),
        (0..1000).map(|i| TraceStep {
            step: step(i),
            detail: "界\\\"".repeat(200),
        }),
    );
    assert!(s.steps().len() <= MAX_SLICE_STEPS);
    assert!(serde_json::to_vec(&s).unwrap().len() <= MAX_SLICE_BYTES);
    let huge = Slice::new(
        stall(),
        [TraceStep {
            step: step(0),
            detail: "x".repeat(MAX_SLICE_BYTES * 2),
        }],
    );
    assert!(serde_json::to_vec(&huge).unwrap().len() <= MAX_SLICE_BYTES);
}
#[test]
fn parser_clamps_and_validates_every_verdict() {
    assert_eq!(
        parse_verdict(r#"{"kind":"cooldown","steps":0}"#).unwrap(),
        ScannerVerdict::Cooldown(20)
    );
    assert_eq!(
        parse_verdict(r#"{"kind":"cooldown","steps":4294967295}"#).unwrap(),
        ScannerVerdict::Cooldown(MAX_COOLDOWN)
    );
    for raw in [
        json!({"kind":"nothing"}),
        json!({"kind":"change_policy","brief":"fix policy"}),
        json!({"kind":"escalate","reason":"operator"}),
        json!({"kind":"change_thresholds","thresholds":StallThresholds::default()}),
    ] {
        assert!(parse_verdict(&raw.to_string()).is_ok());
    }
}
#[test]
fn parser_rejects_untrusted_json() {
    for raw in ["{}".into(), "null".into(), "```json {} ```".into(), r#"{"kind":"nothing","extra":1}"#.into(), r#"{"kind":"nothing","kind":"nothing"}"#.into(), r#"{"kind":"cooldown","steps":-1}"#.into(), r#"{"kind":"cooldown","steps":1.5}"#.into(), r#"{"kind":"change_policy","brief":" "}"#.into(), json!({"kind":"change_policy","brief":"x".repeat(MAX_BRIEF_BYTES + 1)}).to_string(), json!({"kind":"change_thresholds","thresholds":{"extra":1}}).to_string(), json!({"kind":"change_thresholds","thresholds":StallThresholds {not_verified_of_newest: Some(Newest{k:4,n:3}), ..disabled()}}).to_string()] {
        assert!(parse_verdict(&raw).is_err(), "accepted {raw}");
    }
}
#[test]
fn deterministic_scanner_and_detector_roundtrip() {
    let s = Slice::new(stall(), []);
    assert!(matches!(
        RuleScanner.scan(&s),
        ScannerVerdict::ChangePolicy(_)
    ));
    let mut d = StallDetector::new(StallThresholds::default()).unwrap();
    d.observe(step(0));
    let mut restored: StallDetector =
        serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
    for i in 0..100 {
        assert_eq!(d.observe(step(i)), restored.observe(step(i)));
    }
}
struct Fake(Ledger);
impl SpendLedger for Fake {
    fn ledger(&self, _: &str) -> Result<Ledger, String> {
        Ok(Ledger {
            budget: self.0.budget,
            spent: self.0.spent,
            reserved: self.0.reserved,
        })
    }
}
fn rich() -> Fake {
    Fake(Ledger {
        budget: 1000,
        spent: 0,
        reserved: 0,
    })
}
fn request(key: &str, urgency: Urgency) -> Request {
    Request {
        asker: Asker::Metacognition,
        urgency,
        about: key.into(),
        brief: format!("fix {key}"),
        estimated_cost: 10,
    }
}
fn orch() -> Orchestrator {
    Orchestrator::new("optimizer", None).unwrap()
}
#[test]
fn dedup_running_waiting_merge_and_finish() {
    let mut o = orch();
    let l = rich();
    let Ruling::Start(first) = o.ask(request("a", Urgency::StalledNow), 0, &l).unwrap() else {
        panic!()
    };
    assert_eq!(
        o.ask(request("a", Urgency::Deferred), 1, &l).unwrap(),
        Ruling::Covered
    );
    assert_eq!(
        o.ask(request("b", Urgency::Deferred), 2, &l).unwrap(),
        Ruling::Merged
    );
    assert_eq!(
        o.ask(request("b", Urgency::StalledNow), 3, &l).unwrap(),
        Ruling::Covered
    );
    assert_eq!(
        o.ask(request("c", Urgency::StalledNow), 4, &l).unwrap(),
        Ruling::Merged
    );
    let Some(Ruling::Start(next)) = o.complete(first.id, 5, &l).unwrap() else {
        panic!()
    };
    assert_eq!(
        next.requests
            .iter()
            .map(|r| r.about.as_str())
            .collect::<Vec<_>>(),
        ["c", "b"]
    );
    assert_eq!(next.estimated_cost, 20);
}
#[test]
fn preemption_inside_outside_and_exact_boundary() {
    for (time, preempt) in [(59_999, true), (60_000, false), (60_001, false)] {
        let mut o = orch();
        let l = rich();
        o.ask(request("a", Urgency::Deferred), 0, &l).unwrap();
        let r = o.ask(request("b", Urgency::StalledNow), time, &l).unwrap();
        assert_eq!(matches!(r, Ruling::Preempted { .. }), preempt);
        if let Ruling::Preempted { previous, next } = r {
            assert_eq!(previous.requests[0].about, "a");
            assert_eq!(next.requests.len(), 2);
            assert!(o.complete(previous.id, time, &l).is_err());
        }
    }
}
#[test]
fn fake_ledger_spent_reserved_overflow_and_boundary() {
    for (ledger, cost, allowed) in [
        (
            Ledger {
                budget: 100,
                spent: 60,
                reserved: 30,
            },
            10,
            true,
        ),
        (
            Ledger {
                budget: 100,
                spent: 60,
                reserved: 30,
            },
            11,
            false,
        ),
        (
            Ledger {
                budget: i64::MAX,
                spent: i64::MAX,
                reserved: i64::MAX,
            },
            0,
            false,
        ),
        (
            Ledger {
                budget: 100,
                spent: -1,
                reserved: 0,
            },
            1,
            false,
        ),
    ] {
        let mut o = orch();
        let mut r = request("a", Urgency::Deferred);
        r.estimated_cost = cost;
        assert_eq!(
            matches!(o.ask(r, 0, &Fake(ledger)).unwrap(), Ruling::Start(_)),
            allowed
        );
    }
}
#[test]
fn window_cap_restart_and_clock_regression() {
    let mut o = Orchestrator::new(
        "optimizer",
        Some(WindowCap {
            duration_ms: 100,
            microunits: 15,
        }),
    )
    .unwrap();
    let l = rich();
    let Ruling::Start(t) = o.ask(request("a", Urgency::Deferred), 0, &l).unwrap() else {
        panic!()
    };
    o.complete(t.id, 1, &l).unwrap();
    assert_eq!(
        o.ask(request("b", Urgency::Deferred), 99, &l).unwrap(),
        Ruling::CapReached
    );
    assert!(matches!(
        o.ask(request("b", Urgency::Deferred), 100, &l).unwrap(),
        Ruling::Start(_)
    ));
    assert!(o.ask(request("c", Urgency::Deferred), 99, &l).is_err());
    let restored: Orchestrator = serde_json::from_slice(&serde_json::to_vec(&o).unwrap()).unwrap();
    assert_eq!(o, restored);
}
#[test]
fn pending_work_rechecks_ledger_and_preserves_on_refusal() {
    let mut o = orch();
    let l = rich();
    let Ruling::Start(t) = o.ask(request("a", Urgency::StalledNow), 0, &l).unwrap() else {
        panic!()
    };
    o.ask(request("b", Urgency::Deferred), 1, &l).unwrap();
    let poor = Fake(Ledger {
        budget: 0,
        spent: 0,
        reserved: 0,
    });
    assert_eq!(
        o.complete(t.id, 2, &poor).unwrap(),
        Some(Ruling::CapReached)
    );
    assert_eq!(o.waiting().len(), 1);
    assert!(matches!(o.resume(3, &l).unwrap(), Some(Ruling::Start(_))));
}
#[test]
fn real_gateway_sqlite_spend_and_reservation() {
    let dir = tempfile::tempdir().unwrap();
    let mut g = Gateway::open(
        dir.path().join("ledger.sqlite"),
        BTreeMap::from([(
            "small".into(),
            coglet_llm::Route {
                provider: "test".into(),
                ceiling: 30,
            },
        )]),
    )
    .unwrap();
    let coglet = format!("coglet:{}", "a".repeat(64));
    let scheduler = || Orchestrator::new(&coglet, None).unwrap();
    g.set_budget(&coglet, 100).unwrap();
    let id = "1".repeat(32);
    let req = json!({"id":id,"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"small","input":{"prompt":"test"}});
    g.enqueue_at(
        coglet_llm::Admission {
            coglet: &coglet,
            llm_complete_granted: true,
        },
        &req,
        0,
    )
    .unwrap();
    assert_eq!(g.ledger(&coglet).unwrap().reserved, 30);
    let mut r = request("a", Urgency::Deferred);
    r.estimated_cost = 71;
    assert_eq!(
        scheduler().ask(r.clone(), 0, &g).unwrap(),
        Ruling::CapReached
    );
    r.estimated_cost = 70;
    assert!(matches!(
        scheduler().ask(r, 0, &g).unwrap(),
        Ruling::Start(_)
    ));
    g.dispatch_next(|_| Ok(coglet_llm::failure(&id, "internal", "test", 20)))
        .unwrap();
    assert_eq!(
        g.ledger(&coglet).unwrap(),
        Ledger {
            budget: 100,
            spent: 20,
            reserved: 0
        }
    );
    let mut r = request("b", Urgency::Deferred);
    r.estimated_cost = 81;
    assert_eq!(scheduler().ask(r, 0, &g).unwrap(), Ruling::CapReached);
}
