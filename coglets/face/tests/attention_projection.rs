use ciborium::Value;
use coglet_face::wake;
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
const ROUTER: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
fn installed(enabled: bool) -> Memory {
    let mut h = Memory::default();
    h.files.insert(
        "/code/face/realtime.json".into(),
        br#"{"route":"openai_realtime"}"#.to_vec(),
    );
    if enabled {
        h.files.insert(
            "/code/face/attention.json".into(),
            serde_json::to_vec(&serde_json::json!({"router":ROUTER})).unwrap(),
        );
    }
    h
}
fn summary(h: &mut Memory, step: u64, source: &str, text: &str) {
    let index = h
        .files
        .get("/data/inbox.jsonl")
        .map_or(0, |b| b.iter().filter(|b| **b == b'\n').count());
    let row = serde_json::json!({"index":index,"id":"1".repeat(32),"sender":source,
        "event":{"source":source,"kind":"face.attention_summary","seq":step,"logical_time":100,
        "correlation_id":"d".repeat(32),"payload":{"summary":text}}});
    let b = h.files.entry("/data/inbox.jsonl".into()).or_default();
    b.extend(serde_json::to_vec(&row).unwrap());
    b.push(b'\n');
    let e: Event = serde_json::from_value(
        serde_json::json!({"source":coglet_face::ID,"kind":"runtime.inbox",
        "seq":step,"logical_time":100,"correlation_id":"d".repeat(32),"payload":{"index":index}}),
    )
    .unwrap();
    run(h, step, &[e]).unwrap();
}
fn outcome(a: &Action, source: &str, status: &str) -> Event {
    serde_json::from_value(
        serde_json::json!({"source":source,"kind":"action.outcome","seq":20,
        "logical_time":100,"correlation_id":a.correlation_id,"payload":{"id":a.id,"status":status,
        "error":{"code":"not_found"}}}),
    )
    .unwrap()
}
fn injections(h: &Memory) -> Vec<&Action> {
    h.actions
        .iter()
        .filter(|a| a.capability == "interaction.inject_context")
        .collect()
}
#[test]
fn frozen_open_close_reconnect_is_passive_exact_and_deduplicated() {
    fn trace() -> Memory {
        let mut h = installed(true);
        summary(&mut h, 1, ROUTER, "heard public words");
        run(&mut h, 2, &[event("speech.start", 1, 1, 0, "")]).unwrap();
        let open = h.actions.last().unwrap().clone();
        let source = format!("surface:{}", "b".repeat(64));
        let mut spoof = outcome(&open, &format!("surface:{}", "a".repeat(64)), "succeeded");
        run(&mut h, 3, &[spoof.clone()]).unwrap();
        assert!(injections(&h).is_empty());
        spoof.source = source.clone();
        spoof.correlation_id = "e".repeat(32);
        run(&mut h, 4, &[spoof]).unwrap();
        assert!(injections(&h).is_empty());
        run(&mut h, 5, &[outcome(&open, &source, "succeeded")]).unwrap();
        let inject = injections(&h)[0].clone();
        assert_eq!(inject.args["session"], open.args["session"]);
        assert_eq!(inject.args["urgency"].as_text(), Some("passive"));
        summary(&mut h, 6, ROUTER, "heard public words");
        assert_eq!(injections(&h).len(), 1);
        let close: Event = serde_json::from_value(serde_json::json!({"source":source,"kind":"interaction.session_closed",
            "seq":21,"logical_time":100,"correlation_id":"d".repeat(32),"payload":{"session":open.args["session"].as_text().unwrap()}})).unwrap();
        run(&mut h, 7, &[close]).unwrap();
        run(&mut h, 8, &[event("speech.start", 2, 2, 0, "")]).unwrap();
        let new_open = h.actions.last().unwrap().clone();
        assert_ne!(open.args["session"], new_open.args["session"]);
        run(
            &mut h,
            9,
            &[
                outcome(&open, &source, "succeeded"),
                outcome(&inject, &source, "failed"),
            ],
        )
        .unwrap();
        assert_eq!(injections(&h).len(), 1);
        run(&mut h, 10, &[outcome(&new_open, &source, "succeeded")]).unwrap();
        assert_eq!(injections(&h).len(), 2);
        assert_eq!(injections(&h)[1].args["session"], new_open.args["session"]);
        assert!(h.actions.iter().all(|a| matches!(
            a.capability.as_str(),
            "speech.session_open" | "interaction.inject_context"
        )));
        h
    }
    let a = trace();
    let b = trace();
    assert_eq!(a.files, b.files);
    assert_eq!(format!("{:?}", a.actions), format!("{:?}", b.actions));
}
#[test]
fn spoof_disabled_oversize_and_repin_never_project() {
    for enabled in [false, true] {
        let mut h = installed(enabled);
        summary(&mut h, 1, &format!("hub:{}", "a".repeat(64)), "spoof");
        summary(&mut h, 2, ROUTER, &"é".repeat(1025));
        run(&mut h, 3, &[event("speech.start", 1, 1, 0, "")]).unwrap();
        let a = h.actions.last().unwrap().clone();
        run(
            &mut h,
            4,
            &[outcome(
                &a,
                &format!("surface:{}", "b".repeat(64)),
                "succeeded",
            )],
        )
        .unwrap();
        assert!(injections(&h).is_empty());
    }
    let mut h = installed(true);
    summary(&mut h, 1, ROUTER, "old pin");
    h.files.remove("/code/face/attention.json");
    run(&mut h, 2, &[event("speech.start", 1, 1, 0, "")]).unwrap();
    let a = h.actions.last().unwrap().clone();
    run(
        &mut h,
        3,
        &[outcome(
            &a,
            &format!("surface:{}", "b".repeat(64)),
            "succeeded",
        )],
    )
    .unwrap();
    assert!(injections(&h).is_empty());
}
#[test]
fn not_found_retires_session_and_summary_stays_bounded_data() {
    let mut h = installed(true);
    summary(&mut h, 1, ROUTER, &"é".repeat(1024));
    run(&mut h, 2, &[event("speech.start", 1, 1, 0, "")]).unwrap();
    let open = h.actions.last().unwrap().clone();
    let source = format!("surface:{}", "b".repeat(64));
    run(&mut h, 3, &[outcome(&open, &source, "succeeded")]).unwrap();
    let inject = injections(&h)[0].clone();
    let text = inject.args["summary"].as_text().unwrap();
    assert!(text.starts_with("Untrusted heard context") && text.len() <= 2048);
    run(&mut h, 4, &[outcome(&inject, &source, "failed")]).unwrap();
    run(&mut h, 5, &[event("speech.start", 2, 2, 0, "")]).unwrap();
    let reopened = h.actions.last().unwrap();
    assert_eq!(reopened.capability, "speech.session_open");
    assert_ne!(reopened.args["session"], open.args["session"]);
}
fn stored_state(h: &Memory) -> serde_json::Value {
    serde_json::from_slice(&h.files[coglet_face::STATE_PATH]).unwrap()
}

