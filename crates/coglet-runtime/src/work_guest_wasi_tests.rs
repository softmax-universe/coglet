//! Compiled guest/real WAMR regression. Synthetic calibration is not native
//! authentication, current peer proof, or a live installed WorkRouter roundtrip.
use super::*;
use crate::NativeEngine;
use coglet_types::work_clock::{CLOCK_PATH, ClockMapping};
use std::collections::BTreeMap;

const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const EXEC: &str = "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ROUTER: &str = "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const GATEWAY: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const CORR: &str = "0123456789abcdef0123456789abcdef";
const STATE: &str = "/data/fast-loop-work.json";
const MEMORY: &str = "/data/memory-state.json";

fn execute(
    code: &[u8],
    files: BTreeMap<String, String>,
    events: Value,
    step: u64,
    now: u64,
) -> StepHost {
    let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":1_000_000_000,
        "memory_pages":1024,"host_bytes":64_000_000,"wall_time_us":20_000_000,"max_events":16});
    let inputs = json!({"budgets":budgets,"events":events,"step":step,"logical_time":now,"seed":7,
        "coglet":EXEC,"grants":["intent.complete","llm.complete"]});
    let mut host = StepHost::new(
        crate::Snapshot::new(files).unwrap(),
        Default::default(),
        &inputs,
        crate::ContractProfile::Surface01,
    );
    let mut engine =
        NativeEngine::new(code.into(), &budgets, 128 * 1024 * 1024, 256 * 1024).unwrap();
    engine.admit(&inputs, &host).unwrap();
    let result = engine.execute(&inputs, &mut host).unwrap();
    assert!(
        result.failure.is_none(),
        "compiled guest failure at step {step}, now {now}, events {events}: {:?}",
        result.failure
    );
    assert!(
        result.usage["compute"]
            .as_u64()
            .is_some_and(|used| used > 0)
    );
    host
}
fn files(code: &[u8], origin: u64, executor: u64) -> BTreeMap<String, String> {
    let cfg = json!({"catalog_sha256":"7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        "router_source":ROUTER,"owner":OWNER,"executor":EXEC,"llm_sender":GATEWAY,"route":"reasoning"});
    let mapping = ClockMapping {
        origin_router: GATEWAY.into(),
        executor_router: format!("hub:{}", "e".repeat(64)),
        origin: OWNER.into(),
        owner: OWNER.into(),
        executor: EXEC.into(),
        origin_anchor: "1".repeat(64),
        executor_anchor: "2".repeat(64),
        peer_epoch: "3".repeat(32),
        work_epoch: 1,
        origin_sample: origin,
        executor_before: executor,
        executor_after: executor,
        valid_until: executor + 30_000_000,
    };
    BTreeMap::from([
        ("/code/bin/step.wasm".into(), hex::encode(code)),
        (
            "/code/fast-loop/work.json".into(),
            hex::encode(serde_json::to_vec(&cfg).unwrap()),
        ),
        (
            CLOCK_PATH.into(),
            hex::encode(serde_json::to_vec(&mapping).unwrap()),
        ),
    ])
}
fn assignment(id: u64, deadline: u64, kind: &str) -> Value {
    json!({"kind":"intent.assign","source":ROUTER,"seq":id,"logical_time":1,"correlation_id":CORR,
        "payload":{"request":format!("{id:032x}"),"owner":OWNER,"executor":EXEC,"turn":"1".repeat(32),
        "call":format!("{id:032x}"),"epoch":1,"deadline":deadline,"kind":kind,"text":"synthetic cobalt key"}})
}
fn code() -> Vec<u8> {
    std::fs::read(
        std::env::var_os("COGLET_FAST_LOOP_WORK_WASM").expect("explicit compiled guest required"),
    )
    .unwrap()
}
#[test]
#[ignore = "requires COGLET_FAST_LOOP_WORK_WASM built/qualified from this checkout; engine/SDK only"]
fn compiled_work_guest_unequal_epochs_memory_reopen_and_expiry() {
    let code = code();
    for (origin, executor) in [
        (378_159_776_647, 105_118_250_710),
        (105_118_250_710, 378_159_776_647),
    ] {
        let fresh = || files(&code, origin, executor);
        let run = |files, events, step, now| execute(&code, files, events, step, now);
        let e = assignment(1, origin + 100, "remember");
        let first = run(fresh(), json!([e]), 1, executor);
        assert_eq!(first.actions.len(), 1);
        assert_eq!(first.actions[0]["args"]["deadline"], origin + 100);
        assert_eq!(first.actions[0]["deadline"], executor + 100);
        assert_eq!(first.actions[0]["correlation_id"], CORR);
        assert_eq!(first.actions[0]["args"]["status"], "succeeded");
        assert!(first.files.files().contains_key(MEMORY));
        let second = run(
            first.files.files().clone(),
            json!([assignment(2, origin + 100, "recall")]),
            2,
            executor + 1,
        );
        assert_eq!(second.actions.len(), 1);
        assert!(
            second.actions[0]["args"]["summary"]
                .as_str()
                .unwrap()
                .contains("synthetic cobalt key")
        );
        let late = run(
            second.files.files().clone(),
            json!([assignment(3, origin + 100, "remember")]),
            3,
            executor + 100,
        );
        assert!(late.actions.is_empty());
        assert_eq!(late.files.files()[MEMORY], second.files.files()[MEMORY]);
        let state: Value =
            serde_json::from_slice(&hex::decode(&late.files.files()[STATE]).unwrap()).unwrap();
        assert_eq!(state["ledger"].as_array().unwrap().len(), 3);
        let mut no_mapping = run(fresh(), json!([{"kind":"test.echo","source":EXEC,"seq":1,"logical_time":executor,"correlation_id":CORR,"payload":{}}]), 1, executor).files.files().clone();
        let original = no_mapping.remove(CLOCK_PATH).unwrap();
        let mut state: Value =
            serde_json::from_slice(&hex::decode(&no_mapping[STATE]).unwrap()).unwrap();
        state["ledger"] = json!((1..128).map(|n| format!("{n:032x}")).collect::<Vec<_>>());
        no_mapping.insert(
            STATE.into(),
            hex::encode(serde_json::to_vec(&state).unwrap()),
        );
        let refused = run(
            no_mapping,
            json!([
                assignment(128, origin + 100, "remember"),
                assignment(129, origin + 100, "ask")
            ]),
            2,
            executor + 1,
        );
        assert!(refused.actions.is_empty());
        assert!(!refused.files.files().contains_key(MEMORY));
        let mut restored = refused.files.files().clone();
        restored.insert(CLOCK_PATH.into(), original);
        let replay = run(
            restored,
            json!([assignment(128, origin + 100, "remember")]),
            3,
            executor + 2,
        );
        assert!(replay.actions.is_empty());
        assert!(!replay.files.files().contains_key(MEMORY));

        let request = assignment(1, origin + 100, "ask");
        let ask = run(fresh(), json!([request]), 1, executor);
        assert_eq!(ask.llm_requests.len(), 1);
        assert_eq!(ask.timers[0]["at"], executor + 100);
        let id = ask.llm_requests[0]["id"].clone();
        for elapsed in [1, 100, 2] {
            // Explicit synthetic provider reply, consumed by the actual compiled
            // SDK in a fresh WAMR instance. No network/provider success claim.
            let row = json!({"id":"4".repeat(32),"index":0,"sender":GATEWAY,
                "event":{"kind":"llm.reply","source":GATEWAY,"seq":1,"logical_time":2,"correlation_id":CORR,
                "payload":{"request_id":id,"status":"succeeded","output":{"text":"bounded answer"}}}});
            let mut bytes = serde_json::to_vec(&row).unwrap();
            bytes.push(b'\n');
            let mut continued = ask.files.files().clone();
            if elapsed == 2 {
                let original = continued.remove(CLOCK_PATH).unwrap();
                let mut state: Value =
                    serde_json::from_slice(&hex::decode(&continued[STATE]).unwrap()).unwrap();
                state["ledger"] = json!((1..=128).map(|n| format!("{n:032x}")).collect::<Vec<_>>());
                continued.insert(
                    STATE.into(),
                    hex::encode(serde_json::to_vec(&state).unwrap()),
                );
                // Full ledger + new admission must not abort invalidation.
                // execute asserts native guest success, not just action counts.
                let quarantined = run(
                    continued,
                    json!([assignment(129, origin + 100, "ask")]),
                    2,
                    executor + 1,
                );
                assert!(quarantined.actions.is_empty());
                let state: Value = serde_json::from_slice(
                    &hex::decode(&quarantined.files.files()[STATE]).unwrap(),
                )
                .unwrap();
                assert!(state["pending"].is_null());
                continued = quarantined.files.files().clone();
                continued.insert(CLOCK_PATH.into(), original);
            }
            continued.insert("/data/inbox.jsonl".into(), hex::encode(bytes));
            let wake = json!({"kind":"runtime.inbox","source":EXEC,"seq":1,"logical_time":2,"correlation_id":CORR,
                "payload":{"index":0,"id":"4".repeat(32)}});
            let completed = run(continued, json!([wake]), 2, executor + elapsed);
            if elapsed != 1 {
                assert!(completed.actions.is_empty());
            } else {
                assert_eq!(completed.actions.len(), 1);
                for field in [
                    "request", "owner", "executor", "turn", "call", "epoch", "deadline",
                ] {
                    assert_eq!(
                        completed.actions[0]["args"][field],
                        request["payload"][field]
                    );
                }
                assert_eq!(completed.actions[0]["deadline"], executor + 100);
                assert_eq!(completed.actions[0]["correlation_id"], CORR);
                assert_eq!(completed.actions[0]["args"]["summary"], "bounded answer");
            }
        }
    }
}
