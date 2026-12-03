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
    let req = remedy_request(&turn, 5).unwrap();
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
    assert!(remedy_request(&Remedy::Rollback("x".into()), 5).is_none());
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
