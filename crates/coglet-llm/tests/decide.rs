use coglet_llm::decide::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

fn p(n: u32) -> Probability {
    Probability::new(n).unwrap()
}
fn request() -> DecideAsk {
    DecideAsk {
        id: "decision-1".into(),
        model: "mock-system-one".into(),
        state: vec![
            StatePart::Text("same immutable state".into()),
            StatePart::Json(json!({"turn":7})),
            StatePart::ImageRef("sha256:public-image".into()),
        ],
        questions: BTreeMap::from([
            (
                "app".into(),
                Question::Choice {
                    instructions: "which app?".into(),
                    options: vec!["mail".into(), "music".into()],
                },
            ),
            (
                "risk".into(),
                Question::Score {
                    instructions: "risk level?".into(),
                    levels: vec!["low".into(), "medium".into(), "high".into()],
                },
            ),
            (
                "interrupt".into(),
                Question::Noul {
                    instructions: "interrupt now?".into(),
                },
            ),
        ]),
    }
}
fn journal() -> Journal {
    Journal::open(":memory:").unwrap()
}

#[test]
fn decide_ask_typed_answers() {
    let r = request();
    let result = journal().ask(&r, &MockBackend).unwrap();
    assert_eq!(result.answers.len(), 3);
    assert_eq!(
        result.answers["app"],
        Answer::Choice {
            choice: "mail".into(),
            probabilities: BTreeMap::from([("mail".into(), p(1_000_000)), ("music".into(), p(0))]),
            confidence: p(1_000_000),
        }
    );
    assert!(matches!(
        result.answers["risk"],
        Answer::Score { score: 0, .. }
    ));
    assert_eq!(
        result.answers["interrupt"],
        Answer::Noul { noul: p(1_000_000) }
    );
    assert_eq!(result.usage, Usage::default());
    result.validate(&r).unwrap();
    assert_eq!(Probability::new(1_000_001), Err(Error::InvalidProbability));
}

#[test]
fn decide_ask_confidence_escalation() {
    let threshold = p(800_000);
    for confidence in [799_999, 800_000, 800_001] {
        for answer in [
            Answer::Choice {
                choice: "mail".into(),
                probabilities: BTreeMap::new(),
                confidence: p(confidence),
            },
            Answer::Score {
                score: 0,
                probabilities: BTreeMap::new(),
                confidence: p(confidence),
            },
            Answer::Noul {
                noul: p(confidence),
            },
        ] {
            assert_eq!(
                answer.route(threshold),
                if confidence < 800_000 {
                    Routing::Escalate
                } else {
                    Routing::Act
                }
            );
        }
    }
    assert_eq!(
        Answer::Noul { noul: p(100_000) }.route(threshold),
        Routing::Act
    );
    assert_eq!(
        Answer::Noul { noul: p(500_000) }.route(threshold),
        Routing::Escalate
    );
    assert_eq!(
        Answer::Noul { noul: p(0) }.route(p(1_000_000)),
        Routing::Act
    );
}

