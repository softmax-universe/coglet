//! Slice 4a acceptance: plain-code progress overrides optimistic `Serves`,
//! three strikes escalate to `look_wider`, and wider-review remedies are
//! strictly parsed requests that still go through the Orchestrator.
use coglet_llm::Ledger;
use coglet_optimizer::{metacog::*, orchestrator::*, stall::StepSeen};

fn step(i: u64, progress: bool) -> StepSeen {
    StepSeen {
        situation_hash: i,
        action_hash: i,
        verified: true,
        progress,
        goal_id: 1,
    }
}
fn watch(cadence: u32) -> SelfWatch {
    SelfWatch::new(WatchConfig {
        cadence_steps: cadence,
        min_progress: 1,
    })
    .unwrap()
}
struct Fake;
impl SpendLedger for Fake {
    fn ledger(&self, _: &str) -> Result<Ledger, String> {
        Ok(Ledger {
            budget: 1000,
            spent: 0,
            reserved: 0,
        })
    }
}

#[test]
fn cadence_is_counted_in_steps_and_stays_due_until_judged() {
    let mut w = watch(3);
    assert!(!w.observe(step(0, true)));
    assert!(!w.observe(step(1, true)));
    assert!(w.observe(step(2, true)));
    assert!(w.observe(step(3, true)), "a skipped check is not lost");
    w.judge(Serving::Serves);
    assert!(!w.due());
}

#[test]
fn flat_progress_overrides_optimistic_serves() {
    let mut w = watch(1);
    for i in 0..WINDOW as u64 {
        w.observe(step(i, false));
    }
    let j = w.judge(Serving::Serves);
    assert_eq!(j.verdict, Serving::DoesNotServe);
    assert!(j.overridden());
    assert_eq!((j.progress_in_window, j.window_len), (0, WINDOW as u32));
    assert_eq!(j.strikes, 1);
}

#[test]
fn progress_outside_the_window_does_not_count() {
    let mut w = watch(1);
    w.observe(step(0, true));
    for i in 1..=WINDOW as u64 {
        w.observe(step(i, false));
    }
    assert_eq!(w.window().len(), WINDOW);
    assert_eq!(w.judge(Serving::Serves).verdict, Serving::DoesNotServe);
}

#[test]
fn serves_with_progress_stands_and_resets_strikes() {
    let mut w = watch(1);
    w.observe(step(0, false));
    w.judge(Serving::DoesNotServe);
    w.judge(Serving::DoesNotServe);
    assert_eq!(w.strikes(), 2);
    w.observe(step(1, true));
    let j = w.judge(Serving::Serves);
    assert_eq!(j.verdict, Serving::Serves);
    assert!(!j.overridden());
    assert_eq!(w.strikes(), 0);
}

#[test]
fn empty_window_cannot_support_serves() {
    let mut w = watch(1);
    let j = w.judge(Serving::Serves);
    assert_eq!(j.verdict, Serving::CannotTell);
    assert_eq!(j.strikes, 0);
}

#[test]
fn pessimism_is_never_upgraded_by_counters() {
    let mut w = watch(1);
    for i in 0..10 {
        w.observe(step(i, true));
    }
    assert_eq!(
        w.judge(Serving::DoesNotServe).verdict,
        Serving::DoesNotServe
    );
    assert_eq!(w.judge(Serving::CannotTell).verdict, Serving::CannotTell);
}

#[test]
fn three_consecutive_does_not_serve_escalate_to_look_wider() {
    let mut w = watch(1);
    for i in 0..300 {
        w.observe(step(i, false));
    }
    let first = w.judge(Serving::Serves);
    assert!(first.look_wider.is_none());
    // CannotTell neither counts nor resets.
    assert_eq!(w.judge(Serving::CannotTell).strikes, 1);
    assert!(w.judge(Serving::DoesNotServe).look_wider.is_none());
    let third = w.judge(Serving::Serves);
    assert_eq!(third.verdict, Serving::DoesNotServe);
    let wider = third.look_wider.expect("third strike escalates");
    assert_eq!(third.strikes, 0, "escalation clears the strike count");
    assert_eq!(wider.steps().len(), WIDER_WINDOW);
    assert_eq!(wider.steps().first().unwrap().situation_hash, 60);
    assert_eq!(wider.steps().last().unwrap().situation_hash, 299);
    // Strikes restart from zero after escalation.
    assert!(w.judge(Serving::DoesNotServe).look_wider.is_none());
}

