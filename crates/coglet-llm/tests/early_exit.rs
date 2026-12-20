//! Deterministic early-exit gate: skip, ambiguity, budget, replay, recorded fixture.
//! Offline fixtures only; no provider, network, wall clock or randomness.
use coglet_llm::decide::{
    Answer, DecideAsk, DecideResult, Probability, Question, StatePart, Usage,
};
use coglet_llm::early_exit::{
    CAPABILITY, Decision, Error, FirstPass, Gate, Policy, Reason, Saved, Trace, evaluate,
};
use coglet_types::task_scope::{TaskBudget, TaskScopeError, TaskScopeRouter};
use std::{cell::Cell, collections::BTreeMap, time::Duration, time::Instant};

fn p(n: u32) -> Probability {
    Probability::new(n).unwrap()
}
fn policy() -> Policy {
    Policy::new(p(700_000), p(300_000)).unwrap()
}
fn request() -> DecideAsk {
    DecideAsk {
        id: "r1".into(),
        model: "fixture-only".into(),
        state: vec![StatePart::Text("offline test state".into())],
        questions: BTreeMap::from([(
            "move".into(),
            Question::Choice {
                instructions: "select a legal move".into(),
                options: vec!["wait".into(), "east".into()],
            },
        )]),
    }
}
fn choice(pick: &str, east: u32, conf: u32) -> DecideResult {
    DecideResult {
        answers: BTreeMap::from([(
            "move".into(),
            Answer::Choice {
                choice: pick.into(),
                probabilities: BTreeMap::from([
                    ("east".into(), p(east)),
                    ("wait".into(), p(1_000_000 - east)),
                ]),
                confidence: p(conf),
            },
        )]),
        usage: Usage {
            input_tokens: 12,
            cost_microunits: 0,
        },
    }
}
fn scope(max_calls: u64, max_tokens: u64) -> coglet_types::task_scope::TaskScope {
    TaskScopeRouter::<()>::new(4)
        .unwrap()
        .root(
            "root".into(),
            [CAPABILITY.to_owned()].into(),
            TaskBudget {
                max_calls,
                max_tokens,
                deadline: Instant::now() + Duration::from_secs(600),
            },
            1,
        )
        .unwrap()
        .1
}

#[test]
fn unambiguous_first_pass_skips_second_pass() {
    let first = choice("east", 800_000, 800_000);
    let calls = Cell::new(0);
    let mut gate = Gate::new(policy());
    let out = gate
        .resolve(&request(), FirstPass::Answered(&first), 512, None, || {
            calls.set(calls.get() + 1);
            Ok(choice("wait", 100_000, 900_000))
        })
        .unwrap();
    assert!(out.skipped);
    assert_eq!(calls.get(), 0);
    assert_eq!(out.result, first);
    let e = &gate.trace().entries()[0];
    assert_eq!(
        (e.decision, e.reason),
        (Decision::Skip, Reason::Unambiguous)
    );
    assert_eq!(
        e.saved,
        Saved {
            calls: 1,
            tokens: 512
        }
    );
}

#[test]
fn ambiguity_refusal_failure_and_opt_out_always_run() {
    let req = request();
    let cases = [
        (
            FirstPass::Answered(&choice("east", 550_000, 900_000)),
            Reason::LowMargin,
        ),
        (
            FirstPass::Answered(&choice("east", 900_000, 400_000)),
            Reason::LowConfidence,
        ),
        (
            FirstPass::Answered(&choice("wait", 900_000, 900_000)),
            Reason::Inconsistent,
        ),
        (
            FirstPass::Answered(&choice("east", 500_000, 900_000)),
            Reason::LowMargin,
        ),
        (
            FirstPass::Answered(&DecideResult {
                answers: BTreeMap::new(),
                usage: Usage::default(),
            }),
            Reason::Empty,
        ),
        (FirstPass::Refused, Reason::Refused),
        (FirstPass::Failed, Reason::Failed),
    ];
    for (first, reason) in cases {
        let v = evaluate(Some(&policy()), &req, first);
        assert_eq!((v.decision, v.reason), (Decision::Run, reason));
    }
    // An answer that does not satisfy the request is invalid, not skippable.
    let mut bad = choice("east", 800_000, 800_000);
    bad.answers
        .insert("extra".into(), Answer::Noul { noul: p(0) });
    let v = evaluate(Some(&policy()), &req, FirstPass::Answered(&bad));
    assert_eq!((v.decision, v.reason), (Decision::Run, Reason::Invalid));
    // Opt-out never skips, even on a perfectly unambiguous record.
    let good = choice("east", 1_000_000, 1_000_000);
    let v = evaluate(None, &req, FirstPass::Answered(&good));
    assert_eq!((v.decision, v.reason), (Decision::Run, Reason::Disabled));
    // Ambiguity runs the second pass and returns its (validated) result.
    let second = choice("wait", 300_000, 700_000);
    let mut gate = Gate::new(policy());
    let first = choice("east", 550_000, 900_000);
    let out = gate
        .resolve(&req, FirstPass::Answered(&first), 512, None, || {
            Ok(second.clone())
        })
        .unwrap();
    assert!(!out.skipped);
    assert_eq!(out.result, second);
    assert_eq!(gate.trace().entries()[0].saved, Saved::default());
    // An invalid second result is rejected rather than returned.
    let junk = DecideResult {
        answers: BTreeMap::new(),
        usage: Usage::default(),
    };
    assert!(
        Gate::disabled()
            .resolve(&req, FirstPass::Refused, 1, None, || Ok(junk))
            .is_err()
    );
}

