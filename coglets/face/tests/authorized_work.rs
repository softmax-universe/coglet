use ciborium::Value;
use coglet_face::{STATE_PATH, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use std::collections::BTreeMap;
#[derive(Default, Clone)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
    timers: usize,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if op == Operation::Timer {
            self.timers += 1;
        } else {
            assert_eq!(op, Operation::Emit);
            self.actions.push(
                coglet_types::decode("action", bytes)
                    .unwrap()
                    .deserialized()
                    .unwrap(),
            );
        }
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
fn setup() -> Memory {
    let mut m = Memory::default();
    m.files.insert("/code/face/work.json".into(),serde_json::to_vec(&serde_json::json!({"catalog_sha256":include_str!("../../../spec/catalogs/intent.catalog.v1.sha256").trim(),"speech_source":format!("surface:{}","b".repeat(64)),"router_source":format!("surface:{}","a".repeat(64)),"executor":format!("coglet:{}","e".repeat(64)),"timeout_us":1000})).unwrap());
    m
}
fn run(m: &mut Memory, step: u64, now: u64, es: &[Event]) -> Result<(), HostError> {
    let mut n = m.clone();
    wake(&mut Context::new(&mut n, step, now, 42), es)?;
    *m = n;
    Ok(())
}
#[test]
fn closed_work_configuration_refuses_positional_array() {
    let mut m = setup();
    let path = "/code/face/work.json";
    let v: serde_json::Value = serde_json::from_slice(&m.files[path]).unwrap();
    let positional = serde_json::json!([
        v["catalog_sha256"],
        v["speech_source"],
        v["router_source"],
        v["executor"],
        v["timeout_us"]
    ]);
    m.files
        .insert(path.into(), serde_json::to_vec(&positional).unwrap());
    assert!(matches!(
        run(&mut m, 1, 100, &[intent(1)]),
        Err(HostError::InvalidArgument)
    ));
    assert!(m.actions.is_empty());
}
fn intent(call: u64) -> Event {
    Event {
        source: format!("surface:{}", "b".repeat(64)),
        kind: "speech.work_intent".into(),
        seq: call,
        logical_time: 100,
        correlation_id: "d".repeat(32),
        payload: BTreeMap::from([
            ("turn".into(), Value::Text("c".repeat(32))),
            ("call".into(), Value::Text(format!("{call:032x}"))),
            ("epoch".into(), Value::Integer(3.into())),
            ("name".into(), Value::Text("remember".into())),
            (
                "arguments".into(),
                Value::Map(vec![(
                    Value::Text("note".into()),
                    Value::Text("private note".into()),
                )]),
            ),
        ]),
    }
}
fn report(a: &Action, status: &str) -> Event {
    let mut payload = a.args.clone();
    payload.remove("kind");
    payload.remove("text");
    payload.insert("status".into(), Value::Text(status.into()));
    payload.insert("summary".into(), Value::Text("saved".into()));
    if matches!(status, "failed" | "cancelled" | "needs_help") {
        payload.insert(
            "error".into(),
            coglet_face::tools::error_value(if status == "cancelled" {
                "cancelled"
            } else {
                "unavailable"
            }),
        );
    }
    Event {
        source: format!("surface:{}", "a".repeat(64)),
        kind: "intent.report".into(),
        seq: 1,
        logical_time: 100,
        correlation_id: a.correlation_id.clone(),
        payload,
    }
}
#[test]
fn projection_inbox_reports_cannot_satisfy_or_wedge_authorized_work() {
    for projecting in [false, true] {
        let mut m = setup();
        if projecting {
            m.files.insert(
                coglet_face::projection::CONFIG.into(),
                serde_json::to_vec(&serde_json::json!({
                "mission_source":format!("coglet:{}","e".repeat(64)),
                "router_source":format!("surface:{}","a".repeat(64)),
                "speech_source":format!("surface:{}","b".repeat(64)),"voice":"off"}))
                .unwrap(),
            );
        }
        run(&mut m, 1, 100, &[intent(1)]).unwrap();
        let legitimate = report(&m.actions[0], "succeeded");
        let mut unjoined = legitimate.clone();
        unjoined.seq = 99;
        let before: serde_json::Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
        let row = serde_json::json!({"index":0,"id":"1".repeat(32),"sender":unjoined.source,"event":unjoined});
        m.files.insert(
            coglet_face::INBOX_PATH.into(),
            format!("{row}\n").into_bytes(),
        );
        let wake:Event=serde_json::from_value(serde_json::json!({"source":coglet_face::ID,"kind":"runtime.inbox","seq":1,
            "logical_time":200,"correlation_id":"d".repeat(32),"payload":{"index":0,"id":"1".repeat(32)}})).unwrap();
        run(&mut m, 2, 200, &[wake]).unwrap();
        assert_eq!(
            m.actions.len(),
            1,
            "inbox report cannot publish a Work result"
        );
        let after: serde_json::Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
        assert_eq!(
            before["work"], after["work"],
            "no pending/sequence poisoning"
        );
        run(&mut m, 3, 300, &[legitimate]).unwrap();
        assert_eq!(
            m.actions.len(),
            2,
            "properly admitted report must still finish"
        );
        assert_eq!(m.actions[1].capability, "speech.work_result");
    }
}
#[test]
fn bound_report_is_single_terminal_and_no_private_mapping() {
    for status in ["succeeded", "failed", "cancelled", "needs_help"] {
        let mut m = setup();
        run(&mut m, 1, 100, &[intent(1)]).unwrap();
        assert_eq!(m.actions.len(), 1);
        assert_eq!(m.actions[0].capability, "intent.request");
        assert_eq!(m.timers, 1);
        assert!(!String::from_utf8_lossy(&m.files[STATE_PATH]).contains("private note"));
        let r = report(&m.actions[0], status);
        let mut working = report(&m.actions[0], "working");
        run(&mut m, 2, 200, &[working.clone()]).unwrap();
        assert_eq!(m.actions.len(), 1);
        working.kind = "irrelevant".into();
        run(&mut m, 3, 200, &[r.clone(), r.clone()]).unwrap();
        assert_eq!(m.actions.len(), 2);
        assert_eq!(m.actions[1].capability, "speech.work_result");
        assert_eq!(m.actions[1].correlation_id, "d".repeat(32));
        run(&mut m, 4, 200, &[r, intent(1)]).unwrap();
        assert_eq!(m.actions.len(), 2);
    }
}
#[test]
fn every_identity_field_and_unbound_hub_report_is_ignored() {
    let mut m = setup();
    run(&mut m, 1, 100, &[intent(1)]).unwrap();
    let r = report(&m.actions[0], "succeeded");
    let mut bad = Vec::new();
    for key in [
        "owner", "executor", "request", "turn", "call", "deadline", "epoch",
    ] {
        let mut e = r.clone();
        e.payload.insert(key.into(), Value::Text("wrong".into()));
        bad.push(e);
    }
    let mut e = r.clone();
    e.source = format!("hub:{}", "a".repeat(64));
    bad.push(e);
    let mut e = r.clone();
    e.correlation_id = "f".repeat(32);
    bad.push(e);
    let mut e = r.clone();
    e.payload.insert("extra".into(), Value::Bool(true));
    bad.push(e);
    run(&mut m, 2, 200, &bad).unwrap();
    assert_eq!(m.actions.len(), 1);
    run(&mut m, 3, 200, &[r]).unwrap();
    assert_eq!(m.actions.len(), 2);
}
#[test]
fn admission_failure_and_timeout_release_without_success() {
    for timeout in [false, true] {
        let mut m = setup();
        run(&mut m, 1, 100, &[intent(1)]).unwrap();
        let a = &m.actions[0];
        let outcome = Event {
            source: format!("surface:{}", "a".repeat(64)),
            kind: "action.outcome".into(),
            seq: 1,
            logical_time: 200,
            correlation_id: a.correlation_id.clone(),
            payload: BTreeMap::from([
                ("id".into(), Value::Text(a.id.clone())),
                ("status".into(), Value::Text("failed".into())),
            ]),
        };
        let r = report(a, "succeeded");
        run(
            &mut m,
            2,
            if timeout { 1100 } else { 200 },
            if timeout {
                &[]
            } else {
                std::slice::from_ref(&outcome)
            },
        )
        .unwrap();
        assert_eq!(
            m.actions.last().unwrap().args["status"],
            Value::Text("failed".into())
        );
        let n = m.actions.len();
        run(&mut m, 3, 1200, &[r]).unwrap();
        assert_eq!(m.actions.len(), n);
    }
}
#[test]
fn done_barge_new_turn_and_epoch_fence_even_same_batch_reports() {
    for kind in [
        "speech.work_done",
        "speech.barge_in",
        "speech.start",
        "higher_epoch",
    ] {
        let mut m = setup();
        run(&mut m, 1, 100, &[intent(1)]).unwrap();
        let r = report(&m.actions[0], "succeeded");
        let mut e = intent(2);
        e.kind = kind.into();
        e.payload.remove("arguments");
        e.payload.remove("name");
        e.payload
            .insert("call".into(), Value::Text(format!("{:032x}", 1)));
        if kind == "speech.start" {
            e.payload
                .insert("utterance".into(), Value::Text("f".repeat(32)));
        }
        if kind == "higher_epoch" {
            e = intent(2);
            e.payload.insert("epoch".into(), Value::Integer(4.into()));
            run(&mut m, 2, 200, &[e, r]).unwrap();
        } else {
            run(&mut m, 2, 200, &[r, e]).unwrap();
        }
        assert!(
            !m.actions
                .iter()
                .any(|a| a.capability == "speech.work_result")
        );
        assert!(m.actions.iter().any(|a| a.capability == "intent.cancel"));
    }
}
#[test]
fn four_pending_128_per_epoch_no_eviction() {
    let mut m = setup();
    for i in 1..=128 {
        run(&mut m, i, 100, &[intent(i)]).unwrap();
    }
    assert_eq!(m.timers, 4);
    assert_eq!(
        m.actions
            .iter()
            .filter(|a| a.capability == "intent.request")
            .count(),
        4
    );
    assert!(matches!(
        run(&mut m, 129, 100, &[intent(129)]),
        Err(HostError::ResourceExhausted)
    ));
    let s: serde_json::Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
    assert_eq!(s["work"]["ledger"].as_array().unwrap().len(), 128);
    let old = report(&m.actions[0], "succeeded");
    let mut next = intent(129);
    next.payload
        .insert("epoch".into(), Value::Integer(4.into()));
    next.payload
        .insert("turn".into(), Value::Text("f".repeat(32)));
    run(&mut m, 129, 100, &[next]).unwrap();
    let count = m.actions.len();
    let mut stale = intent(130);
    stale
        .payload
        .insert("call".into(), Value::Text(format!("{:032x}", 1)));
    run(&mut m, 130, 100, &[old, stale]).unwrap();
    assert_eq!(
        m.actions.len(),
        count,
        "old epoch cannot reopen after ledger reset"
    );
    let s: serde_json::Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
    assert_eq!(s["work"]["ledger"].as_array().unwrap().len(), 1);
}

#[test]
fn sdk_work_done_fences_with_fresh_correlation_but_requires_exact_work_tuple() {
    let mut m = setup();
    run(&mut m, 1, 100, &[intent(1)]).unwrap();
    let r = report(&m.actions[0], "succeeded");
    let mut done = intent(2);
    done.kind = "speech.work_done".into();
    done.correlation_id = "f".repeat(32); // SDK assigns a fresh correlation.
    done.payload
        .insert("call".into(), Value::Text(format!("{:032x}", 1)));
    done.payload.remove("name");
    done.payload.remove("arguments");
    let mut foreign = done.clone();
    foreign
        .payload
        .insert("epoch".into(), Value::Integer(2.into()));
    run(&mut m, 2, 200, &[foreign]).unwrap();
    assert_eq!(
        m.actions.len(),
        1,
        "foreign epoch cannot cancel current work"
    );
    done.seq = 3;
    run(&mut m, 3, 200, &[r.clone(), done]).unwrap();
    assert_eq!(m.actions.len(), 2);
    assert_eq!(m.actions[1].capability, "intent.cancel");
    run(&mut m, 4, 200, &[r]).unwrap();
    assert_eq!(
        m.actions.len(),
        2,
        "late report cannot publish after SDK done"
    );
}
#[test]
fn bounded_common_errors_and_unknown_effect_are_preserved_without_paraphrase() {
    for code in [
        "unsupported_version",
        "unauthenticated",
        "not_found",
        "conflict",
        "deadline_exceeded",
    ] {
        let mut m = setup();
        run(&mut m, 1, 100, &[intent(1)]).unwrap();
        let mut r = report(&m.actions[0], "failed");
        let mut error = vec![
            (Value::Text("code".into()), Value::Text(code.into())),
            (
                Value::Text("message".into()),
                Value::Text("retained error".into()),
            ),
            (Value::Text("retryable".into()), Value::Bool(false)),
        ];
        if code == "deadline_exceeded" {
            error.push((
                Value::Text("details".into()),
                Value::Map(vec![(
                    Value::Text("effect".into()),
                    Value::Text("unknown".into()),
                )]),
            ));
        }
        let value = Value::Map(error);
        r.payload
            .insert("summary".into(), Value::Text(String::new()));
        r.payload.insert("error".into(), value.clone());
        run(&mut m, 2, 200, &[r]).unwrap();
        assert_eq!(m.actions.len(), 2);
        assert_eq!(
            serde_json::to_value(&m.actions[1].args["value"]).unwrap(),
            serde_json::to_value(&value).unwrap()
        );
    }
}

#[test]
fn recall_and_ask_route_do_stays_unavailable_bad_pin_refuses() {
    for (name, field) in [("ask", "question"), ("recall", "query"), ("do", "request")] {
        let mut m = setup();
        let mut e = intent(1);
        e.payload.insert("name".into(), Value::Text(name.into()));
        let mut args = vec![(Value::Text(field.into()), Value::Text("hello".into()))];
        if name == "do" {
            args.push((Value::Text("app".into()), Value::Text("mail".into())));
        }
        e.payload.insert("arguments".into(), Value::Map(args));
        run(&mut m, 1, 100, &[e]).unwrap();
        assert_eq!(
            m.actions[0].capability,
            if name == "do" {
                "speech.work_result"
            } else {
                "intent.request"
            }
        );
    }
    let mut m = setup();
    m.files
        .insert("/code/face/work.json".into(), b"{}".to_vec());
    assert!(run(&mut m, 1, 100, &[intent(1)]).is_err());
    assert!(m.actions.is_empty());
}

#[test]
fn browser_authenticated_inbox_request_failure_is_single_redacted_and_lifecycle_fenced() {
    let mut admitted = browser_setup();
    run(
        &mut admitted,
        1,
        100,
        &[browser_intent("browser", "open https://example.com/")],
    )
    .unwrap();
    let request = admitted.actions[0].clone();
    let own = request.coglet.clone();
    let receipt = serde_json::json!({"source":format!("surface:{}","a".repeat(64)),"kind":"action.outcome","seq":1,"logical_time":150,"correlation_id":request.correlation_id,"payload":{"id":request.id,"correlation_id":request.correlation_id,"status":"failed","error":{"code":"unavailable","message":"PRIVATE_RECEIPT_CANARY","retryable":true}}});
    let wake_event = Event {
        source: own.clone(),
        kind: "runtime.inbox".into(),
        seq: 1,
        logical_time: 150,
        correlation_id: request.correlation_id.clone(),
        payload: BTreeMap::from([
            ("index".into(), Value::Integer(0.into())),
            ("id".into(), Value::Text("f".repeat(32))),
        ]),
    };
    for control in [
        "valid",
        "wrong-source",
        "wrong-correlation",
        "no-wake",
        "next-turn",
    ] {
        let mut m = admitted.clone();
        let mut r = receipt.clone();
        if control == "wrong-source" {
            r["source"] = serde_json::json!(format!("surface:{}", "9".repeat(64)));
        }
        if control == "wrong-correlation" {
            r["correlation_id"] = serde_json::json!("f".repeat(32));
        }
        let row = serde_json::json!({"id":"f".repeat(32),"index":0,"sender":r["source"],"event":r});
        let mut bytes = serde_json::to_vec(&row).unwrap();
        bytes.push(b'\n');
        m.files.insert(coglet_face::INBOX_PATH.into(), bytes);
        let mut events = if control == "no-wake" {
            vec![]
        } else {
            vec![wake_event.clone()]
        };
        if control == "next-turn" {
            events.push(Event {
                source: format!("surface:{}", "b".repeat(64)),
                kind: "speech.start".into(),
                seq: 2,
                logical_time: 200,
                correlation_id: "e".repeat(32),
                payload: BTreeMap::from([
                    ("utterance".into(), Value::Text("e".repeat(32))),
                    ("position_ms".into(), Value::Integer(0.into())),
                ]),
            });
        }
        run(&mut m, 2, 200, &events).unwrap();
        let results: Vec<_> = m
            .actions
            .iter()
            .filter(|a| a.capability == "speech.work_result")
            .collect();
        assert_eq!(results.len(), usize::from(control == "valid"), "{control}");
        if control == "valid" {
            assert_eq!(results[0].args["status"].as_text(), Some("failed"));
            assert!(!format!("{:?}", results).contains("PRIVATE_RECEIPT_CANARY"));
            run(&mut m, 3, 250, std::slice::from_ref(&wake_event)).unwrap();
            assert_eq!(
                m.actions
                    .iter()
                    .filter(|a| a.capability == "speech.work_result")
                    .count(),
                1
            );
            assert!(
                !String::from_utf8_lossy(&m.files[STATE_PATH]).contains("PRIVATE_RECEIPT_CANARY")
            );
        }
    }
}

fn browser_setup() -> Memory {
    use coglet_types::browser_work::*;
    let mut m = setup();
    let mut c: serde_json::Value =
        serde_json::from_slice(&m.files["/code/face/work.json"]).unwrap();
    c["catalog_sha256"] = serde_json::json!(INTENT_PIN);
    c["browser"] = serde_json::json!({"role":ROLE,"browser_executor":format!("coglet:{}","9".repeat(64)),
        "wasm_sha256":"8".repeat(64),"browser_adapter":format!("surface:{}","7".repeat(64)),
        "intent_catalog_sha256":INTENT_PIN,"browser_catalog_sha256":BROWSER_PIN,"generation":1});
    m.files.insert(
        "/code/face/work.json".into(),
        serde_json::to_vec(&c).unwrap(),
    );
    m
}
fn browser_intent(app: &str, request: &str) -> Event {
    let mut e = intent(1);
    e.payload.insert("name".into(), Value::Text("do".into()));
    e.payload.insert(
        "arguments".into(),
        Value::Map(vec![
            (Value::Text("app".into()), Value::Text(app.into())),
            (Value::Text("request".into()), Value::Text(request.into())),
        ]),
    );
    e
}
#[test]
fn browser_exact_binding_fixed_result_and_no_payload_in_state() {
    let mut m = browser_setup();
    run(
        &mut m,
        1,
        100,
        &[browser_intent("browser", "open https://example.com/")],
    )
    .unwrap();
    let a = m.actions[0].clone();
    assert_eq!(a.capability, "intent.request");
    assert_eq!(
        a.args["executor"].as_text(),
        Some(format!("coglet:{}", "9".repeat(64)).as_str())
    );
    assert_eq!(a.args["app"].as_text(), Some("browser"));
    assert!(
        !String::from_utf8(m.files[STATE_PATH].clone())
            .unwrap()
            .contains("example.com")
    );
    let mut r = report(&a, "succeeded");
    r.payload.remove("app");
    r.payload
        .insert("summary".into(), Value::Text("private page title".into()));
    run(&mut m, 2, 200, &[r.clone()]).unwrap();
    assert_eq!(m.actions.len(), 1);
    r.payload.insert(
        "summary".into(),
        Value::Text(coglet_types::browser_work::SUMMARY.into()),
    );
    run(&mut m, 3, 300, &[r.clone(), r]).unwrap();
    assert_eq!(m.actions.len(), 2);
    assert_eq!(m.actions[1].capability, "speech.work_result");
}
#[test]
fn browser_missing_binding_old_pin_and_nonexact_vocabulary_fail_closed() {
    for (app, request) in [
        ("Browser", "open https://example.com/"),
        ("browser ", "open https://example.com/"),
        ("mail", "open https://example.com/"),
        ("browser", " open https://example.com/"),
        ("browser", "open https://example.com/?secret=x"),
    ] {
        let mut m = browser_setup();
        run(&mut m, 1, 100, &[browser_intent(app, request)]).unwrap();
        assert_eq!(m.actions.len(), 1);
        assert_eq!(
            m.actions[0].args["value"],
            coglet_face::tools::error_value("invalid_argument")
        );
    }
    for old in [true, false] {
        let mut m = if old { setup() } else { browser_setup() };
        if !old {
            let mut c: serde_json::Value =
                serde_json::from_slice(&m.files["/code/face/work.json"]).unwrap();
            c.as_object_mut().unwrap().remove("browser");
            m.files.insert(
                "/code/face/work.json".into(),
                serde_json::to_vec(&c).unwrap(),
            );
        }
        run(
            &mut m,
            1,
            100,
            &[browser_intent("browser", "open https://example.com/")],
        )
        .unwrap();
        assert_eq!(
            m.actions[0].args["value"],
            coglet_face::tools::error_value("unavailable")
        );
    }
}
#[test]
fn browser_binding_replacement_cancels_original_tuple_and_fences_late_report() {
    let mut m = browser_setup();
    run(
        &mut m,
        1,
        100,
        &[browser_intent("browser", "open https://example.com/")],
    )
    .unwrap();
    let a = m.actions[0].clone();
    let mut r = report(&a, "succeeded");
    r.payload.remove("app");
    r.payload.insert(
        "summary".into(),
        Value::Text(coglet_types::browser_work::SUMMARY.into()),
    );
    let mut c: serde_json::Value =
        serde_json::from_slice(&m.files["/code/face/work.json"]).unwrap();
    c["browser"]["generation"] = serde_json::json!(2);
    c["browser"]["browser_executor"] = serde_json::json!(format!("coglet:{}", "6".repeat(64)));
    m.files.insert(
        "/code/face/work.json".into(),
        serde_json::to_vec(&c).unwrap(),
    );
    run(&mut m, 2, 200, &[r]).unwrap();
    assert_eq!(m.actions.len(), 2);
    assert_eq!(m.actions[1].capability, "intent.cancel");
    assert_eq!(m.actions[1].args["executor"], a.args["executor"]);
}
#[test]
fn browser_unpublished_success_has_one_fixed_failure_only_on_original_runtime_refusal() {
    let mut m = browser_setup();
    run(
        &mut m,
        1,
        100,
        &[browser_intent("browser", "open https://example.com/")],
    )
    .unwrap();
    let request = m.actions[0].clone();
    let mut r = report(&request, "succeeded");
    r.payload.remove("app");
    r.payload.insert(
        "summary".into(),
        Value::Text(coglet_types::browser_work::SUMMARY.into()),
    );
    run(&mut m, 2, 200, &[r.clone()]).unwrap();
    let result = m.actions[1].clone();
    let rejected = Event {
        source: result.coglet.clone(),
        kind: "runtime.action_rejected".into(),
        seq: 1,
        logical_time: 300,
        correlation_id: result.correlation_id.clone(),
        payload: BTreeMap::from([
            ("id".into(), Value::Text(result.id.clone())),
            (
                "correlation_id".into(),
                Value::Text(result.correlation_id.clone()),
            ),
            ("accepted".into(), Value::Bool(false)),
            (
                "error".into(),
                coglet_face::tools::error_value("permission_denied"),
            ),
        ]),
    };
    for mutation in ["source", "id", "correlation", "error"] {
        let mut wrong = rejected.clone();
        match mutation {
            "source" => wrong.source = "surface:wrong".into(),
            "id" => {
                wrong
                    .payload
                    .insert("id".into(), Value::Text(request.id.clone()));
            }
            "correlation" => wrong.correlation_id = "0".repeat(32),
            _ => {
                wrong
                    .payload
                    .insert("error".into(), coglet_face::tools::error_value("internal"));
            }
        }
        let mut trial = m.clone();
        run(&mut trial, 3, 300, &[wrong]).unwrap();
        assert_eq!(trial.actions.len(), 2);
    }
    run(&mut m, 4, 400, &[rejected.clone(), rejected, r]).unwrap();
    assert_eq!(m.actions.len(), 3);
    assert_eq!(m.actions[2].args["status"].as_text(), Some("failed"));
    assert_eq!(
        m.actions[2].args["value"],
        coglet_face::tools::error_value("permission_denied")
    );
    assert_eq!(m.actions[2].args["call"], request.args["call"]);
    run(&mut m, 5, 2000, &[]).unwrap();
    assert_eq!(
        m.actions.len(),
        3,
        "no deadline-generated second terminal result"
    );
}

const LATE: u64 = 31_000_000;
fn from_surface(who: char, kind: &str, seq: u64, fields: &[(&str, Value)]) -> Event {
    Event {
        source: format!("surface:{}", who.to_string().repeat(64)),
        kind: kind.into(),
        seq,
        logical_time: 100,
        correlation_id: "d".repeat(32),
        payload: fields
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect(),
    }
}
fn ask(call: u64) -> Event {
    let mut e = intent(call);
    e.payload.insert("name".into(), Value::Text("ask".into()));
    let question = Value::Text("private question".into());
    e.payload.insert(
        "arguments".into(),
        Value::Map(vec![(Value::Text("question".into()), question)]),
    );
    e
}
fn admitted(a: &Action) -> Event {
    let fields = [
        ("id", Value::Text(a.id.clone())),
        ("status", Value::Text("succeeded".into())),
    ];
    let mut e = from_surface('a', "action.outcome", 1, &fields);
    e.correlation_id = a.correlation_id.clone();
    e
}
fn start(seq: u64, utterance: char) -> Event {
    let id = Value::Text(utterance.to_string().repeat(32));
    from_surface('b', "speech.start", seq, &[("utterance", id)])
}
fn opted_in() -> Memory {
    let mut m = setup();
    let path = "/code/face/work.json";
    let mut c: serde_json::Value = serde_json::from_slice(&m.files[path]).unwrap();
    c["detached_timeout_us"] = serde_json::json!(600_000_000);
    m.files.insert(path.into(), serde_json::to_vec(&c).unwrap());
    m
}
/// Opted-in Face with an admitted realtime session: the session ID.
fn live() -> (Memory, Value) {
    let mut m = opted_in();
    m.files.insert(
        "/code/face/realtime.json".into(),
        br#"{"route":"openai_realtime"}"#.to_vec(),
    );
    run(&mut m, 1, 100, &[start(1, 'e')]).unwrap();
    let open = m.actions.pop().unwrap();
    assert_eq!(open.capability, "speech.session_open");
    let mut outcome = admitted(&open);
    outcome.source = format!("surface:{}", "b".repeat(64));
    run(&mut m, 2, 100, &[outcome]).unwrap();
    assert!(m.actions.is_empty());
    (m, open.args["session"].clone())
}
fn of<'a>(m: &'a Memory, capability: &str) -> Vec<&'a Action> {
    m.actions
        .iter()
        .filter(|a| a.capability == capability)
        .collect()
}
/// One ask, admitted by the router: its `intent.request`.
fn detached() -> (Memory, Value, Action) {
    let (mut m, session) = live();
    run(&mut m, 3, 100, &[ask(2)]).unwrap();
    let request = m.actions[0].clone();
    run(&mut m, 4, 200, &[admitted(&request)]).unwrap();
    (m, session, request)
}