#[test]
fn look_wider_is_an_urgent_deduplicated_orchestrator_request() {
    let mut w = watch(1);
    w.observe(step(0, false));
    let mut wider = None;
    for _ in 0..STRIKES {
        wider = w.judge(Serving::DoesNotServe).look_wider;
    }
    let req = wider
        .unwrap()
        .request("review the last 240 steps".into(), 10);
    assert_eq!(req.asker, Asker::Metacognition);
    assert_eq!(req.urgency, Urgency::StalledNow);
    let mut o = Orchestrator::new("optimizer", None).unwrap();
    assert!(matches!(
        o.ask(req.clone(), 0, &Fake).unwrap(),
        Ruling::Start(_)
    ));
    assert_eq!(o.ask(req, 1, &Fake).unwrap(), Ruling::Covered);
}

#[test]
fn remedies_parse_strictly() {
    assert_eq!(parse_remedy(r#"{"kind":"nothing"}"#), Ok(Remedy::Nothing));
    assert_eq!(
        parse_remedy(r#"{"kind":"rollback","reason":"v7 regressed"}"#),
        Ok(Remedy::Rollback("v7 regressed".into()))
    );
    let turn = parse_remedy(r#"{"kind":"turn","brief":"rewrite the door rule"}"#).unwrap();
    let req = remedy_request(&turn, 1, 5).unwrap();
    assert_eq!(
        (req.asker, req.urgency),
        (Asker::Metacognition, Urgency::Deferred)
    );
    assert_eq!(
        parse_remedy(r#"{"kind":"set_aside","rule_ids":["a","b","c","d"],"reason":"loops"}"#),
        Ok(Remedy::SetAside {
            rule_ids: vec!["a".into(), "b".into(), "c".into(), "d".into()],
            reason: "loops".into()
        })
    );
    assert!(remedy_request(&Remedy::Rollback("x".into()), 1, 5).is_none());
    for bad in [
        r#"{"kind":"set_aside","rule_ids":["a","b","c","d","e"],"reason":"r"}"#,
        r#"{"kind":"set_aside","rule_ids":[],"reason":"r"}"#,
        r#"{"kind":"set_aside","rule_ids":["a","a"],"reason":"r"}"#,
        r#"{"kind":"set_aside","rule_ids":[" "],"reason":"r"}"#,
        r#"{"kind":"set_aside","rule_ids":["a\n"],"reason":"r"}"#,
        r#"{"kind":"rollback","reason":""}"#,
        r#"{"kind":"turn","brief":"x","extra":1}"#,
        r#"{"kind":"install","policy":{}}"#,
        r#"{"kind":"nothing"} trailing"#,
    ] {
        assert!(parse_remedy(bad).is_err(), "{bad}");
    }
    let long_id = format!(
        r#"{{"kind":"set_aside","rule_ids":["{}"],"reason":"r"}}"#,
        "x".repeat(MAX_RULE_ID_BYTES + 1)
    );
    assert!(parse_remedy(&long_id).is_err());
    assert!(parse_remedy(&" ".repeat(MAX_REVIEW_BYTES + 1)).is_err());
}

#[test]
fn state_roundtrips_and_rejects_invalid_persisted_state() {
    let mut w = watch(2);
    for i in 0..5 {
        w.observe(step(i, i % 2 == 0));
    }
    w.judge(Serving::DoesNotServe);
    let mut restored: SelfWatch = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    for i in 5..400 {
        assert_eq!(w.observe(step(i, false)), restored.observe(step(i, false)));
        if w.due() {
            assert_eq!(w.judge(Serving::Serves), restored.judge(Serving::Serves));
        }
    }
    let mut v = serde_json::to_value(&w).unwrap();
    v["strikes"] = STRIKES.into();
    assert!(serde_json::from_value::<SelfWatch>(v).is_err());
    let mut v = serde_json::to_value(&w).unwrap();
    v["config"]["cadence_steps"] = 0.into();
    assert!(serde_json::from_value::<SelfWatch>(v).is_err());
    let mut v = serde_json::to_value(&w).unwrap();
    let extra = v["history"][0].clone();
    v["history"].as_array_mut().unwrap().push(extra);
    assert!(
        serde_json::from_value::<SelfWatch>(v).is_err(),
        "history over WIDER_WINDOW"
    );
}

#[test]
fn goal_switch_resets_evidence_strikes_and_cadence() {
    let mut w = watch(20);
    w.observe(step(0, true));
    w.judge(Serving::DoesNotServe);
    w.judge(Serving::DoesNotServe);
    let mut other = step(1, false);
    other.goal_id = 2;
    assert!(!w.observe(other));
    assert_eq!(w.strikes(), 0);
    for _ in 1..20 {
        w.observe(other);
    }
    assert!(w.due());
    let j = w.judge(Serving::Serves);
    assert_eq!(j.verdict, Serving::DoesNotServe);
    assert_eq!(j.progress_in_window, 0);
    assert_eq!(j.window_len, 20);
    let mut bad = serde_json::to_value(&w).unwrap();
    bad["history"][0]["goal_id"] = 1.into();
    assert!(serde_json::from_value::<SelfWatch>(bad).is_err());
    let restored: SelfWatch = serde_json::from_value(serde_json::to_value(&w).unwrap()).unwrap();
    assert_eq!(w, restored);
}

#[test]
fn distinct_goal_reviews_are_retained_and_same_goal_is_deduplicated() {
    let wider = |goal_id| {
        let mut w = watch(1);
        let mut s = step(0, false);
        s.goal_id = goal_id;
        w.observe(s);
        w.judge(Serving::DoesNotServe);
        w.judge(Serving::DoesNotServe);
        w.judge(Serving::DoesNotServe).look_wider.unwrap()
    };
    let a = wider(1).request("review goal 1".into(), 10);
    let b = wider(2).request("review goal 2".into(), 10);
    let mut o = Orchestrator::new("optimizer", None).unwrap();
    let Ruling::Start(t) = o.ask(a.clone(), 0, &Fake).unwrap() else {
        panic!()
    };
    assert_eq!(o.ask(a, 1, &Fake).unwrap(), Ruling::Covered);
    assert_eq!(o.ask(b.clone(), 2, &Fake).unwrap(), Ruling::Merged);
    assert_eq!(o.waiting(), std::slice::from_ref(&b));
    let Ruling::Start(next) = o.complete(t.id, 3, &Fake).unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(next.requests, vec![b]);
    let a = remedy_request(&Remedy::Turn("fix goal 1".into()), 1, 10).unwrap();
    let b = remedy_request(&Remedy::Turn("fix goal 2".into()), 2, 10).unwrap();
    let mut o = Orchestrator::new("optimizer", None).unwrap();
    o.ask(a.clone(), 0, &Fake).unwrap();
    assert_eq!(o.ask(a, 1, &Fake).unwrap(), Ruling::Covered);
    assert_eq!(o.ask(b.clone(), 2, &Fake).unwrap(), Ruling::Merged);
    assert_eq!(o.waiting(), &[b]);
}

#[test]
fn empty_watch_never_produces_unscoped_requests() {
    let mut w = watch(1);
    for _ in 0..10 {
        let j = w.judge(Serving::DoesNotServe);
        assert_eq!(j.verdict, Serving::CannotTell);
        assert!(j.look_wider.is_none());
    }
}

#[test]
fn empty_history_restore_rejects_unbound_counters() {
    // Exact legacy public-API output: two negative empty-window judgements.
    let legacy = r#"{"config":{"cadence_steps":20,"min_progress":1},"history":[],"since_check":0,"strikes":2}"#;
    assert!(serde_json::from_str::<SelfWatch>(legacy).is_err());
    let pristine = serde_json::to_value(watch(20)).unwrap();
    for (counter, value) in [("strikes", 1), ("strikes", 2), ("since_check", 1)] {
        let mut bad = pristine.clone();
        bad[counter] = value.into();
        assert!(serde_json::from_value::<SelfWatch>(bad).is_err());
    }
    let mut restored: SelfWatch = serde_json::from_value(pristine).unwrap();
    for i in 0..20 {
        restored.observe(step(i, false));
    }
    assert!(restored.due());
    let first = restored.judge(Serving::DoesNotServe);
    assert_eq!(first.strikes, 1);
    assert!(first.look_wider.is_none());
    restored.judge(Serving::DoesNotServe);
    // Healthy goal-bound strikes survive restore and still escalate normally.
    let mut restored: SelfWatch =
        serde_json::from_value(serde_json::to_value(restored).unwrap()).unwrap();
    assert!(restored.judge(Serving::DoesNotServe).look_wider.is_some());
}

#[test]
fn config_validation() {
    for (cadence_steps, min_progress) in
        [(0, 1), (MAX_CADENCE + 1, 1), (1, 0), (1, WINDOW as u32 + 1)]
    {
        assert!(
            SelfWatch::new(WatchConfig {
                cadence_steps,
                min_progress
            })
            .is_err()
        );
    }
}