#[test]
fn noul_and_score_use_certainty_and_margin() {
    let mut req = request();
    req.questions.insert(
        "ok".into(),
        Question::Noul {
            instructions: "approve?".into(),
        },
    );
    req.questions.insert(
        "risk".into(),
        Question::Score {
            instructions: "rate".into(),
            levels: vec!["low".into(), "high".into()],
        },
    );
    let mut first = choice("east", 800_000, 800_000);
    first
        .answers
        .insert("ok".into(), Answer::Noul { noul: p(50_000) });
    let score = |s: u8, high: u32| Answer::Score {
        score: s,
        probabilities: BTreeMap::from([
            ("low".into(), p(1_000_000 - high)),
            ("high".into(), p(high)),
        ]),
        confidence: p(900_000),
    };
    first.answers.insert("risk".into(), score(1, 900_000));
    // A confident false (noul 0.05) is certain, so it is not ambiguity.
    assert_eq!(
        evaluate(Some(&policy()), &req, FirstPass::Answered(&first)).decision,
        Decision::Skip
    );
    first
        .answers
        .insert("ok".into(), Answer::Noul { noul: p(500_000) });
    let v = evaluate(Some(&policy()), &req, FirstPass::Answered(&first));
    assert_eq!(
        (v.reason, v.question.as_deref()),
        (Reason::LowConfidence, Some("ok"))
    );
    first
        .answers
        .insert("ok".into(), Answer::Noul { noul: p(50_000) });
    first.answers.insert("risk".into(), score(0, 900_000));
    let v = evaluate(Some(&policy()), &req, FirstPass::Answered(&first));
    assert_eq!(
        (v.reason, v.question.as_deref()),
        (Reason::Inconsistent, Some("risk"))
    );
}

#[test]
fn zero_thresholds_are_rejected() {
    assert_eq!(Policy::new(p(0), p(1)), Err(Error::Policy));
    assert_eq!(Policy::new(p(1), p(0)), Err(Error::Policy));
}

#[test]
fn budget_accounting_charges_only_runs() {
    let root = scope(2, 1_000);
    let req = request();
    let sure = choice("east", 800_000, 800_000);
    let unsure = choice("east", 550_000, 900_000);
    let mut gate = Gate::new(policy());
    // Any number of skips leaves the root untouched.
    for _ in 0..5 {
        gate.resolve(
            &req,
            FirstPass::Answered(&sure),
            400,
            Some(&root),
            || unreachable!(),
        )
        .unwrap();
    }
    assert_eq!(root.usage().unwrap().calls, 0);
    assert_eq!(
        gate.trace().saved(),
        Saved {
            calls: 5,
            tokens: 2_000
        }
    );
    // Runs charge one call and the declared tokens each.
    for n in 1..=2 {
        gate.resolve(&req, FirstPass::Answered(&unsure), 400, Some(&root), || {
            Ok(sure.clone())
        })
        .unwrap();
        assert_eq!(root.usage().unwrap().calls, n);
        assert_eq!(root.usage().unwrap().tokens, 400 * n);
    }
    // A third run exceeds max_calls: refused before the closure, but traced.
    let ran = Cell::new(false);
    let err = gate
        .resolve(&req, FirstPass::Answered(&unsure), 400, Some(&root), || {
            ran.set(true);
            Ok(sure.clone())
        })
        .unwrap_err();
    assert_eq!(err, Error::Scope(TaskScopeError::Calls));
    assert!(!ran.get());
    assert_eq!(
        gate.trace().entries().last().unwrap().decision,
        Decision::Run
    );
    // Skips still succeed on an exhausted root: the gate saves the very call it cannot afford.
    assert!(
        gate.resolve(
            &req,
            FirstPass::Answered(&sure),
            400,
            Some(&root),
            || unreachable!()
        )
        .unwrap()
        .skipped
    );
    // Token ceilings are enforced on runs only.
    let small = scope(10, 100);
    let err = Gate::disabled()
        .resolve(&req, FirstPass::Refused, 101, Some(&small), || {
            Ok(sure.clone())
        })
        .unwrap_err();
    assert_eq!(err, Error::Scope(TaskScopeError::Tokens));
    assert_eq!(small.usage().unwrap().calls, 0);
}