#[test]
fn detached_one_receipt_only_after_admission_then_one_late_injection() {
    let (mut m, session) = live();
    run(&mut m, 3, 100, &[ask(2)]).unwrap();
    let request = m.actions[0].clone();
    run(&mut m, 4, 150, &[report(&request, "working")]).unwrap();
    let mut spoofed = admitted(&request);
    spoofed.source = format!("surface:{}", "9".repeat(64));
    let mut stale = admitted(&request);
    stale.correlation_id = "0".repeat(32);
    run(&mut m, 5, 160, &[spoofed, stale]).unwrap();
    assert!(of(&m, "speech.work_result").is_empty());

    let outcome = admitted(&request);
    run(&mut m, 6, 200, &[outcome.clone(), outcome.clone()]).unwrap();
    let results = of(&m, "speech.work_result");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].args["status"].as_text(), Some("succeeded"));
    assert_eq!(
        results[0].args["value"],
        Value::Map(vec![
            (
                Value::Text("request".into()),
                Value::Text(request.id.clone())
            ),
            (Value::Text("accepted".into()), Value::Bool(true)),
        ])
    );

    let call = Value::Text(format!("{:032x}", 2));
    let done = from_surface(
        'b',
        "speech.work_done",
        3,
        &[
            ("call", call),
            ("turn", Value::Text("c".repeat(32))),
            ("epoch", Value::Integer(3.into())),
        ],
    );
    let barge = from_surface('b', "speech.barge_in", 4, &[]);
    run(&mut m, 7, 300, &[done, barge, start(5, 'f')]).unwrap();
    let mut next = intent(6);
    next.payload
        .insert("epoch".into(), Value::Integer(4.into()));
    run(&mut m, 8, LATE, &[next, outcome]).unwrap();
    assert!(of(&m, "intent.cancel").is_empty());

    let late = report(&request, "succeeded");
    run(&mut m, 9, LATE, &[late.clone(), late.clone()]).unwrap();
    run(&mut m, 10, LATE, &[late]).unwrap();
    let notes = of(&m, "interaction.inject_context");
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].args["session"], session);
    assert_eq!(
        notes[0].args["summary"].as_text(),
        Some("A background request finished: saved")
    );
    assert_eq!(notes[0].correlation_id, request.correlation_id);
    assert_eq!(of(&m, "speech.work_result").len(), 1);
    let state = String::from_utf8_lossy(&m.files[STATE_PATH]);
    assert!(!state.contains("private question") && !state.contains("saved"));
}

