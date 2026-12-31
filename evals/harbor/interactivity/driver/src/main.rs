//! Offline, scripted probes of production Face and runtime mechanisms.
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

// Compile the production leaf modules, not a second implementation. Keeping this
// harness outside the runtime workspace avoids linking devices/WAMR/networking.
use coglet_extension_catalog::{catalog, cbor};
type Result<T> = std::result::Result<T, String>;
fn validate(rule: &str, value: &Value) -> Result<()> {
    coglet_types::validate(rule, &coglet_extension_catalog::profile_value(value, 0)?)
}
#[path = "../../../../../crates/coglet-runtime/src/heard.rs"]
mod heard;
#[path = "../../../../../crates/coglet-runtime/src/trace/latency.rs"]
mod latency;

#[derive(Default, Clone)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        match op {
            Operation::Emit => self.actions.push(
                coglet_types::decode("action", bytes)
                    .unwrap()
                    .deserialized()
                    .unwrap(),
            ),
            Operation::Timer => {}
            _ => panic!("unexpected host operation"),
        }
        0
    }
    fn read_file(&mut self, path: &str) -> std::result::Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> std::result::Result<(), HostError> {
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}
fn event(kind: &str, seq: u64, payload: Value) -> Event {
    serde_json::from_value(json!({"source":format!("surface:{}", "b".repeat(64)),
        "kind":kind,"seq":seq,"logical_time":seq * 100,
        "correlation_id":"d".repeat(32),"payload":payload}))
    .unwrap()
}
fn wake(m: &mut Memory, step: u64, now: u64, events: &[Event]) {
    let mut overlay = m.clone();
    coglet_face::wake(&mut Context::new(&mut overlay, step, now, 42), events).unwrap();
    *m = overlay;
}
fn actions(m: &Memory, cap: &str) -> Vec<Action> {
    m.actions
        .iter()
        .filter(|a| a.capability == cap)
        .cloned()
        .collect()
}
fn outcome(a: &Action, speech: bool) -> Event {
    let mut e = event("action.outcome", 1, json!({"id":a.id,"status":"succeeded"}));
    if !speech {
        e.source = format!("surface:{}", "a".repeat(64));
    }
    e.correlation_id = a.correlation_id.clone();
    e
}
fn score(budget: f64, observed: Option<u64>) -> f64 {
    observed.map_or(0.0, |ms| (budget / (ms.max(1) as f64)).min(1.0))
}
fn latency_probe() -> Value {
    let mut trace = latency::TurnLatency::default();
    let mut m = Memory::default();
    for i in 1..=20 {
        let id = format!("{i:032x}");
        let ack = trace.admit(coglet_face::ID, &id, Instant::now()).unwrap();
        assert_eq!(ack["kind"], "turn.ack");
        // Real Face turn handling, with the offline text route. No model calls.
        wake(
            &mut m,
            i,
            i * 100,
            &[
                event("speech.start", i * 2, json!({"utterance":id})),
                event(
                    "speech.end",
                    i * 2 + 1,
                    json!({"utterance":id,"revision":1,
                "text":"hello","position_ms":0}),
                ),
            ],
        );
        assert_eq!(actions(&m, "speech.speak_chunk").len(), i as usize);
        trace.milestone(coglet_face::ID, &id, latency::Milestone::FirstReply);
        trace.milestone(coglet_face::ID, &id, latency::Milestone::FirstAction);
        trace.stages(coglet_face::ID, &id, latency::Measurements::default());
        assert!(!trace.has_prompt_tokens(coglet_face::ID, &id));
    }
    let snapshot = trace.snapshot(coglet_face::ID);
    let rolling = &snapshot["rolling"];
    assert_eq!(rolling["submit_to_ack_ms"]["count"], 20);
    assert_eq!(rolling["submit_to_first_reply_ms"]["count"], 20);
    json!({"subRewards":{
        "ack_p95_score":score(250.0, rolling["submit_to_ack_ms"]["p95"].as_u64()),
        "first_reply_p95_score":score(1000.0, rolling["submit_to_first_reply_ms"]["p95"].as_u64())},
        "evidence":{"kind":"turn.latency","snapshot":snapshot,"ack_budget_ms":250,
        "first_reply_budget_ms":1000}})
}
fn heard_probe() -> Value {
    let surface = format!("surface:{}", "b".repeat(64));
    let item = "1".repeat(32);
    // Scripted adapter alignment: first span ends at 1000 ms, second at 3000.
    // A 1200 ms stop cannot prove any of the second span, nor split its text.
    let timeline = json!([{"end_ms":1000,"text":"Hello"},
        {"end_ms":3000,"text":" world UNHEARD"}]);
    let mut tape = Vec::new();
    let mut persisted = None;
    for (played, stopped) in [(1000, false), (1200, true), (1200, true)] {
        let text: String = timeline
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["end_ms"].as_u64().unwrap() <= played)
            .map(|s| s["text"].as_str().unwrap())
            .collect();
        let read = json!({"item":item,"played_ms":played,"text":text});
        let after = heard::collect(persisted.as_deref(), &surface, &read, stopped).unwrap();
        tape.push(json!({"method":"runtime.heard","path":heard::PATH,"after":after}));
        persisted = Some(after);
    }
    let state = heard::decode(persisted.as_deref()).unwrap();
    let honest = state["items"][0]["heard"] == "Hello"
        && state["items"][0]["played_ms"] == 1200
        && state["items"][0]["stopped"] == true;
    let frozen = heard::collect(
        persisted.as_deref(),
        &surface,
        &json!({"item":item,"played_ms":3000,"text":"Hello world UNHEARD"}),
        true,
    )
    .is_err();
    json!({"subRewards":{"heard_only_score":u8::from(honest),"stop_fence_score":u8::from(frozen)},
        "evidence":{"timeline":timeline,"barge_in_ms":1200,"state":state,"changes":tape}})
}
fn background_probe() -> Value {
    let mut m = Memory::default();
    m.files.insert("/code/face/work.json".into(), serde_json::to_vec(&json!({
        "catalog_sha256":include_str!("../../../../../spec/catalogs/intent.catalog.v1.sha256").trim(),
        "speech_source":format!("surface:{}", "b".repeat(64)),
        "router_source":format!("surface:{}", "a".repeat(64)),
        "executor":format!("coglet:{}", "e".repeat(64)),
        "timeout_us":1_000_000,"detached_timeout_us":60_000_000})).unwrap());
    m.files.insert(
        "/code/face/realtime.json".into(),
        br#"{"route":"openai_realtime"}"#.to_vec(),
    );
    wake(
        &mut m,
        1,
        100,
        &[event(
            "speech.start",
            1,
            json!({"utterance":"e".repeat(32)}),
        )],
    );
    let open = actions(&m, "speech.session_open")[0].clone();
    wake(&mut m, 2, 200, &[outcome(&open, true)]);
    wake(
        &mut m,
        3,
        300,
        &[event(
            "speech.work_intent",
            2,
            json!({
        "turn":"c".repeat(32),"call":"2".repeat(32),"epoch":3,
        "name":"ask","arguments":{"question":"Run the scripted background mission"}}),
        )],
    );
    let request = actions(&m, "intent.request")[0].clone();
    assert!(actions(&m, "speech.work_result").is_empty());
    wake(&mut m, 4, 400, &[outcome(&request, false)]);
    let receipts = actions(&m, "speech.work_result");
    let receipt_ok =
        receipts.len() == 1 && receipts[0].args["status"].as_text() == Some("succeeded");
    let mut tape = Vec::new();
    let mut replies = 0;
    // Two logical-time follow-ups and a barge-in while a simulated executor is
    // working. Realtime provider replies are fixtures, never inferred from ack.
    for (step, now, seq, utterance) in [(10, 2_000_000, 3, "f"), (14, 5_000_000, 6, "9")] {
        let id = utterance.repeat(32);
        let submitted = Instant::now();
        wake(
            &mut m,
            step,
            now,
            &[
                event("speech.start", seq, json!({"utterance":id})),
                event(
                    "speech.end",
                    seq + 1,
                    json!({"utterance":id,"revision":1,
                "text":"Are you still there?","position_ms":0}),
                ),
            ],
        );
        let state: Value = serde_json::from_slice(&m.files[coglet_face::STATE_PATH]).unwrap();
        let retained = state["work"]["detached"]
            .as_object()
            .is_some_and(|d| d.len() == 1);
        // The scripted router supplies a reply through the normal inbox of the
        // SAME Face that owns the detached binding. No second reply-only guest.
        let index = tape.len();
        let router = format!("hub:{}", "a".repeat(64));
        let row = json!({"index":index,"id":format!("{:032x}",index + 1),
            "sender":router,"event":{"source":router,"kind":"face.say",
            "seq":index + 1,"logical_time":now,"correlation_id":"d".repeat(32),
            "payload":{"text":"Yes, the background mission is still running."}}});
        m.files
            .entry(coglet_face::INBOX_PATH.into())
            .or_default()
            .extend_from_slice(format!("{row}\n").as_bytes());
        let mut inbox = event("runtime.inbox", seq + 2, json!({"index":index}));
        inbox.source = coglet_face::ID.into();
        let before = actions(&m, "speech.speak_chunk").len();
        wake(&mut m, step + 1, now, &[inbox]);
        let immediate = actions(&m, "speech.speak_chunk").len() == before + 1
            && submitted.elapsed().as_millis() <= 1000;
        replies += usize::from(immediate && retained);
        tape.push(json!({"at_us":now,"mission_retained":retained,"reply":immediate}));
        if step == 10 {
            wake(
                &mut m,
                12,
                3_000_000,
                &[event("speech.barge_in", 5, json!({}))],
            );
        }
    }
    let mut payload = request.args.clone();
    payload.remove("kind");
    payload.remove("text");
    payload.insert("status".into(), ciborium::Value::Text("succeeded".into()));
    payload.insert(
        "summary".into(),
        ciborium::Value::Text("scripted mission complete".into()),
    );
    let report = Event {
        source: format!("surface:{}", "a".repeat(64)),
        kind: "intent.report".into(),
        seq: 2,
        logical_time: 10_000_000,
        correlation_id: request.correlation_id.clone(),
        payload,
    };
    wake(&mut m, 16, 10_000_000, &[report.clone(), report]);
    let notes = actions(&m, "interaction.inject_context");
    let injection = notes.len() == 1
        && notes[0].args["session"] == open.args["session"]
        && notes[0].args["summary"].as_text()
            == Some("A background request finished: scripted mission complete");
    let survived = actions(&m, "intent.cancel").is_empty() && injection;
    json!({"subRewards":{"immediate_replies_score":replies as f64 / 2.0,
        "mission_survival_score":u8::from(survived && receipt_ok),
        "completion_injection_score":u8::from(injection && actions(&m,"speech.work_result").len() == 1)},
        "evidence":{"timeline":tape,"actions":m.actions,"duration_us":10_000_000}})
}
fn main() {
    let task = std::env::args().nth(1).expect("task id");
    let result = match task.as_str() {
        "turn-latency-and-ack" => latency_probe(),
        "barge-in-heard-honesty" => heard_probe(),
        "async-background-survival" => background_probe(),
        _ => panic!("unknown task"),
    };
    println!("{}", result);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budgets_are_bounded_and_missing_is_not_zero_latency() {
        assert_eq!(score(250.0, None), 0.0);
        assert_eq!(score(250.0, Some(0)), 1.0);
        assert_eq!(score(250.0, Some(500)), 0.5);
    }
    #[test]
    fn probes_pass() {
        for result in [latency_probe(), heard_probe(), background_probe()] {
            for value in result["subRewards"].as_object().unwrap().values() {
                assert_eq!(value.as_f64(), Some(1.0), "{result}");
            }
        }
    }
}