#[test]
fn replay_is_deterministic_and_detects_drift() {
    let req = request();
    let inputs = [
        choice("east", 800_000, 800_000),
        choice("east", 550_000, 900_000),
        choice("east", 900_000, 900_000),
    ];
    let record = || {
        let mut gate = Gate::new(policy());
        for first in &inputs {
            let mut r = req.clone();
            r.id = format!("r{}", gate.trace().entries().len());
            gate.resolve(&r, FirstPass::Answered(first), 256, None, || {
                Ok(inputs[0].clone())
            })
            .unwrap();
        }
        gate.trace().to_json()
    };
    let a = record();
    assert_eq!(a, record());
    let trace = Trace::from_json(&a).unwrap();
    assert_eq!(trace.to_json(), a);
    for (i, first) in inputs.iter().enumerate() {
        let mut r = req.clone();
        r.id = format!("r{i}");
        trace
            .replay(i, Some(&policy()), &r, FirstPass::Answered(first), 256)
            .unwrap();
        // Drifted policy, record or declared tokens fail closed.
        let strict = Policy::new(p(950_000), p(300_000)).unwrap();
        let drift = trace.replay(i, Some(&strict), &r, FirstPass::Answered(first), 256);
        if i != 1 {
            assert_eq!(drift, Err(Error::Mismatch));
        }
    }
    assert_eq!(
        trace.replay(
            0,
            Some(&policy()),
            &req,
            FirstPass::Answered(&inputs[0]),
            255
        ),
        Err(Error::Mismatch)
    );
    assert!(Trace::from_json(b"{\"version\":2,\"entries\":[]}").is_err());
    assert!(Trace::from_json(b"not json").is_err());
}

fn answer_json(v: &serde_json::Value) -> Answer {
    let probabilities = v["probabilities"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), p(v.as_u64().unwrap() as u32)))
        .collect();
    Answer::Choice {
        choice: v["choice"].as_str().unwrap().into(),
        probabilities,
        confidence: p(v["confidence"].as_u64().unwrap() as u32),
    }
}

#[test]
fn recorded_fixture_result_is_unchanged_by_gate() {
    let f: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/early_exit_replay.json")).unwrap();
    assert_eq!(f["version"], 1);
    let policy = Policy::new(
        p(f["policy"]["min_confidence"].as_u64().unwrap() as u32),
        p(f["policy"]["min_margin"].as_u64().unwrap() as u32),
    )
    .unwrap();
    let tokens = f["second_pass_tokens"].as_u64().unwrap();
    let mut req = request();
    req.id = f["request"]["id"].as_str().unwrap().into();
    let (mut skips, mut runs) = (0, 0);
    let mut gated = Gate::new(policy);
    let mut baseline = Gate::disabled();
    for case in f["cases"].as_array().unwrap() {
        let wrap = |a: &serde_json::Value| DecideResult {
            answers: BTreeMap::from([("move".into(), answer_json(a))]),
            usage: Usage::default(),
        };
        let (first, second) = (wrap(&case["first"]), wrap(&case["second"]));
        let with_gate = gated
            .resolve(&req, FirstPass::Answered(&first), tokens, None, || {
                Ok(second.clone())
            })
            .unwrap();
        let always_second = baseline
            .resolve(&req, FirstPass::Answered(&first), tokens, None, || {
                Ok(second.clone())
            })
            .unwrap();
        let e = gated.trace().entries().last().unwrap();
        assert_eq!(
            e.decision == Decision::Skip,
            case["decision"] == "skip",
            "{}",
            case["name"]
        );
        assert_eq!(e.reason.as_str(), case["reason"].as_str().unwrap());
        assert_eq!(with_gate.skipped, case["decision"] == "skip");
        assert!(!always_second.skipped);
        if with_gate.skipped {
            skips += 1;
            // The same decisions, so the same task outcome as always running pass two.
            for (name, a) in &with_gate.result.answers {
                let (Answer::Choice { choice: x, .. }, Answer::Choice { choice: y, .. }) =
                    (a, &always_second.result.answers[name])
                else {
                    unreachable!()
                };
                assert_eq!(x, y, "{}", case["name"]);
            }
        } else {
            runs += 1;
            assert_eq!(with_gate.result, always_second.result);
        }
    }
    assert_eq!((skips, runs), (1, 3));
    assert_eq!(gated.trace().saved(), Saved { calls: 1, tokens });
    assert_eq!(baseline.trace().saved(), Saved::default());
}