#[test]
fn detached_refuses_stale_or_spoofed_reports() {
    let (mut m, _, request) = detached();
    let good = report(&request, "succeeded");
    let mut bad = Vec::new();
    for key in [
        "owner", "executor", "request", "turn", "call", "deadline", "epoch", "extra",
    ] {
        let mut e = good.clone();
        e.payload.insert(key.into(), Value::Text("wrong".into()));
        bad.push(e);
    }
    for source in [
        format!("surface:{}", "b".repeat(64)),
        format!("hub:{}", "a".repeat(64)),
    ] {
        let mut e = good.clone();
        e.source = source;
        bad.push(e);
    }
    let mut e = good.clone();
    e.correlation_id = "f".repeat(32);
    bad.push(e);
    run(&mut m, 5, LATE, &bad).unwrap();
    assert!(of(&m, "interaction.inject_context").is_empty());
    run(&mut m, 6, LATE, &[good]).unwrap();
    assert_eq!(of(&m, "interaction.inject_context").len(), 1);
}

#[test]
fn detached_cancellation_and_replacement_use_the_original_binding() {
    for replaced in [false, true] {
        let (mut m, _, request) = detached();
        let cancel = |who| {
            let id = Value::Text(request.id.clone());
            from_surface(who, "face.work_cancel", 9, &[("request", id)])
        };
        run(&mut m, 5, LATE, &[cancel('9')]).unwrap();
        assert!(of(&m, "intent.cancel").is_empty());
        if replaced {
            let path = "/code/face/work.json";
            let mut c: serde_json::Value = serde_json::from_slice(&m.files[path]).unwrap();
            c.as_object_mut().unwrap().remove("detached_timeout_us");
            m.files.insert(path.into(), serde_json::to_vec(&c).unwrap());
            run(&mut m, 6, LATE, &[]).unwrap();
        } else {
            run(&mut m, 6, LATE, &[cancel('b'), cancel('b')]).unwrap();
        }
        let cancels = of(&m, "intent.cancel");
        assert_eq!(cancels.len(), 1);
        let mut original = request.args.clone();
        original.remove("kind");
        original.remove("text");
        assert_eq!(cancels[0].args, original);
        run(&mut m, 7, LATE, &[report(&request, "succeeded")]).unwrap();
        assert!(of(&m, "interaction.inject_context").is_empty());
        assert_eq!(of(&m, "speech.work_result").len(), 1);
        let state: serde_json::Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
        assert!(state["work"].get("detached").is_none());
    }
}

