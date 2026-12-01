use ciborium::Value;
use coglet_face::{STATE_PATH, tools, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use std::collections::BTreeMap;

#[derive(Default, Clone)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(op, Operation::Emit);
        self.actions.push(
            coglet_types::decode("action", bytes)
                .unwrap()
                .deserialized()
                .unwrap(),
        );
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}
fn run(host: &mut Memory, step: u64, events: &[Event]) -> Result<(), HostError> {
    let mut overlay = host.clone();
    wake(&mut Context::new(&mut overlay, step, 100, 42), events)?;
    *host = overlay;
    Ok(())
}
fn map(entries: &[(&str, &str)]) -> Value {
    Value::Map(
        entries
            .iter()
            .map(|(k, v)| (Value::Text((*k).into()), Value::Text((*v).into())))
            .collect(),
    )
}
fn tool_call(seq: u64, call: u32, name: &str, args: Value) -> Event {
    Event {
        source: format!("surface:{}", "b".repeat(64)),
        kind: "speech.tool_call".into(),
        seq,
        logical_time: 100,
        payload: BTreeMap::from([
            ("session".into(), Value::Text("e".repeat(32))),
            ("call".into(), Value::Text(format!("{call:032x}"))),
            ("name".into(), Value::Text(name.into())),
            ("arguments".into(), args),
        ]),
        correlation_id: "d".repeat(32),
    }
}
fn report(call: u32, status: &str, summary: &str) -> Event {
    Event {
        source: format!("hub:{}", "a".repeat(64)),
        kind: "intent.report".into(),
        seq: 1,
        logical_time: 200,
        payload: BTreeMap::from([
            ("call".into(), Value::Text(format!("{call:032x}"))),
            ("status".into(), Value::Text(status.into())),
            ("summary".into(), Value::Text(summary.into())),
        ]),
        correlation_id: "f".repeat(32),
    }
}
fn work_event(kind: &str, seq: u64, call: u32, payload: Vec<(&str, Value)>) -> Event {
    let mut map: BTreeMap<String, Value> = BTreeMap::from([
        ("turn".into(), Value::Text("c".repeat(32))),
        ("call".into(), Value::Text(format!("{call:032x}"))),
        ("epoch".into(), Value::Integer(3.into())),
    ]);
    for (k, v) in payload {
        map.insert(k.into(), v);
    }
    Event {
        source: format!("surface:{}", "b".repeat(64)),
        kind: kind.into(),
        seq,
        logical_time: 100,
        payload: map,
        correlation_id: "d".repeat(32),
    }
}
fn work_intent(seq: u64, call: u32, name: &str, args: Value) -> Event {
    work_event(
        "speech.work_intent",
        seq,
        call,
        vec![("name", Value::Text(name.into())), ("arguments", args)],
    )
}
fn arg<'a>(a: &'a Action, k: &str) -> &'a Value {
    &a.args[k]
}

#[test]
fn stale_or_foreign_work_done_cannot_release_a_live_tuple() {
    let mut h = Memory::default();
    run(
        &mut h,
        1,
        &[work_intent(1, 7, "ask", map(&[("question", "status?")]))],
    )
    .unwrap();
    let mut stale = work_event("speech.work_done", 2, 7, vec![]);
    stale
        .payload
        .insert("epoch".into(), Value::Integer(2.into()));
    run(&mut h, 2, &[stale]).unwrap();
    let mut foreign = work_event("speech.work_done", 3, 7, vec![]);
    foreign.source = format!("surface:{}", "e".repeat(64));
    run(&mut h, 3, &[foreign]).unwrap();
    let mut forged = report(7, "succeeded", "not an authorized report");
    forged.source = format!("surface:{}", "b".repeat(64));
    run(&mut h, 4, &[forged]).unwrap();
    assert_eq!(h.actions.len(), 1);
    run(&mut h, 5, &[report(7, "succeeded", "verified answer")]).unwrap();
    assert_eq!(h.actions.len(), 2);
    assert_eq!(h.actions[1].capability, "speech.work_result");
    assert_eq!(h.actions[1].args["epoch"], Value::Integer(3.into()));
}