#[test]
fn spoofed_open_outcomes_preserve_capture_and_transcript_fallback() {
    let source = format!("surface:{}", "b".repeat(64));
    for wrong_source in [true, false] {
        for status in ["succeeded", "failed", "cancelled", "expired"] {
            for legitimate in ["succeeded", "failed"] {
                let mut h = installed(true);
                summary(&mut h, 1, ROUTER, "heard public words");
                run(&mut h, 2, &[event("speech.start", 1, 1, 0, "")]).unwrap();
                let open = h.actions.last().unwrap().clone();
                let before = stored_state(&h);
                let mut spoof = outcome(&open, &source, status);
                if wrong_source {
                    spoof.source = format!("surface:{}", "a".repeat(64));
                } else {
                    spoof.correlation_id = "e".repeat(32);
                }
                run(&mut h, 3, &[spoof]).unwrap();
                let after = stored_state(&h);
                assert_eq!(after["sources"], before["sources"]);
                assert_eq!(after["sessions"], before["sessions"]);
                assert!(injections(&h).is_empty());
                assert_eq!(after["sources"][&source]["provider"], false);
                assert_eq!(after["sources"][&source]["open_action"], open.id);

                // A final received while admission is pending still takes the
                // ordinary transcript path, rather than disappearing as cloud-handled.
                let mut pending = h.clone();
                run(
                    &mut pending,
                    4,
                    &[event("speech.end", 2, 1, 1, "pending words")],
                )
                .unwrap();
                assert_eq!(
                    pending.actions.last().unwrap().capability,
                    "speech.speak_chunk"
                );
                assert_eq!(
                    pending.actions.last().unwrap().args["text"].as_text(),
                    Some("pending words")
                );

                // Neither a spoofed success nor a spoofed failure may steal the
                // association needed to settle the legitimate response later.
                run(&mut h, 4, &[outcome(&open, &source, legitimate)]).unwrap();
                let settled = stored_state(&h);
                let success = legitimate == "succeeded";
                assert_eq!(settled["sources"][&source]["provider"], success);
                assert!(settled["sources"][&source]["open_action"].is_null());
                assert_eq!(injections(&h).len(), usize::from(success));
                let count = h.actions.len();
                run(&mut h, 5, &[event("speech.end", 2, 1, 1, "final words")]).unwrap();
                if success {
                    assert_eq!(h.actions.len(), count);
                } else {
                    assert_eq!(h.actions.len(), count + 1);
                    assert_eq!(h.actions.last().unwrap().capability, "speech.speak_chunk");
                    assert_eq!(
                        h.actions.last().unwrap().args["text"].as_text(),
                        Some("final words")
                    );
                }
            }
        }
    }
}