#[test]
fn detached_lifetime_is_bounded_and_outcome_unknown() {
    let (mut m, _, request) = detached();
    run(&mut m, 5, 600_000_199, &[]).unwrap();
    assert!(of(&m, "intent.cancel").is_empty());
    let late = report(&request, "succeeded");
    run(&mut m, 6, 600_000_200, &[late]).unwrap();
    assert_eq!(of(&m, "intent.cancel").len(), 1);
    let notes = of(&m, "interaction.inject_context");
    assert_eq!(notes.len(), 1);
    assert_eq!(
        notes[0].args["summary"].as_text(),
        Some("A background request timed out. Its outcome is unknown.")
    );
}

#[test]
fn detached_capacity_is_four_and_the_fifth_stays_synchronous() {
    let (mut m, _) = live();
    for i in 0..5 {
        let before = m.actions.len();
        run(&mut m, 3 + 2 * i, 100, &[ask(2 + i)]).unwrap();
        let request = m.actions[before].clone();
        run(&mut m, 4 + 2 * i, 200, &[admitted(&request)]).unwrap();
    }
    assert_eq!(of(&m, "speech.work_result").len(), 4);
    let fifth = of(&m, "intent.request")[4].clone();
    run(&mut m, 20, 200, &[report(&fifth, "succeeded")]).unwrap();
    assert_eq!(of(&m, "speech.work_result").len(), 5);
    assert!(of(&m, "interaction.inject_context").is_empty());
}