#[test]
fn provider_tool_calls_normalize_to_allowlisted_tools() {
    assert_eq!(
        tools::normalize(
            "do",
            &map(&[("app", "Calendar"), ("request", " add lunch ")])
        ),
        Some(tools::FaceTool::Do {
            app: "calendar".into(),
            request: "add lunch".into()
        })
    );
    assert!(tools::normalize("ask", &map(&[("question", "what's next?")])).is_some());
    assert!(tools::normalize("remember", &map(&[("note", "milk")])).is_some());
    // Unknown names, extra keys, empty/oversized fields and bad app names fail closed.
    assert!(tools::normalize("shell", &map(&[("cmd", "rm")])).is_none());
    assert!(tools::normalize("ask", &map(&[("question", "q"), ("x", "y")])).is_none());
    assert!(tools::normalize("remember", &map(&[("note", "  ")])).is_none());
    assert!(tools::normalize("do", &map(&[("app", "../etc"), ("request", "x")])).is_none());
    let big = "x".repeat(tools::MAX_ARG_BYTES + 1);
    assert!(tools::normalize("ask", &map(&[("question", &big)])).is_none());
    assert!(tools::normalize("ask", &Value::Text("q".into())).is_none());
}

#[test]
fn tool_call_gets_one_instant_started_ack_and_is_never_executed_twice() {
    let mut h = Memory::default();
    let args = map(&[("app", "mail"), ("request", "draft a reply")]);
    run(&mut h, 1, &[tool_call(1, 7, "do", args.clone())]).unwrap();
    assert_eq!(h.actions.len(), 2);
    let (intent, ack) = (&h.actions[0], &h.actions[1]);
    assert_eq!(intent.capability, "intent.request");
    assert_eq!(arg(intent, "kind"), &Value::Text("do".into()));
    assert_eq!(arg(intent, "app"), &Value::Text("mail".into()));
    assert_eq!(ack.capability, "speech.tool_result");
    assert_eq!(arg(ack, "ok"), &Value::Bool(true));
    assert_eq!(
        arg(ack, "value"),
        &tools::started_value(&tools::normalize("do", &args).unwrap())
    );

    // Duplicate provider delivery is not executed again.
    run(&mut h, 2, &[tool_call(2, 7, "do", args)]).unwrap();
    assert_eq!(h.actions.len(), 2);

    // The provider already has its one result: the report frees the slot and
    // emits nothing (a second tool_result would violate the speech profile).
    run(&mut h, 3, &[report(7, "succeeded", "drafted")]).unwrap();
    assert_eq!(h.actions.len(), 2);
    let state = String::from_utf8(h.files[STATE_PATH].clone()).unwrap();
    assert!(!state.contains("pending"), "{state}");
}

#[test]
fn work_intent_report_becomes_exactly_one_work_result() {
    let mut h = Memory::default();
    let args = map(&[("app", "mail"), ("request", "draft a reply")]);
    run(&mut h, 1, &[work_intent(1, 7, "do", args.clone())]).unwrap();
    assert_eq!(h.actions.len(), 1);
    assert_eq!(h.actions[0].capability, "intent.request");
    assert_eq!(
        arg(&h.actions[0], "call"),
        &Value::Text(format!("{:032x}", 7))
    );

    // Identical repeat: no second dispatch.
    run(&mut h, 2, &[work_intent(2, 7, "do", args)]).unwrap();
    assert_eq!(h.actions.len(), 1);

    // Unknown report and bogus status are dropped.
    run(
        &mut h,
        3,
        &[report(99, "succeeded", "x"), report(7, "maybe", "x")],
    )
    .unwrap();
    assert_eq!(h.actions.len(), 1);

    // Failure is reported as failure with the report's own summary.
    run(&mut h, 4, &[report(7, "failed", "mail app offline")]).unwrap();
    assert_eq!(h.actions.len(), 2);
    let result = &h.actions[1];
    assert_eq!(result.capability, "speech.work_result");
    assert_eq!(arg(result, "turn"), &Value::Text("c".repeat(32)));
    assert_eq!(arg(result, "epoch"), &Value::Integer(3.into()));
    assert_eq!(arg(result, "status"), &Value::Text("failed".into()));
    let (_, expected) = tools::report_value("failed", Some("mail app offline"));
    assert_eq!(arg(result, "value"), &expected);
    let Value::Map(error) = arg(result, "value") else {
        panic!("error map")
    };
    let keys: Vec<_> = error.iter().filter_map(|(k, _)| k.as_text()).collect();
    assert_eq!(keys, ["code", "message", "retryable"]);

    // A late duplicate report is not injected again.
    run(&mut h, 5, &[report(7, "succeeded", "late")]).unwrap();
    assert_eq!(h.actions.len(), 2);
    let state = String::from_utf8(h.files[STATE_PATH].clone()).unwrap();
    assert!(!state.contains("pending"), "{state}");
}