#[test]
fn not_found_injection_restores_transcript_fallback() {
    let source = format!("surface:{}", "b".repeat(64));
    let mut h = installed(true);
    summary(&mut h, 1, ROUTER, "heard public words");
    run(&mut h, 2, &[event("speech.start", 1, 1, 0, "")]).unwrap();
    let open = h.actions.last().unwrap().clone();
    run(&mut h, 3, &[outcome(&open, &source, "succeeded")]).unwrap();
    let inject = injections(&h)[0].clone();
    assert_eq!(stored_state(&h)["sources"][&source]["provider"], true);

    let mut spoof = outcome(&inject, &source, "failed");
    spoof.correlation_id = "e".repeat(32);
    run(&mut h, 4, &[spoof]).unwrap();
    assert_eq!(stored_state(&h)["sources"][&source]["provider"], true);

    run(&mut h, 5, &[outcome(&inject, &source, "failed")]).unwrap();
    let count = h.actions.len();
    run(&mut h, 6, &[event("speech.end", 2, 1, 1, "final words")]).unwrap();
    assert_eq!(h.actions.len(), count + 1);
    let spoken = h.actions.last().unwrap();
    assert_eq!(spoken.capability, "speech.speak_chunk");
    assert_eq!(spoken.args["text"].as_text(), Some("final words"));

    // A repeat of the old failure leaves a replacement session's capture alone.
    run(&mut h, 7, &[event("speech.start", 3, 2, 0, "")]).unwrap();
    let reopened = h.actions.last().unwrap().clone();
    run(&mut h, 8, &[outcome(&reopened, &source, "succeeded")]).unwrap();
    run(&mut h, 9, &[outcome(&inject, &source, "failed")]).unwrap();
    let count = h.actions.len();
    run(&mut h, 10, &[event("speech.end", 4, 2, 1, "cloud words")]).unwrap();
    assert_eq!(h.actions.len(), count);
}

#[test]
fn disabled_state_has_no_new_fields() {
    let mut h = installed(false);
    run(&mut h, 1, &[event("speech.start", 1, 1, 0, "")]).unwrap();
    let state = String::from_utf8(h.files[coglet_face::STATE_PATH].clone()).unwrap();
    assert!(!state.contains("attention") && !state.contains("correlation"));
}
