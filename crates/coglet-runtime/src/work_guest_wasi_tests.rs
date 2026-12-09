//! Real WAMR/SDK guest, synthetic calibration/replies: NOT authenticated native
//! WorkRouter/provider integration or installed-host success.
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
type Files = BTreeMap<String, String>;
fn execute(code: &[u8], files: Files, events: Value, step: u64, now: u64) -> StepHost {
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
        "step {step}, now {now}, events {events}: {:?}",
        result.failure
    );
    assert!(result.usage["compute"].as_u64().unwrap() > 0);
    host
}
fn put(files: &mut Files, path: &str, value: &impl serde::Serialize) {
    files.insert(path.into(), hex::encode(serde_json::to_vec(value).unwrap()));
}
fn state(files: &Files) -> Value {
    serde_json::from_slice(&hex::decode(&files[STATE]).unwrap()).unwrap()
}
fn ledger_len(files: &Files) -> usize {
    state(files)["ledger"].as_array().unwrap().len()
}
fn pressure(files: &mut Files, count: usize) {
    let mut value = state(files);
    value["ledger"] = json!((1..=count).map(|n| format!("{n:032x}")).collect::<Vec<_>>());
    put(files, STATE, &value);
}
fn files(code: &[u8], origin: u64, executor: u64) -> Files {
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
    let mut files = BTreeMap::from([("/code/bin/step.wasm".into(), hex::encode(code))]);
    put(&mut files, "/code/fast-loop/work.json", &cfg);
    put(&mut files, CLOCK_PATH, &mapping);
    files
}
fn assignment(id: u64, deadline: u64, kind: &str) -> Value {
    json!({"kind":"intent.assign","source":ROUTER,"seq":id,"logical_time":1,"correlation_id":CORR,
        "payload":{"request":format!("{id:032x}"),"owner":OWNER,"executor":EXEC,"turn":"1".repeat(32),
        "call":format!("{id:032x}"),"epoch":1,"deadline":deadline,"kind":kind,"text":"synthetic cobalt key"}})
}
#[test]
#[ignore = "requires COGLET_FAST_LOOP_WORK_WASM built/qualified from this checkout; engine/SDK only"]
fn compiled_work_guest_unequal_epochs_memory_reopen_and_expiry() {
    let code = std::fs::read(
        std::env::var_os("COGLET_FAST_LOOP_WORK_WASM").expect("explicit compiled guest required"),
    )
    .unwrap();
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
        let recall = json!([assignment(2, origin + 100, "recall")]);
        let second = run(first.files.files().clone(), recall, 2, executor + 1);
        assert_eq!(second.actions.len(), 1);
        assert!(
            second.actions[0]["args"]["summary"]
                .as_str()
                .unwrap()
                .contains("synthetic cobalt key")
        );
        let late = json!([assignment(3, origin + 100, "remember")]);
        let late = run(second.files.files().clone(), late, 3, executor + 100);
        assert!(late.actions.is_empty());
        assert_eq!(late.files.files()[MEMORY], second.files.files()[MEMORY]);
        assert_eq!(ledger_len(late.files.files()), 3);
        let request = assignment(128, origin + 100, "ask");
        let ask = run(fresh(), json!([request]), 1, executor);
        assert_eq!(ask.llm_requests.len(), 1);
        assert_eq!(ask.timers[0]["at"], executor + 100);
        let id = ask.llm_requests[0]["id"].clone();
        // All continuations instantiate a fresh actual native guest using only
        // prior output files, not process globals or a modeled wake rollback.
        for case in 0..8 {
            let mut continued = ask.files.files().clone();
            let original = continued[CLOCK_PATH].clone();
            let invalid = case >= 2;
            let now = executor
                + if case == 1 {
                    100
                } else if case == 7 {
                    0
                } else {
                    1
                };
            if invalid {
                if case == 7 {
                    let mut value = state(&continued);
                    value["last_time"] = json!(executor + 1);
                    put(&mut continued, STATE, &value);
                } else if case == 6 {
                    let mut map: Value =
                        serde_json::from_slice(&hex::decode(&original).unwrap()).unwrap();
                    map["peer_epoch"] = json!("4".repeat(32));
                    put(&mut continued, CLOCK_PATH, &map);
                } else {
                    continued.remove(CLOCK_PATH);
                }
                pressure(
                    &mut continued,
                    if case == 2 {
                        128
                    } else if case == 3 {
                        127
                    } else {
                        1
                    },
                );
                let mut events = json!([
                    assignment(128, origin + 200, "remember"),
                    assignment(129, origin + 200, "ask")
                ]);
                let quarantined = run(continued, events.clone(), 2, now);
                assert!(quarantined.actions.is_empty());
                assert!(quarantined.llm_requests.is_empty());
                assert!(!quarantined.files.files().contains_key(MEMORY));
                assert!(state(quarantined.files.files())["pending"].is_null());
                continued = quarantined.files.files().clone();
                continued.insert(CLOCK_PATH.into(), original);
                // Full-ledger new IDs still Err; replay the retained ID here.
                if case <= 3 {
                    events.as_array_mut().unwrap().truncate(1);
                }
                let replay = run(continued, events, 3, executor + 2);
                assert!(replay.actions.is_empty());
                assert!(replay.llm_requests.is_empty());
                assert!(!replay.files.files().contains_key(MEMORY));
                continued = replay.files.files().clone();
            }
            let row = json!({"id":"4".repeat(32),"index":0,"sender":GATEWAY,
                "event":{"kind":"llm.reply","source":GATEWAY,"seq":1,"logical_time":2,"correlation_id":CORR,
                "payload":{"request_id":id,"status":"succeeded","output":{"text":"bounded answer"}}}});
            let mut bytes = serde_json::to_vec(&row).unwrap();
            bytes.push(b'\n');
            continued.insert("/data/inbox.jsonl".into(), hex::encode(bytes));
            let wake = json!({"kind":"runtime.inbox","source":EXEC,"seq":1,"logical_time":2,"correlation_id":CORR,
                "payload":{"index":0,"id":"4".repeat(32)}});
            let mut events = vec![wake];
            if case == 0 {
                pressure(&mut continued, 128);
                events.push(assignment(129, origin + 100, "ask"));
            }
            let now = executor + if case == 1 { 100 } else { 3 };
            let completed = run(continued, json!(events), 4, now);
            assert_eq!(completed.actions.len(), usize::from(case == 0));
            if case == 0 {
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
        let events = json!([
            assignment(2, origin + 200, "remember"),
            assignment(3, origin + 200, "ask")
        ]);
        let expired = run(ask.files.files().clone(), events, 2, executor + 100);
        assert_eq!(expired.actions.len(), 1);
        assert_eq!(expired.llm_requests.len(), 1);
        assert_eq!(expired.timers[0]["at"], executor + 200);
        assert_eq!(ledger_len(expired.files.files()), 3);
        // No pending work, then two missing-map deliveries under capacity pressure.
        for count in [0, 127] {
            let mut files = second.files.files().clone();
            pressure(&mut files, count);
            let original = files.remove(CLOCK_PATH).unwrap();
            let mut events = json!([
                assignment(128, origin + 100, "remember"),
                assignment(129, origin + 100, "ask")
            ]);
            let refused = run(files, events.clone(), 3, executor + 2);
            assert!(refused.actions.is_empty());
            assert!(refused.llm_requests.is_empty());
            assert_eq!(refused.files.files()[MEMORY], second.files.files()[MEMORY]);
            let mut restored = refused.files.files().clone();
            restored.insert(CLOCK_PATH.into(), original);
            if count == 127 {
                events.as_array_mut().unwrap().truncate(1);
            }
            let replay = run(restored, events, 4, executor + 3);
            assert!(replay.actions.is_empty());
            assert!(replay.llm_requests.is_empty());
            assert_eq!(replay.files.files()[MEMORY], second.files.files()[MEMORY]);
        }
    }
}

#[test]
#[ignore = "requires COGLET_FAST_LOOP_WORK_WASM from this checkout; synthetic projections, real WAMR"]
fn compiled_work_guest_request_bound_successors_and_no_legacy_fallback() {
    use coglet_types::work_clock::{PROJECTION_PATH, RequestClock, RequestClocks};
    let code = std::fs::read(
        std::env::var_os("COGLET_FAST_LOOP_WORK_WASM").expect("explicit compiled guest required"),
    )
    .unwrap();
    for (origin, local) in [
        (378_159_776_647, 105_118_250_710),
        (105_118_250_710, 378_159_776_647),
    ] {
        let mut files = files(&code, origin, local);
        let a = assignment(1, origin + 100, "remember");
        let mapping: ClockMapping =
            serde_json::from_slice(&hex::decode(&files[CLOCK_PATH]).unwrap()).unwrap();
        let mut table = RequestClocks::default();
        table.requests.insert(
            format!("{:032x}", 1),
            RequestClock {
                body: a["payload"].clone(),
                correlation: CORR.into(),
                mapping: mapping.clone(),
            },
        );
        put(
            &mut files,
            PROJECTION_PATH,
            &serde_json::to_value(&table).unwrap(),
        );
        let first = execute(&code, files, json!([a]), 1, local);
        assert_eq!(first.actions.len(), 1);
        assert_eq!(first.actions[0]["deadline"], local + 100);
        let b = assignment(2, origin + 300, "recall");
        let mut changed = mapping.clone();
        changed.origin_sample += 200;
        changed.executor_before += 200;
        changed.executor_after += 200;
        changed.valid_until += 200;
        changed.peer_epoch = "4".repeat(32);
        table.requests.insert(
            format!("{:032x}", 2),
            RequestClock {
                body: b["payload"].clone(),
                correlation: CORR.into(),
                mapping: changed,
            },
        );
        let mut files = first.files.files().clone();
        put(
            &mut files,
            PROJECTION_PATH,
            &serde_json::to_value(&table).unwrap(),
        );
        let second = execute(
            &code,
            files,
            json!([assignment(1, origin + 100, "remember"), b]),
            2,
            local + 200,
        );
        assert_eq!(second.actions.len(), 1);
        assert_eq!(second.actions[0]["deadline"], local + 300);
        for field in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ] {
            assert_eq!(second.actions[0]["args"][field], b["payload"][field]);
        }
        assert!(
            second.actions[0]["args"]["summary"]
                .as_str()
                .unwrap()
                .contains("synthetic cobalt key")
        );
        assert_eq!(second.actions[0]["correlation_id"], CORR);
        // Successors cannot borrow a valid legacy mapping after the protected
        // projection is removed or substituted. The original memory stays exact.
        for bad in [
            None,
            Some(json!({"requests":{}})),
            Some(
                json!({"requests":{format!("{:032x}",3):serde_json::to_value(table.requests.values().next().unwrap()).unwrap()}}),
            ),
        ] {
            let mut files = second.files.files().clone();
            files.remove(PROJECTION_PATH);
            if let Some(value) = bad {
                put(&mut files, PROJECTION_PATH, &value);
            }
            let refused = execute(
                &code,
                files,
                json!([assignment(3, origin + 300, "remember")]),
                3,
                local + 201,
            );
            assert!(refused.actions.is_empty());
            assert!(refused.llm_requests.is_empty());
            assert_eq!(refused.files.files()[MEMORY], second.files.files()[MEMORY]);
        }
        let mut files = first.files.files().clone();
        let mut bad = table.clone();
        bad.requests.get_mut(&format!("{:032x}", 2)).unwrap().body["text"] =
            json!("changed question");
        put(
            &mut files,
            PROJECTION_PATH,
            &serde_json::to_value(bad).unwrap(),
        );
        let refused = execute(&code, files, json!([b.clone()]), 2, local + 200);
        assert!(refused.actions.is_empty());
        // Real SDK asynchronous completion, with request-specific mapping retained
        // across fresh native guest instantiation and unrelated successor rows.
        let ask = assignment(3, origin + 500, "ask");
        let mut m = mapping.clone();
        m.origin_sample += 400;
        m.executor_before += 400;
        m.executor_after += 400;
        m.valid_until += 400;
        table.requests.insert(
            format!("{:032x}", 3),
            RequestClock {
                body: ask["payload"].clone(),
                correlation: CORR.into(),
                mapping: m,
            },
        );
        let mut files = second.files.files().clone();
        put(
            &mut files,
            PROJECTION_PATH,
            &serde_json::to_value(&table).unwrap(),
        );
        let pending = execute(&code, files, json!([ask]), 3, local + 400);
        assert_eq!(pending.llm_requests.len(), 1);
        assert_eq!(pending.timers[0]["at"], local + 500);
        let request = pending.llm_requests[0]["id"].clone();
        for case in 0..4 {
            let mut files = pending.files.files().clone();
            let mut changed = table.clone();
            if case == 1 {
                changed
                    .requests
                    .get_mut(&format!("{:032x}", 3))
                    .unwrap()
                    .mapping
                    .peer_epoch = "5".repeat(32);
            }
            if case == 2 {
                changed.requests.remove(&format!("{:032x}", 3));
            }
            put(
                &mut files,
                PROJECTION_PATH,
                &serde_json::to_value(&changed).unwrap(),
            );
            let row = json!({"id":"4".repeat(32),"index":0,"sender":GATEWAY,
                "event":{"kind":"llm.reply","source":GATEWAY,"seq":1,"logical_time":2,"correlation_id":CORR,
                "payload":{"request_id":request,"status":"succeeded","output":{"text":"bound native answer"}}}});
            let mut raw = serde_json::to_vec(&row).unwrap();
            raw.push(b'\n');
            files.insert("/data/inbox.jsonl".into(), hex::encode(raw));
            let wake = json!({"kind":"runtime.inbox","source":EXEC,"seq":1,"logical_time":2,"correlation_id":CORR,
                "payload":{"index":0,"id":"4".repeat(32)}});
            let completed = execute(
                &code,
                files,
                json!([wake]),
                4,
                if case == 3 { local + 500 } else { local + 401 },
            );
            assert_eq!(completed.actions.len(), usize::from(case == 0));
            if case == 0 {
                assert_eq!(
                    completed.actions[0]["args"]["summary"],
                    "bound native answer"
                );
                assert_eq!(completed.actions[0]["args"]["deadline"], origin + 500);
                assert_eq!(completed.actions[0]["deadline"], local + 500);
            }
        }
        // Exact local expiry is an independent fence, even with valid binding.
        let mut files = first.files.files().clone();
        put(
            &mut files,
            PROJECTION_PATH,
            &serde_json::to_value(&table).unwrap(),
        );
        let expired = execute(&code, files, json!([b]), 2, local + 300);
        assert!(expired.actions.is_empty());
    }
}