#[test]
fn decide_ask_replay_offline() {
    let dir = std::env::temp_dir().join(format!("typed-decide-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("journal.sqlite");
    let r = request();
    let (expected, bytes) = {
        let mut j = Journal::open(&path).unwrap();
        let expected = j.ask(&r, &MockBackend).unwrap();
        let bytes = j.replay_bytes(&r).unwrap();
        assert_eq!(j.ask(&r, &MockBackend), Err(Error::Conflict));
        (expected, bytes)
    };
    // Reopen without constructing a backend; same answer, routes and exact bytes.
    let j = Journal::open(&path).unwrap();
    assert_eq!(j.replay(&r).unwrap(), expected);
    assert_eq!(j.replay_bytes(&r).unwrap(), bytes);
    replay_runtime_with_typed_reply(&bytes);
    let replayed = j.replay(&r).unwrap();
    for (name, answer) in &expected.answers {
        assert_eq!(
            answer.route(p(800_000)),
            replayed.answers[name].route(p(800_000))
        );
    }
    let mut changed = r.clone();
    changed.state.push(StatePart::Text("changed".into()));
    assert_eq!(j.replay(&changed), Err(Error::Conflict));
    changed = r.clone();
    changed.model = "other".into();
    assert_eq!(j.replay(&changed), Err(Error::Conflict));
    changed = r.clone();
    changed.id = "absent".into();
    assert_eq!(j.replay(&changed), Err(Error::MissingRecording));
    // A parseable but invalid stored result must not cross the typed boundary.
    let conn = rusqlite::Connection::open(&path).unwrap();
    let mut corrupt: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    corrupt["answers"]["app"]["choice"] = json!("unoffered");
    conn.execute(
        "UPDATE typed_decisions SET result=?",
        [corrupt.to_string().into_bytes()],
    )
    .unwrap();
    assert_eq!(j.replay(&r), Err(Error::InvalidAnswer));
    drop(conn);
    drop(j);
    std::fs::remove_dir_all(dir).unwrap();
}

// Compose through the existing llm.complete text envelope, not a new frozen ABI.
// The runtime commits the exact typed answer bytes in the receiving inbox and
// independently replays the real state tree without any decision backend.
fn replay_runtime_with_typed_reply(bytes: &[u8]) {
    use coglet_runtime::{Engine, EngineReport, MockEngine, Runtime, StepHost};
    use serde_json::Value;
    struct Program(Vec<Value>);
    impl Engine for Program {
        fn execute(
            &mut self,
            inputs: &Value,
            host: &mut StepHost,
        ) -> coglet_runtime::Result<EngineReport> {
            MockEngine::new(self.0[inputs["step"].as_u64().unwrap() as usize].clone())
                .execute(inputs, host)
        }
    }
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let case = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "async-llm-two-wakes")
        .unwrap();
    let sends: Vec<Value> = case["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.get("send").cloned())
        .collect();
    let program: Vec<_> = sends.iter().map(|s| s["guest_script"].clone()).collect();
    let mut live = Runtime::from_fixture(&sends[0]).unwrap();
    let mut initial = live.clone();
    let first = live
        .step(&sends[0]["inputs"], &mut Program(program.clone()))
        .unwrap();
    let id = first["journal"]["llm_requests"][0]["id"].as_str().unwrap();
    let mut second = sends[1]["inputs"].clone();
    let mut inbox: Value = serde_json::from_slice(
        &hex::decode(second["boundary"][0]["after"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    inbox["event"]["payload"] = json!({"request_id":id,"status":"succeeded","output":{"text":std::str::from_utf8(bytes).unwrap()}});
    let mut line = serde_json::to_vec(&inbox).unwrap();
    line.push(b'\n');
    second["boundary"][0]["after"] = json!(hex::encode(line));
    let next = live.step(&second, &mut Program(program.clone())).unwrap();
    let expected = vec![
        first["state_hash"].as_str().unwrap().to_owned(),
        next["state_hash"].as_str().unwrap().to_owned(),
    ];
    assert_ne!(expected[0], expected[1]);
    assert_eq!(
        initial
            .replay(live.records(), &mut Program(program.clone()))
            .unwrap(),
        expected
    );
    let mut tampered = live.records().to_vec();
    tampered[1]["boundary"][0]["after"] = json!("00");
    assert!(
        Runtime::from_fixture(&sends[0])
            .unwrap()
            .replay(&tampered, &mut Program(program))
            .is_err()
    );
}

struct Concurrent {
    rendezvous: Arc<(Mutex<usize>, Condvar)>,
    calls: AtomicUsize,
}
impl Backend for Concurrent {
    fn answer(&self, model: &str, state: &[StatePart], q: &Question) -> Result<(Answer, Usage)> {
        assert_eq!(model, "mock-system-one");
        assert_eq!(state, request().state);
        self.calls.fetch_add(1, Ordering::SeqCst);
        let (lock, ready) = &*self.rendezvous;
        let mut count = lock.lock().unwrap();
        *count += 1;
        ready.notify_all();
        let (count, timeout) = ready
            .wait_timeout_while(count, std::time::Duration::from_secs(5), |n| *n < 3)
            .unwrap();
        assert!(
            !timeout.timed_out() && *count == 3,
            "questions did not overlap"
        );
        drop(count);
        let (answer, _) = MockBackend.answer(model, state, q)?;
        Ok((
            answer,
            Usage {
                input_tokens: 2,
                cost_microunits: 3,
            },
        ))
    }
}
#[test]
fn decide_ask_parallel_isolated_questions() {
    let backend = Concurrent {
        rendezvous: Arc::new((Mutex::new(0), Condvar::new())),
        calls: AtomicUsize::new(0),
    };
    let result = journal().ask(&request(), &backend).unwrap();
    assert_eq!(backend.calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        result.usage,
        Usage {
            input_tokens: 6,
            cost_microunits: 9
        }
    );
}

#[test]
fn decide_ask_rejects_invalid_answers() {
    let r = request();
    let good = journal().ask(&r, &MockBackend).unwrap();
    let mut bad = good.clone();
    bad.answers.remove("app");
    assert_eq!(bad.validate(&r), Err(Error::InvalidAnswer));
    bad = good.clone();
    bad.answers
        .insert("extra".into(), Answer::Noul { noul: p(1) });
    assert_eq!(bad.validate(&r), Err(Error::InvalidAnswer));
    bad = good.clone();
    bad.answers
        .insert("app".into(), Answer::Noul { noul: p(1) });
    assert_eq!(bad.validate(&r), Err(Error::InvalidAnswer));
    for (choice, distribution) in [
        ("illegal", vec![("mail", 1_000_000), ("music", 0)]),
        ("mail", vec![("mail", 999_999), ("music", 0)]),
        ("mail", vec![("mail", 1_000_000), ("alien", 0)]),
        ("mail", vec![("mail", 1_000_000)]),
    ] {
        bad = good.clone();
        bad.answers.insert(
            "app".into(),
            Answer::Choice {
                choice: choice.into(),
                probabilities: distribution
                    .into_iter()
                    .map(|(s, n)| (s.into(), p(n)))
                    .collect(),
                confidence: p(1_000_000),
            },
        );
        assert_eq!(bad.validate(&r), Err(Error::InvalidAnswer));
    }
    bad = good.clone();
    if let Answer::Score { score, .. } = bad.answers.get_mut("risk").unwrap() {
        *score = 3;
    }
    assert_eq!(bad.validate(&r), Err(Error::InvalidAnswer));
}

struct Fails;
impl Backend for Fails {
    fn answer(&self, _: &str, _: &[StatePart], _: &Question) -> Result<(Answer, Usage)> {
        Err(Error::Backend)
    }
}
#[test]
fn decide_ask_failure_is_not_retried_or_replayed() {
    let mut j = journal();
    let r = request();
    assert_eq!(j.ask(&r, &Fails), Err(Error::Backend));
    assert_eq!(j.replay(&r), Err(Error::MissingRecording));
    assert_eq!(j.ask(&r, &MockBackend), Err(Error::Conflict));
}

#[test]
fn decide_ask_rejects_requests_before_backend() {
    let mut r = request();
    r.questions.insert(
        "app".into(),
        Question::Choice {
            instructions: "pick".into(),
            options: vec!["same".into(), "same".into()],
        },
    );
    assert_eq!(journal().ask(&r, &Fails), Err(Error::InvalidRequest));
    r = request();
    r.questions.clear();
    assert_eq!(journal().ask(&r, &Fails), Err(Error::InvalidRequest));
    r = request();
    r.state.clear();
    assert_eq!(journal().ask(&r, &Fails), Err(Error::InvalidRequest));
    r = request();
    r.state = vec![StatePart::Text("x".repeat(1_048_576))];
    assert_eq!(journal().ask(&r, &Fails), Err(Error::InvalidRequest));
    r = request();
    for i in 0..MAX_QUESTIONS {
        r.questions.insert(
            format!("q{i}"),
            Question::Noul {
                instructions: "atomic?".into(),
            },
        );
    }
    assert_eq!(journal().ask(&r, &Fails), Err(Error::InvalidRequest));
}