#[test]
fn detached_closed_session_drops_the_report() {
    for same_wake in [false, true] {
        let (mut m, session, request) = detached();
        let closed = from_surface(
            'b',
            "interaction.session_closed",
            8,
            &[("session", session)],
        );
        let late = report(&request, "succeeded");
        if same_wake {
            run(&mut m, 5, LATE, &[late.clone(), closed]).unwrap();
        } else {
            run(&mut m, 5, LATE, &[closed]).unwrap();
            run(&mut m, 6, LATE, std::slice::from_ref(&late)).unwrap();
        }
        run(&mut m, 7, LATE, &[late]).unwrap();
        assert!(of(&m, "interaction.inject_context").is_empty());
        assert_eq!(of(&m, "speech.work_result").len(), 1);
        let state: serde_json::Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
        assert!(state["work"].get("detached").is_none());
    }
}

#[test]
fn detached_route_changing_start_drops_report_in_both_event_orders() {
    for report_first in [false, true] {
        let (mut m, old_session, request) = detached();
        let mut change = start(3, 'f');
        change
            .payload
            .insert("route".into(), Value::Text("gemini_live".into()));
        let late = report(&request, "succeeded");
        let events = if report_first {
            vec![late.clone(), change]
        } else {
            vec![change, late.clone()]
        };
        run(&mut m, 5, LATE, &events).unwrap();
        assert!(of(&m, "interaction.inject_context").is_empty());
        assert_eq!(of(&m, "speech.work_result").len(), 1);
        let opens = of(&m, "speech.session_open");
        assert_eq!(opens.len(), 1);
        let replacement = opens[0].clone();
        assert_ne!(replacement.args["session"], old_session);
        assert_eq!(replacement.args["route"].as_text(), Some("gemini_live"));
        let state: serde_json::Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
        assert!(state["work"].get("detached").is_none());
        let state = String::from_utf8_lossy(&m.files[STATE_PATH]);
        assert!(!state.contains("saved") && !state.contains("private question"));

        // Dropped text is not retained for replay after replacement admission.
        let mut outcome = admitted(&replacement);
        outcome.source = format!("surface:{}", "b".repeat(64));
        run(&mut m, 6, LATE, &[outcome, late]).unwrap();
        assert!(of(&m, "interaction.inject_context").is_empty());
        assert_eq!(of(&m, "speech.work_result").len(), 1);
    }
}

