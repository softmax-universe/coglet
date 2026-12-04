//! Real Wasm/WAL expiry regression with a deterministic kernel-clock sample.
//! All injection seams are existing cfg(test) fields, absent from production.
use super::*;
use crate::{RuntimeService, SurfaceBinding, SurfaceSession};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const EXPIRES: u64 = 250_000;
#[path = "native_complementary_tests.rs"]
mod complementary;

fn fixture() -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Arc<AtomicU64>,
) {
    fixture_with_subscription(false)
}

fn fixture_with_subscription(
    complement: bool,
) -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Arc<AtomicU64>,
) {
    fixture_mode(complement, false)
}

fn fixture_mode(
    complement: bool,
    work: bool,
) -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Arc<AtomicU64>,
) {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let actions: Vec<_> = ["f", "4"].iter().map(|id| json!({"coglet":C,"id":id.repeat(32),
        "capability":"expression.set_expression","args":{"expression":"happy","intensity":500,"duration_ms":10},
        "deadline":50_000_000,"correlation_id":id.repeat(32)})).collect();
    let mut data = String::new();
    let mut calls = String::new();
    for (i, action) in actions.iter().enumerate() {
        let raw = cbor(action).unwrap();
        let escaped: String = raw.iter().map(|b| format!("\\{b:02x}")).collect();
        let ptr = i * 2048;
        data.push_str(&format!("(data (i32.const {ptr}) \"{escaped}\")"));
        calls.push_str(&format!(
            "i32.const {ptr} i32.const {} call $emit drop ",
            raw.len()
        ));
    }
    // No busy loop or sleep: native entry and both real hostcalls still execute.
    let wasm = wat::parse_str(format!(
        "(module
        (import \"coglet_v0\" \"emit\" (func $emit (param i32 i32) (result i32)))
        (memory (export \"memory\") 1 2) {data}
        (func (export \"abi_alloc\") (param i32) (result i32) i32.const 8192)
        (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) {calls} i32.const 0))"
    ))
    .unwrap();
    setup["manifest"]["id"] = json!(C);
    setup["manifest"]["subscriptions"] = if complement {
        json!(["speech.start"])
    } else {
        json!([])
    };
    setup["manifest"]["required_capabilities"] = json!(["expression.set_expression"]);
    setup["manifest"]["exclusive_outputs"] = json!(["display.face"]);
    if work {
        setup["manifest"]["subscriptions"] = json!(["speech.work_intent"]);
        setup["manifest"]["required_capabilities"] =
            json!(["expression.set_expression", "speech.work_result"]);
        setup["manifest"]["exclusive_outputs"] =
            json!(["display.face", "audio.mic", "audio.speaker"]);
    }
    setup["manifest"]["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
    setup["manifest"]["budgets"]["compute"] = json!(100_000);
    setup["manifest"]["budgets"]["memory_pages"] = json!(2);
    setup["manifest"]["budgets"]["wall_time_us"] = json!(5_000_000);
    setup["manifest"]["budgets"]["host_bytes"] = json!(1_000_000);
    setup["initial_actions"] = json!([]);
    setup["initial_effect_ids"]["actions"] = json!([]);
    setup["initial_timers"] = json!([{"id":"d".repeat(32),"at":0}]);
    setup["initial_effect_ids"]["timers"] = json!(["d".repeat(32)]);
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
    let raw = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
    provenance["rewritten_sha256"] = json!(digest(&wasm));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("wal"), &setup, 128).unwrap();
    let clock = Arc::new(AtomicU64::new(0));
    let sample = clock.clone();
    service.test_clock_sample = Some(Arc::new(move || {
        Ok(("native-expiry-test".into(), sample.load(Ordering::SeqCst)))
    }));
    assert_eq!(service.supervised_now().unwrap(), 0);
    service
        .enable_native(NativeSchedule {
            trace_id: setup["inputs"]["trace_id"].as_str().unwrap().into(),
            seed: 7,
            runtime_bytes: 8_388_608,
            stack_bytes: 65_536,
        })
        .unwrap();
    // Timer wake is itself a commit. Establish it BEFORE arming the clock hook,
    // so the next commit is the entry fence, after the live admission check.
    service.queue_due_timers(0).unwrap();
    let service = Arc::new(Mutex::new(service));
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(S.into(), vec![C.into()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    for message in [
        json!({"type":"hello","body":{"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}}),
        json!({"type":"capabilities","body":{"revision":1,"clock":1000,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":"2".repeat(32)}}),
        json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":C,"operations":["expression.set_expression"],"resources":["display.face"],"expires":1000+EXPIRES}],"correlation_id":"3".repeat(32)}}),
    ] {
        assert_eq!(session.send(&cbor(&message).unwrap(), 0), 0);
    }
    assert!(session.pop().is_some()); // hello_reply, not an action
    assert!(session.pop().is_none());
    (dir, service, session, clock)
}

#[test]
fn native_dispatch_rechecks_clock_after_guest_outlives_grant() {
    let (dir, service, mut session, clock) = fixture();
    let advance = clock.clone();
    // Admission observes 0. Expiry happens inside the durable entry fence;
    // guest execution/reconciliation cannot make the grant valid again.
    service.lock().unwrap().store.before_commit = Some(Box::new(move || {
        advance.store(EXPIRES + 1, Ordering::SeqCst);
    }));
    session.pump_dispatch(0).unwrap();
    assert_eq!(clock.load(Ordering::SeqCst), EXPIRES + 1);
    let guard = service.lock().unwrap();
    assert_eq!(guard.records().len(), 1);
    assert_eq!(guard.records()[0]["status"], "committed");
    assert_eq!(guard.records()[0]["actions"].as_array().unwrap().len(), 2);
    assert!(session.pop().is_none(), "expired lease exposed output");
    assert!(
        guard.store.state().unwrap()["dispatches"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    drop(guard);
    drop(session);
    drop(service);
    let store = crate::DurableStore::open(&dir.path().join("wal")).unwrap();
    assert!(
        store.state().unwrap()["dispatches"]
            .as_object()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn native_dispatch_rechecks_clock_for_each_new_action() {
    let (_dir, service, mut session, clock) = fixture();
    // Commit the same real guest while its grant is still valid. This positive
    // control also ensures the expiry proof cannot pass by disabling execution.
    RuntimeService::run_native(&service, &session, 0).unwrap();
    assert_eq!(service.lock().unwrap().records().len(), 1);
    let advance = clock.clone();
    // The first action is authorized at 0; its persistence crosses expiry.
    // The second action MUST sample again, rather than reuse the pump's clock.
    service.lock().unwrap().store.before_commit = Some(Box::new(move || {
        advance.store(EXPIRES + 1, Ordering::SeqCst);
    }));
    session.pump_dispatch(0).unwrap();
    let raw = session
        .pop()
        .expect("valid first action was not dispatched");
    let first: Value = coglet_types::decode("surface-message", &raw)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(first["body"]["action"]["id"], "f".repeat(32));
    assert!(
        session.pop().is_none(),
        "second action reused the pre-expiry clock"
    );
    assert_eq!(
        service.lock().unwrap().store.state().unwrap()["dispatches"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
}