#[test]
fn succeeded_report_carries_only_its_summary_and_cancel_frees_the_slot() {
    let mut h = Memory::default();
    run(
        &mut h,
        1,
        &[
            work_intent(1, 1, "remember", map(&[("note", "milk")])),
            work_intent(2, 2, "ask", map(&[("question", "what's next?")])),
        ],
    )
    .unwrap();
    assert_eq!(h.actions.len(), 2);
    run(&mut h, 2, &[report(1, "succeeded", "saved")]).unwrap();
    let result = h.actions.last().unwrap();
    assert_eq!(arg(result, "status"), &Value::Text("succeeded".into()));
    assert_eq!(
        arg(result, "value"),
        &Value::Map(vec![
            (
                Value::Text("status".into()),
                Value::Text("succeeded".into())
            ),
            (Value::Text("summary".into()), Value::Text("saved".into())),
        ])
    );
    // Barge-in fenced call 2: the adapter's work_done(cancelled) frees it and
    // a late report produces no result.
    let cancelled = work_event(
        "speech.work_done",
        3,
        2,
        vec![
            ("status", Value::Text("cancelled".into())),
            ("value", tools::error_value("cancelled")),
        ],
    );
    run(&mut h, 3, &[cancelled]).unwrap();
    run(&mut h, 4, &[report(2, "succeeded", "too late")]).unwrap();
    assert_eq!(h.actions.len(), 3);
    // Malformed work is refused with a typed failure, never routed.
    run(
        &mut h,
        5,
        &[work_intent(5, 5, "shell", map(&[("cmd", "rm")]))],
    )
    .unwrap();
    let refused = h.actions.last().unwrap();
    assert_eq!(refused.capability, "speech.work_result");
    assert_eq!(arg(refused, "status"), &Value::Text("failed".into()));
    assert_eq!(
        arg(refused, "value"),
        &tools::error_value("invalid_argument")
    );
}

#[test]
fn malformed_and_over_cap_calls_are_refused_not_routed() {
    let mut h = Memory::default();
    run(&mut h, 1, &[tool_call(1, 1, "launch_missiles", map(&[]))]).unwrap();
    assert_eq!(h.actions.len(), 1);
    assert_eq!(h.actions[0].capability, "speech.tool_result");
    assert_eq!(arg(&h.actions[0], "ok"), &Value::Bool(false));
    let calls: Vec<_> = (10..10 + tools::MAX_PENDING as u32 + 1)
        .map(|n| tool_call(u64::from(n), n, "remember", map(&[("note", "n")])))
        .collect();
    run(&mut h, 2, &calls).unwrap();
    let routed = h
        .actions
        .iter()
        .filter(|a| a.capability == "intent.request")
        .count();
    assert_eq!(routed, tools::MAX_PENDING);
    let last = h.actions.last().unwrap();
    assert_eq!(
        arg(last, "value"),
        &tools::error_value("resource_exhausted")
    );
}
