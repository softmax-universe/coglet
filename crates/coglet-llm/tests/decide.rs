use coglet_llm::decide::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

// Count only the validation thread, excluding fixture setup and parallel tests.
struct CountingAllocator;
thread_local! {
    static VALIDATION_ALLOCS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}
fn count_allocation(size: usize) {
    if size >= 4096 {
        let _ = VALIDATION_ALLOCS.try_with(|n| {
            if let Some(count) = n.get() {
                n.set(Some(count + 1));
            }
        });
    }
}
unsafe impl std::alloc::GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        count_allocation(layout.size());
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, size: usize) -> *mut u8 {
        count_allocation(size);
        unsafe { std::alloc::System.realloc(ptr, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn numeric_preflight_does_not_materialize_digits() {
    // The ordinary build exercises primitive formatting. The same test with
    // --features serde_json/arbitrary_precision exercises string-backed numbers.
    let mut r = request();
    for digits in [
        "1.25".to_owned(),
        "7".repeat(4096),
        "7".repeat(RECORD_LIMIT + 1),
    ] {
        let Ok(number) = serde_json::from_str::<serde_json::Number>(&digits) else {
            // Large numbers are unrepresentable without arbitrary_precision.
            continue;
        };
        r.state = vec![StatePart::Json(serde_json::Value::Number(number))];
        let expected = if canonical_request(&r).len() > RECORD_LIMIT {
            Err(Error::InvalidRequest)
        } else {
            Ok(())
        };
        VALIDATION_ALLOCS.with(|n| n.set(Some(0)));
        let result = r.validate();
        let allocations = VALIDATION_ALLOCS.with(|n| n.replace(None).unwrap());
        assert_eq!(result, expected);
        assert_eq!(allocations, 0, "validation must borrow numeric digits");
    }
}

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

const RECORD_LIMIT: usize = 1_048_576;

// Independent oracle for the unchanged persisted shape, including sorted keys.
fn canonical_request(r: &DecideAsk) -> Vec<u8> {
    let state: Vec<_> = r
        .state
        .iter()
        .map(|part| match part {
            StatePart::Text(s) => json!({"text": s}),
            StatePart::Json(v) => json!({"json": v}),
            StatePart::ImageRef(s) => json!({"image_ref": s}),
        })
        .collect();
    let questions: BTreeMap<_, _> = r
        .questions
        .iter()
        .map(|(name, q)| {
            (
                name,
                match q {
                    Question::Choice {
                        instructions,
                        options,
                    } => json!({"kind":"choice","instructions":instructions,"options":options}),
                    Question::Score {
                        instructions,
                        levels,
                    } => json!({"kind":"score","instructions":instructions,"levels":levels}),
                    Question::Noul { instructions } => {
                        json!({"kind":"noul","instructions":instructions})
                    }
                },
            )
        })
        .collect();
    serde_json::to_vec(&json!({"id":r.id,"model":r.model,"state":state,"questions":questions}))
        .unwrap()
}

struct CountCalls(AtomicUsize);
impl Backend for CountCalls {
    fn answer(&self, model: &str, state: &[StatePart], q: &Question) -> Result<(Answer, Usage)> {
        self.0.fetch_add(1, Ordering::SeqCst);
        MockBackend.answer(model, state, q)
    }
}

fn assert_refused_without_claim(r: &DecideAsk) {
    let mut j = journal();
    let backend = CountCalls(AtomicUsize::new(0));
    assert_eq!(r.validate(), Err(Error::InvalidRequest));
    assert_eq!(j.ask(r, &backend), Err(Error::InvalidRequest));
    assert_eq!(j.replay_bytes(r), Err(Error::InvalidRequest));
    assert_eq!(j.replay(r), Err(Error::InvalidRequest));
    assert_eq!(backend.0.load(Ordering::SeqCst), 0);
    // Reusing the same id with valid input proves no pending claim was made.
    let mut valid = request();
    valid.id = r.id.clone();
    j.ask(&valid, &backend).unwrap();
    assert_eq!(backend.0.load(Ordering::SeqCst), valid.questions.len());
}

#[test]
fn oversized_state_rejected_before_backend_or_claim() {
    for state in [
        StatePart::Text("x".repeat(RECORD_LIMIT * 2)),
        StatePart::ImageRef("x".repeat(RECORD_LIMIT * 2)),
        StatePart::Json(json!({"huge": "x".repeat(RECORD_LIMIT * 2)})),
    ] {
        let mut r = request();
        r.state = vec![state];
        assert_refused_without_claim(&r);
    }
    let mut r = request();
    r.questions.insert(
        "interrupt".into(),
        Question::Noul {
            instructions: "x".repeat(RECORD_LIMIT * 2),
        },
    );
    assert_refused_without_claim(&r);
    r = request();
    r.state = vec![StatePart::Text(String::new()); RECORD_LIMIT];
    assert_refused_without_claim(&r);
}

#[test]
fn escaped_text_encoded_limit() {
    // Every ASCII control, quote, backslash and multibyte UTF-8; '/' is not escaped.
    let escapes: String = (0..=31).map(char::from).chain("\"\\/é🦀".chars()).collect();
    for part in [
        StatePart::Text(escapes.repeat(8192)),
        StatePart::ImageRef(escapes.repeat(8192)),
        StatePart::Json(json!({escapes.clone(): escapes.repeat(8192)})),
    ] {
        let mut r = request();
        r.state = vec![part];
        assert!(canonical_request(&r).len() > RECORD_LIMIT);
        assert_refused_without_claim(&r);
    }
    let mut r = request();
    r.state.push(StatePart::Json(
        json!({escapes.clone(): [null, true, false, -17, 1.25, escapes]}),
    ));
    r.questions.insert(
        "interrupt".into(),
        Question::Noul {
            instructions: "\0".repeat(RECORD_LIMIT / 6),
        },
    );
    assert!(canonical_request(&r).len() > RECORD_LIMIT);
    assert_refused_without_claim(&r);
}

#[test]
fn nested_json_budget_rejected() {
    let mut r = request();
    let mut value = json!(null);
    for _ in 0..64 {
        value = json!([value]);
    }
    r.state = vec![StatePart::Json(value.clone())];
    let mut j = journal();
    let result = j.ask(&r, &MockBackend).unwrap();
    assert_eq!(j.replay(&r).unwrap(), result);
    r.state = vec![StatePart::Json(json!([value]))];
    assert!(canonical_request(&r).len() < RECORD_LIMIT);
    assert_refused_without_claim(&r);
    // Small encoded values can exceed the work limit without hitting the byte cap.
    r.state = vec![StatePart::Json(json!(vec![
        serde_json::Value::Null;
        131_072
    ]))];
    assert!(canonical_request(&r).len() < RECORD_LIMIT);
    assert_refused_without_claim(&r);
    // The work budget is shared by all JSON state parts, not reset per part.
    r.state = (0..2)
        .map(|_| StatePart::Json(json!(vec![serde_json::Value::Null; 65_536])))
        .collect();
    assert_refused_without_claim(&r);
}

#[test]
fn exact_limit_roundtrip() {
    let path =
        std::env::temp_dir().join(format!("typed-decide-limit-{}.sqlite", std::process::id()));
    let mut r = request();
    let escapes: String = (0..=31).map(char::from).chain("\"\\/é🦀".chars()).collect();
    r.state = vec![
        StatePart::Text(String::new()),
        StatePart::ImageRef(escapes.clone()),
        StatePart::Json(json!({escapes.clone(): [null, true, false, -17, 1.25, escapes]})),
    ];
    let padding = RECORD_LIMIT - canonical_request(&r).len();
    r.state[0] = StatePart::Text("x".repeat(padding));
    let expected = canonical_request(&r);
    assert_eq!(expected.len(), RECORD_LIMIT);
    r.validate().unwrap();
    let result;
    let bytes;
    {
        let mut j = Journal::open(&path).unwrap();
        result = j.ask(&r, &MockBackend).unwrap();
        bytes = j.replay_bytes(&r).unwrap();
    }
    let conn = rusqlite::Connection::open(&path).unwrap();
    let stored: Vec<u8> = conn
        .query_row(
            "SELECT request FROM typed_decisions WHERE id=?",
            [&r.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, expected);
    drop(conn);
    let j = Journal::open(&path).unwrap();
    assert_eq!(j.replay(&r).unwrap(), result);
    assert_eq!(j.replay_bytes(&r).unwrap(), bytes);
    if let StatePart::Text(s) = &mut r.state[0] {
        s.push('x');
    }
    assert_eq!(canonical_request(&r).len(), RECORD_LIMIT + 1);
    assert_refused_without_claim(&r);
    drop(j);
    std::fs::remove_file(path).unwrap();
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
