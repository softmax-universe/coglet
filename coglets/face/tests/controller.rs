use ciborium::Value;
use coglet_face::{MAX_SOURCES, MAX_STATE_BYTES, STATE_PATH, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use std::collections::{BTreeMap, BTreeSet};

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
fn event(kind: &str, seq: u64, utterance: u32, rev: u64, text: &str) -> Event {
    Event {
        source: format!("surface:{}", "b".repeat(64)),
        kind: kind.into(),
        seq,
        logical_time: 100,
        payload: BTreeMap::from([
            ("utterance".into(), Value::Text(format!("{utterance:032x}"))),
            ("revision".into(), Value::Integer(rev.into())),
            ("text".into(), Value::Text(text.into())),
            ("position_ms".into(), Value::Integer(0.into())),
        ]),
        correlation_id: "d".repeat(32),
    }
}
fn run(host: &mut Memory, step: u64, events: &[Event]) -> Result<(), HostError> {
    // Simulate the runtime overlay's atomic publish of all effects and writes.
    let mut overlay = host.clone();
    wake(&mut Context::new(&mut overlay, step, 100, 42), events)?;
    *host = overlay;
    Ok(())
}
fn turn(n: u32, seq: u64, text: &str) -> Vec<Event> {
    vec![
        event("speech.start", seq, n, 0, ""),
        event("speech.end", seq + 1, n, 1, text),
    ]
}
#[test]
fn admitted_cloud_session_does_not_echo_provider_transcript_and_failed_open_keeps_local() {
    for succeeds in [true, false] {
        let mut h = Memory::default();
        h.files.insert(
            "/code/face/realtime.json".into(),
            br#"{"route":"openai_realtime"}"#.to_vec(),
        );
        run(&mut h, 1, &[event("speech.start", 1, 1, 0, "")]).unwrap();
        assert_eq!(h.actions.len(), 1);
        assert_eq!(h.actions[0].capability, "speech.session_open");
        assert_eq!(
            h.actions[0].args["route"].as_text(),
            Some("openai_realtime")
        );
        let mut outcome = event("action.outcome", 2, 1, 0, "");
        outcome.payload = BTreeMap::from([
            ("id".into(), Value::Text(h.actions[0].id.clone())),
            (
                "status".into(),
                Value::Text(if succeeds { "succeeded" } else { "failed" }.into()),
            ),
        ]);
        run(&mut h, 2, &[outcome]).unwrap();
        run(&mut h, 3, &[event("speech.end", 3, 1, 1, "actual input")]).unwrap();
        let echo = h
            .actions
            .iter()
            .filter(|a| a.capability == "speech.speak_chunk")
            .count();
        assert_eq!(echo, usize::from(!succeeds));
    }
}

fn start_with_route(seq: u64, n: u32, route: Option<Value>) -> Event {
    let mut e = event("speech.start", seq, n, 0, "");
    if let Some(route) = route {
        e.payload.insert("route".into(), route);
    }
    e
}

#[test]
fn user_selected_cloud_route_is_admitted_without_reinitializing_wal() {
    // One host (one WAL) whose installed realtime.json says openai_realtime.
    let mut h = Memory::default();
    h.files.insert(
        "/code/face/realtime.json".into(),
        br#"{"route":"openai_realtime"}"#.to_vec(),
    );
    let routes = |h: &Memory| -> Vec<String> {
        h.actions
            .iter()
            .filter(|a| a.capability == "speech.session_open")
            .map(|a| a.args["route"].as_text().unwrap().to_string())
            .collect()
    };
    // No route (old WAL / replay fixture): realtime.json default.
    run(&mut h, 1, &[start_with_route(1, 1, None)]).unwrap();
    // User switches to Gemini Live, then back, with the same host state.
    let gemini = Value::Text("gemini_live".into());
    run(&mut h, 2, &[start_with_route(2, 2, Some(gemini))]).unwrap();
    let openai = Value::Text("openai_realtime".into());
    run(&mut h, 3, &[start_with_route(3, 3, Some(openai))]).unwrap();
    assert_eq!(
        routes(&h),
        ["openai_realtime", "gemini_live", "openai_realtime"]
    );
    // A host whose default is gemini_live admits an explicit openai_realtime too.
    let mut g = Memory::default();
    g.files.insert(
        "/code/face/realtime.json".into(),
        br#"{"route":"gemini_live"}"#.to_vec(),
    );
    run(&mut g, 1, &[start_with_route(1, 1, None)]).unwrap();
    let openai = Value::Text("openai_realtime".into());
    run(&mut g, 2, &[start_with_route(2, 2, Some(openai))]).unwrap();
    assert_eq!(routes(&g), ["gemini_live", "openai_realtime"]);
}

#[test]
fn invalid_requested_cloud_route_is_rejected_and_no_realtime_json_opens_nothing() {
    let mut h = Memory::default();
    h.files.insert(
        "/code/face/realtime.json".into(),
        br#"{"route":"openai_realtime"}"#.to_vec(),
    );
    for bad in [Value::Text("local".into()), Value::Integer(1.into())] {
        assert_eq!(
            run(&mut h, 1, &[start_with_route(1, 1, Some(bad))]),
            Err(HostError::InvalidArgument)
        );
        assert!(h.actions.is_empty());
    }
    // Without realtime.json cloud realtime stays disabled even if a route is requested.
    let mut none = Memory::default();
    let gemini = Value::Text("gemini_live".into());
    run(&mut none, 1, &[start_with_route(1, 1, Some(gemini))]).unwrap();
    assert!(none.actions.is_empty());
}

#[test]
fn source_sequence_zero_is_a_valid_first_capture() {
    let mut h = Memory::default();
    run(&mut h, 0, &turn(1, 0, "first")).unwrap();
    assert_eq!(h.actions.len(), 1);
    run(&mut h, 1, &turn(1, 0, "duplicate")).unwrap();
    assert_eq!(h.actions.len(), 1);
}
#[test]
fn partial_is_not_input_only_terminal_text_is_echoed() {
    let mut h = Memory::default();
    run(
        &mut h,
        1,
        &[
            event("speech.start", 1, 1, 0, ""),
            event("speech.partial", 2, 1, 1, "wrong"),
        ],
    )
    .unwrap();
    assert!(h.actions.is_empty());
    run(&mut h, 2, &[event("speech.end", 3, 1, 2, "Hello, 世界")]).unwrap();
    assert_eq!(h.actions.len(), 1);
    let a = &h.actions[0];
    assert_eq!(a.capability, "speech.speak_chunk");
    assert_eq!(a.args["text"].as_text(), Some("Hello, 世界"));
    assert_eq!(a.args["chunk"], Value::Integer(0.into()));
    assert_eq!(a.args["final"], Value::Bool(true));
    assert_eq!(a.correlation_id, "d".repeat(32));
    assert!(!String::from_utf8_lossy(&h.files[STATE_PATH]).contains("Hello"));
}
#[test]
fn duplicate_end_and_late_final_do_not_reopen_after_restart() {
    let mut h = Memory::default();
    run(&mut h, 1, &turn(1, 1, "once")).unwrap();
    run(
        &mut h,
        2,
        &[
            event("speech.end", 2, 1, 1, "once"),
            event("speech.end", 3, 1, 2, "changed"),
        ],
    )
    .unwrap();
    run(
        &mut h,
        3,
        &[
            event("speech.start", 4, 2, 0, ""),
            event("speech.end", 5, 1, 3, "late"),
        ],
    )
    .unwrap();
    assert_eq!(h.actions.len(), 1);
    run(&mut h, 4, &[event("speech.end", 6, 2, 1, "new")]).unwrap();
    assert_eq!(h.actions.len(), 2);
}
#[test]
fn empty_final_closes_and_stale_revision_does_not_finish() {
    let mut h = Memory::default();
    run(
        &mut h,
        1,
        &[
            event("speech.start", 1, 1, 0, ""),
            event("speech.partial", 2, 1, 2, "partial"),
            event("speech.end", 3, 1, 1, "stale"),
        ],
    )
    .unwrap();
    assert!(h.actions.is_empty());
    run(
        &mut h,
        2,
        &[
            event("speech.end", 4, 1, 3, "  "),
            event("speech.end", 5, 1, 4, "late"),
        ],
    )
    .unwrap();
    assert!(h.actions.is_empty());
}
#[test]
fn utf8_output_bound_preserves_scalars_and_original_prefix() {
    let mut h = Memory::default();
    let input = "界".repeat(2000);
    run(&mut h, 1, &turn(1, 1, &input)).unwrap();
    let output = h.actions[0].args["text"].as_text().unwrap();
    assert_eq!(output.len(), 4095);
    assert!(input.starts_with(output));
}
#[test]
fn interruption_never_replays_old_text_and_next_turn_uses_fresh_stream() {
    let mut h = Memory::default();
    run(&mut h, 1, &turn(1, 1, "interrupted")).unwrap();
    run(
        &mut h,
        2,
        &[
            event("speech.start", 3, 2, 0, ""),
            event("speech.barge_in", 4, 2, 0, ""),
            event("speech.end", 5, 1, 2, "interrupted"),
        ],
    )
    .unwrap();
    assert_eq!(h.actions.len(), 1);
    run(&mut h, 3, &[event("speech.end", 6, 2, 1, "replacement")]).unwrap();
    assert_eq!(h.actions.len(), 2);
    assert_eq!(h.actions[1].args["text"].as_text(), Some("replacement"));
    assert_ne!(h.actions[0].args["stream"], h.actions[1].args["stream"]);
}
#[test]
fn ids_are_deterministic_and_fresh_for_multiple_turns_and_steps() {
    let mut a = Memory::default();
    let mut b = Memory::default();
    let events = [turn(1, 1, "one"), turn(2, 3, "two")].concat();
    for h in [&mut a, &mut b] {
        run(h, 1, &events).unwrap();
        run(h, 2, &turn(3, 5, "three")).unwrap();
    }
    let ids = |h: &Memory| {
        h.actions
            .iter()
            .flat_map(|a| [a.id.clone(), a.args["stream"].as_text().unwrap().into()])
            .collect::<Vec<String>>()
    };
    assert_eq!(ids(&a), ids(&b));
    assert_eq!(ids(&a).into_iter().collect::<BTreeSet<_>>().len(), 6);
}
#[test]
fn bounded_state_fails_closed_without_evicting_source_fences() {
    let mut h = Memory::default();
    for n in 0..MAX_SOURCES {
        let mut e = event("speech.start", 1, 1, 0, "");
        e.source = format!("surface:{n:064x}");
        run(&mut h, n as u64, &[e]).unwrap();
    }
    assert!(h.files[STATE_PATH].len() <= MAX_STATE_BYTES);
    let previous = h.files.clone();
    let mut e = event("speech.start", 1, 1, 0, "");
    e.source = format!("surface:{:064x}", MAX_SOURCES);
    assert_eq!(run(&mut h, 100, &[e]), Err(HostError::ResourceExhausted));
    assert_eq!(previous, h.files);
}
#[test]
fn reset_context_cannot_reuse_effect_ids_and_many_turns_keep_bounded_state() {
    let mut h = Memory::default();
    run(&mut h, 1, &turn(1, 1, "first")).unwrap();
    assert_eq!(
        run(&mut h, 1, &turn(2, 3, "reset")),
        Err(HostError::Conflict)
    );
    assert_eq!(h.actions.len(), 1);
    for n in 2..=1000 {
        run(&mut h, n as u64, &turn(n, 2 * n as u64 - 1, "next")).unwrap();
        assert!(h.files[STATE_PATH].len() <= MAX_STATE_BYTES);
    }
    assert_eq!(h.actions.len(), 1000);
}

#[test]
fn shipped_manifest_validates_against_generated_abi_schema() {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../manifest.json")).unwrap();
    coglet_types::encode_typed("abi::manifest", &manifest).unwrap();
    assert_eq!(manifest["id"], coglet_face::ID);
    assert_eq!(manifest["budgets"]["memory_pages"], 256);
}

#[test]
fn malformed_or_oversized_state_fails_closed() {
    let mut h = Memory::default();
    h.files
        .insert(STATE_PATH.into(), vec![0; MAX_STATE_BYTES + 1]);
    assert_eq!(
        run(&mut h, 1, &turn(1, 1, "no")),
        Err(HostError::ResourceExhausted)
    );
    h.files.insert(STATE_PATH.into(), b"not json".to_vec());
    assert_eq!(
        run(&mut h, 1, &turn(1, 1, "no")),
        Err(HostError::InvalidArgument)
    );
    assert!(h.actions.is_empty());
}

#[test]
fn router_monologue_is_capped_until_a_fresh_human_final() {
    let mut h = Memory::default();
    let mut inbox = String::new();
    for n in 0..3 {
        inbox.push_str(&inbox_row(
            n,
            &router(),
            "face.say",
            serde_json::json!({"text":"update","keep":null}),
        ));
    }
    h.files
        .insert(coglet_face::INBOX_PATH.into(), inbox.clone().into_bytes());
    run(&mut h, 1, &[wake_inbox(2)]).unwrap();
    assert_eq!(h.actions.len(), 2);
    run(&mut h, 2, &[wake_inbox(2)]).unwrap();
    assert_eq!(h.actions.len(), 2);
    // A real accepted human final reopens the allowance; empty and duplicate
    // finals do not. The local echo is not an unsolicited assistant message.
    run(&mut h, 3, &turn(1, 1, "hello")).unwrap();
    inbox.push_str(&inbox_row(
        3,
        &router(),
        "face.say",
        serde_json::json!({"text":"reply"}),
    ));
    h.files
        .insert(coglet_face::INBOX_PATH.into(), inbox.into_bytes());
    run(&mut h, 4, &[wake_inbox(3)]).unwrap();
    assert_eq!(h.actions.len(), 4);
    assert_eq!(
        h.actions.last().unwrap().args["text"].as_text(),
        Some("reply")
    );
    assert!(!String::from_utf8_lossy(&h.files[STATE_PATH]).contains("hello"));
}
#[test]
fn typed_turn_reset_is_inbox_only_and_not_replayed() {
    let mut h = Memory::default();
    let mut inbox = String::new();
    for turn in 0..3u64 {
        inbox.push_str(&inbox_row(
            turn * 2,
            &router(),
            "face.human_turn",
            serde_json::json!({}),
        ));
        inbox.push_str(&inbox_row(
            turn * 2 + 1,
            &router(),
            "face.say",
            serde_json::json!({"text":"reply"}),
        ));
        h.files
            .insert(coglet_face::INBOX_PATH.into(), inbox.clone().into_bytes());
        run(&mut h, turn + 1, &[wake_inbox(turn * 2 + 1)]).unwrap();
        assert_eq!(h.actions.len(), turn as usize + 1);
    }
    run(&mut h, 4, &[wake_inbox(5)]).unwrap();
    assert_eq!(h.actions.len(), 3);
}
fn router() -> String {
    format!("hub:{}", "c".repeat(64))
}
fn inbox_row(index: u64, sender: &str, kind: &str, payload: serde_json::Value) -> String {
    let row = serde_json::json!({
        "index": index, "id": format!("{index:032x}"), "sender": sender,
        "event": {"source": sender, "kind": kind, "seq": index, "logical_time": 50,
            "payload": payload, "correlation_id": "e".repeat(32)}
    });
    format!("{}\n", serde_json::to_string(&row).unwrap())
}
fn wake_inbox(index: u64) -> Event {
    Event {
        source: coglet_face::ID.into(),
        kind: "runtime.inbox".into(),
        seq: index,
        logical_time: 100,
        payload: BTreeMap::from([
            ("index".into(), Value::Integer(index.into())),
            ("id".into(), Value::Text(format!("{index:032x}"))),
        ]),
        correlation_id: "e".repeat(32),
    }
}
#[test]
fn router_say_is_spoken_once_in_order_and_survives_restart() {
    let mut h = Memory::default();
    let mut inbox = inbox_row(
        0,
        &router(),
        "face.say",
        serde_json::json!({"text": "Router researched."}),
    );
    h.files
        .insert(coglet_face::INBOX_PATH.into(), inbox.clone().into_bytes());
    run(&mut h, 1, &[wake_inbox(0)]).unwrap();
    assert_eq!(h.actions.len(), 1);
    assert_eq!(h.actions[0].capability, "speech.speak_chunk");
    assert_eq!(
        h.actions[0].args["text"].as_text(),
        Some("Router researched.")
    );
    assert_eq!(h.actions[0].correlation_id, "e".repeat(32));
    // A repeated wake for the same index must not speak again.
    run(&mut h, 2, &[wake_inbox(0)]).unwrap();
    assert_eq!(h.actions.len(), 1);
    inbox.push_str(&inbox_row(
        1,
        &router(),
        "face.say",
        serde_json::json!({"text": "Second."}),
    ));
    h.files
        .insert(coglet_face::INBOX_PATH.into(), inbox.into_bytes());
    run(&mut h, 3, &[wake_inbox(1)]).unwrap();
    assert_eq!(h.actions.len(), 2);
    assert_eq!(h.actions[1].args["text"].as_text(), Some("Second."));
    assert_ne!(h.actions[0].id, h.actions[1].id);
    assert!(!String::from_utf8_lossy(&h.files[STATE_PATH]).contains("Router"));
}
#[test]
fn router_say_ignores_non_router_foreign_and_malformed_rows_without_wedging() {
    let mut h = Memory::default();
    let surface = format!("surface:{}", "b".repeat(64));
    let mut inbox = String::new();
    inbox.push_str(&inbox_row(
        0,
        &surface,
        "face.say",
        serde_json::json!({"text": "forged"}),
    ));
    inbox.push_str(&inbox_row(
        1,
        &router(),
        "face.other",
        serde_json::json!({"text": "kind"}),
    ));
    inbox.push_str(&inbox_row(
        2,
        &router(),
        "face.say",
        serde_json::json!({"text": "  "}),
    ));
    inbox.push_str(&inbox_row(
        3,
        &router(),
        "face.say",
        serde_json::json!({"text": "x", "extra": 1}),
    ));
    inbox.push_str(&inbox_row(
        4,
        &router(),
        "face.say",
        serde_json::json!({"text": "ok"}),
    ));
    h.files
        .insert(coglet_face::INBOX_PATH.into(), inbox.into_bytes());
    run(&mut h, 1, &[wake_inbox(4)]).unwrap();
    assert_eq!(h.actions.len(), 1);
    assert_eq!(h.actions[0].args["text"].as_text(), Some("ok"));
}
#[test]
fn router_say_inbox_corruption_fails_closed() {
    let mut h = Memory::default();
    let good = inbox_row(0, &router(), "face.say", serde_json::json!({"text": "ok"}));
    for bad in [
        good.trim_end().to_string(),                          // missing LF
        good.replace("\"index\":0", "\"index\":1"),           // index gap
        good.replace("\"sender\":\"hub", "\"sender\":\"hup"), // sender != source
        good.replace(":", ": "),                              // non-canonical bytes
    ] {
        h.files
            .insert(coglet_face::INBOX_PATH.into(), bad.into_bytes());
        assert_eq!(
            run(&mut h, 1, &[wake_inbox(0)]),
            Err(HostError::InvalidArgument)
        );
    }
    // Wake beyond the delivered inbox is also corruption.
    h.files
        .insert(coglet_face::INBOX_PATH.into(), good.into_bytes());
    assert_eq!(
        run(&mut h, 1, &[wake_inbox(1)]),
        Err(HostError::InvalidArgument)
    );
    assert!(h.actions.is_empty());
}
#[test]
fn installed_identity_owns_wakes_and_actions_and_malformed_identity_fails_closed() {
    let own = format!("coglet:{}", "9".repeat(64));
    let mut h = Memory::default();
    h.files.insert(
        coglet_face::IDENTITY_PATH.into(),
        serde_json::to_vec(&serde_json::json!({"coglet": own})).unwrap(),
    );
    run(&mut h, 1, &turn(1, 1, "echo")).unwrap();
    assert_eq!(h.actions.len(), 1);
    assert_eq!(h.actions[0].coglet, own);
    let inbox = inbox_row(
        0,
        &router(),
        "face.say",
        serde_json::json!({"text": "Routed."}),
    );
    h.files
        .insert(coglet_face::INBOX_PATH.into(), inbox.into_bytes());
    // A wake attributed to the fixed default id is not this Face's wake.
    run(&mut h, 2, &[wake_inbox(0)]).unwrap();
    assert_eq!(h.actions.len(), 1);
    let mut own_wake = wake_inbox(0);
    own_wake.source = own.clone();
    run(&mut h, 3, &[own_wake]).unwrap();
    assert_eq!(h.actions.len(), 2);
    assert_eq!(h.actions[1].coglet, own);
    assert_eq!(h.actions[1].args["text"].as_text(), Some("Routed."));
    for bad in [
        br#"{"coglet":"coglet:XYZ"}"#.to_vec(),
        br#"{"coglet":"hub:9999999999999999999999999999999999999999999999999999999999999999"}"#
            .to_vec(),
        br#"{"coglet":"coglet:9999999999999999999999999999999999999999999999999999999999999999","x":1}"#
            .to_vec(),
        vec![b' '; coglet_face::MAX_IDENTITY_BYTES + 1],
    ] {
        let mut h = Memory::default();
        h.files.insert(coglet_face::IDENTITY_PATH.into(), bad);
        assert!(run(&mut h, 1, &turn(1, 1, "echo")).is_err());
        assert!(h.actions.is_empty());
    }
}

#[test]
fn live_session_is_reused_and_closed_session_reopens() {
    let mut h = Memory::default();
    h.files.insert(
        "/code/face/realtime.json".into(),
        br#"{"route":"openai_realtime"}"#.to_vec(),
    );
    run(&mut h, 1, &[event("speech.start", 1, 1, 0, "")]).unwrap();
    let open = h.actions[0].clone();
    let mut outcome = event("action.outcome", 2, 1, 0, "");
    outcome.payload = BTreeMap::from([
        ("id".into(), Value::Text(open.id.clone())),
        ("status".into(), Value::Text("succeeded".into())),
    ]);
    run(&mut h, 2, &[outcome]).unwrap();
    run(&mut h, 3, &[event("speech.start", 3, 2, 0, "")]).unwrap();
    assert_eq!(h.actions.len(), 1);
    let mut closed = event("interaction.session_closed", 4, 2, 0, "");
    closed.payload = BTreeMap::from([("session".into(), open.args["session"].clone())]);
    run(&mut h, 4, &[closed]).unwrap();
    run(&mut h, 5, &[event("speech.start", 5, 3, 0, "")]).unwrap();
    assert_eq!(h.actions.len(), 2);
    assert_ne!(h.actions[1].args["session"], open.args["session"]);
}