#[test]
fn detached_only_effective_route_changes_fence_injection() {
    for case in [
        "same_route",
        "stale",
        "same_utterance",
        "other_source",
        "switch_back",
    ] {
        let (mut m, session, request) = detached();
        let mut change = start(3, 'f');
        change
            .payload
            .insert("route".into(), Value::Text("gemini_live".into()));
        match case {
            "same_route" => {
                change.payload.remove("route"); // configured default
            }
            "stale" => change.seq = 1,
            "same_utterance" => {
                change
                    .payload
                    .insert("utterance".into(), Value::Text("e".repeat(32)));
            }
            "other_source" => change.source = format!("surface:{}", "9".repeat(64)),
            _ => {}
        }
        let mut events = vec![report(&request, "succeeded"), change];
        if case == "switch_back" {
            // Two fresh starts cannot resurrect the superseded admitted session.
            events.push(start(4, 'a'));
        }
        run(&mut m, 5, LATE, &events).unwrap();
        let notes = of(&m, "interaction.inject_context");
        if case == "switch_back" {
            assert!(notes.is_empty());
        } else {
            assert_eq!(notes.len(), 1, "{case}");
            assert_eq!(notes[0].args["session"], session, "{case}");
        }
    }
}

#[test]
fn without_opt_in_session_or_ask_work_stays_synchronous() {
    let not_opted = {
        let (mut m, _) = live();
        let path = "/code/face/work.json";
        m.files.insert(path.into(), setup().files[path].clone());
        m
    };
    for (mut m, event) in [
        (not_opted, ask(2)),
        (opted_in(), ask(2)),
        (live().0, intent(2)),
    ] {
        run(&mut m, 3, 100, &[event]).unwrap();
        let request = of(&m, "intent.request")[0].clone();
        run(&mut m, 4, 200, &[admitted(&request)]).unwrap();
        assert!(of(&m, "speech.work_result").is_empty());
        run(&mut m, 5, 1100, &[]).unwrap();
        assert_eq!(of(&m, "intent.cancel").len(), 1);
        assert_eq!(
            of(&m, "speech.work_result")[0].args["status"].as_text(),
            Some("failed")
        );
    }
}

#[test]
fn detached_timeout_configuration_is_bounded() {
    for timeout in [0u64, 600_000_001] {
        let mut m = opted_in();
        let path = "/code/face/work.json";
        let mut c: serde_json::Value = serde_json::from_slice(&m.files[path]).unwrap();
        c["detached_timeout_us"] = serde_json::json!(timeout);
        m.files.insert(path.into(), serde_json::to_vec(&c).unwrap());
        assert!(run(&mut m, 1, 100, &[ask(1)]).is_err());
        assert!(m.actions.is_empty());
    }
}
