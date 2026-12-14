//! Synthetic host tests exercise the real guest/SDK ABI. No test provider ships
//! in production; these do not claim daemon installation or live authorization.
use coglet_fast_loop_work::{
    CATALOG_SHA256, CLOCK_PATH, CONFIG_PATH, ClockMapping, Config, STATE_PATH, wake,
};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const EXEC: &str = "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ROUTER: &str = "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const GATEWAY: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const STRANGER: &str = "hub:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const CORR: &str = "0123456789abcdef0123456789abcdef";
const LOOP: &str = "/data/fast-loop-ask.json";
#[path = "support/request_clocks.rs"]
mod request_clocks;
#[derive(Clone, Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    llms: Vec<Value>,
    actions: Vec<Value>,
    timers: Vec<Value>,
    deny_llm: bool,
    deny_emit: bool,
}
impl Host for Sim {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        let rule = match op {
            Operation::Llm => "abi::llm-request",
            Operation::Emit => "common::action",
            Operation::Timer => "abi::timer-request",
            _ => panic!(),
        };
        let value = coglet_types::decode_typed(rule, bytes).unwrap();
        match op {
            Operation::Llm if self.deny_llm => return 2,
            Operation::Emit if self.deny_emit => return 2,
            Operation::Llm => self.llms.push(value),
            Operation::Emit => self.actions.push(value),
            Operation::Timer => self.timers.push(value),
            _ => panic!(),
        }
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        let offset = usize::try_from(offset).map_err(|_| HostError::InvalidArgument)?;
        Ok(self.files.get(p).map(|bytes| {
            bytes
                .get(offset..)
                .unwrap_or_default()
                .iter()
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
fn config() -> Config {
    Config {
        catalog_sha256: CATALOG_SHA256.into(),
        router_source: ROUTER.into(),
        owner: OWNER.into(),
        executor: EXEC.into(),
        llm_sender: GATEWAY.into(),
        route: "reasoning".into(),
    }
}
fn sim() -> Sim {
    let mut s = Sim::default();
    s.files
        .insert(CONFIG_PATH.into(), serde_json::to_vec(&config()).unwrap());
    s.files.insert(
        CLOCK_PATH.into(),
        serde_json::to_vec(&mapping(1, 1)).unwrap(),
    );
    s
}
fn mapping(origin: u64, executor: u64) -> ClockMapping {
    ClockMapping {
        origin_router: GATEWAY.into(),
        executor_router: STRANGER.into(),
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
        valid_until: executor.checked_add(30_000_000).unwrap(),
    }
}
fn assign(n: u64) -> Event {
    serde_json::from_value(json!({"kind":"intent.assign","source":ROUTER,"seq":n,"logical_time":1,"correlation_id":CORR,
        "payload":{"request":format!("{n:032x}"),"owner":OWNER,"executor":EXEC,"turn":"11111111111111111111111111111111","call":format!("{n:032x}"),"epoch":1,"deadline":100,"kind":"ask","text":"what is the answer?"}})).unwrap()
}
fn run(s: &mut Sim, step: u64, now: u64, events: &[Event]) -> Result<(), HostError> {
    wake(&mut Context::new(s, step, now, 42), events)
}
fn inbox(s: &mut Sim, sender: &str, id: &str, status: &str, output: Value) -> Event {
    let bytes = s.files.entry("/data/inbox.jsonl".into()).or_default();
    let index = bytes.iter().filter(|&&b| b == b'\n').count() as u64;
    let payload = if status == "succeeded" {
        json!({"request_id":id,"status":status,"output":output})
    } else {
        json!({"request_id":id,"status":status,"error":{"code":"unavailable","message":"test failure","retryable":false}})
    };
    let row = json!({"id":format!("{:032x}",index+10),"index":index,"sender":sender,
        "event":{"kind":"llm.reply","source":sender,"seq":index+1,"logical_time":2,"correlation_id":CORR,"payload":payload}});
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    serde_json::from_value(json!({"kind":"runtime.inbox","source":EXEC,"seq":index+1,"logical_time":2,"correlation_id":CORR,"payload":{"index":index,"id":format!("{:032x}",index+10)}})).unwrap()
}
#[test]
fn quarantine_commits_before_fallible_batch_and_cannot_revive_after_restore() {
    for changed in [false, true] {
        let mut s = sim();
        let id = accepted(&mut s);
        let mut state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
        state["ledger"] = json!((1..=128).map(|n| format!("{n:032x}")).collect::<Vec<_>>());
        s.files
            .insert(STATE_PATH.into(), serde_json::to_vec(&state).unwrap());
        let original = s.files.remove(CLOCK_PATH).unwrap();
        if changed {
            let mut map: Value = serde_json::from_slice(&original).unwrap();
            map["peer_epoch"] = json!("4".repeat(32));
            s.files
                .insert(CLOCK_PATH.into(), serde_json::to_vec(&map).unwrap());
        }
        // Model the real runtime's rollback of all guest state and imports on
        // wake failure. A direct, immediately-mutating Host masks this bug.
        let snapshot = s.clone();
        let result = run(&mut s, 2, 2, &[assign(129)]);
        if result.is_err() {
            s = snapshot;
        }
        assert_eq!(result, Ok(()));
        let quarantined: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
        assert!(quarantined["pending"].is_null());
        assert_eq!(quarantined["ledger"].as_array().unwrap().len(), 128);
        s.files.insert(CLOCK_PATH.into(), original);
        let reply = inbox(
            &mut s,
            GATEWAY,
            &id,
            "succeeded",
            json!({"text":"late restored"}),
        );
        run(&mut s, 3, 3, &[reply]).unwrap();
        assert!(s.actions.is_empty());
        assert_eq!(s.llms.len(), 1);
    }
}
fn accepted(s: &mut Sim) -> String {
    run(s, 1, 1, &[assign(1)]).unwrap();
    s.llms[0]["id"].as_str().unwrap().into()
}
#[test]
fn actual_sdk_gateway_request_and_single_correlated_completion() {
    let mut s = sim();
    let id = accepted(&mut s);
    assert_eq!(s.llms.len(), 1);
    assert!(s.actions.is_empty());
    assert_eq!(s.llms[0]["model"], "reasoning");
    assert_eq!(s.llms[0]["input"]["prompt"], "what is the answer?");
    assert_eq!(s.llms[0]["correlation_id"], CORR);
    assert_eq!(s.timers[0]["at"], 100);
    let e = inbox(
        &mut s,
        GATEWAY,
        &id,
        "succeeded",
        json!({"text":"The answer.","input_tokens":5,"output_tokens":3,"cached_tokens":4}),
    );
    run(&mut s, 2, 2, &[e]).unwrap();
    assert_eq!(s.actions.len(), 1);
    let a = &s.actions[0];
    assert_eq!(a["capability"], "intent.complete");
    assert_eq!(a["coglet"], EXEC);
    assert_eq!(a["correlation_id"], CORR);
    for field in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
    ] {
        let expected: Value = serde_json::to_value(assign(1)).unwrap();
        assert_eq!(a["args"][field], expected["payload"][field]);
    }
    assert_eq!(a["args"]["status"], "succeeded");
    assert_eq!(a["args"]["summary"], "The answer.");
    let e = inbox(
        &mut s,
        GATEWAY,
        &id,
        "succeeded",
        json!({"text":"duplicate"}),
    );
    run(&mut s, 3, 3, &[e, assign(1)]).unwrap();
    assert_eq!(s.actions.len(), 1);
    assert_eq!(s.llms.len(), 1);
    let state = String::from_utf8(s.files[STATE_PATH].clone()).unwrap();
    assert!(!state.contains("what is"));
    assert!(!state.contains("The answer"));
    assert!(
        !String::from_utf8(s.files[LOOP].clone())
            .unwrap()
            .contains("The answer")
    );
}
#[test]
fn rejects_wrong_source_owner_executor_kind_and_closed_schema() {
    for case in 0..9 {
        let mut s = sim();
        let mut e = assign(1);
        match case {
            0 => e.source = STRANGER.into(),
            1 => {
                e.payload
                    .insert("owner".into(), coglet_types::Value::Text(EXEC.into()));
            }
            2 => {
                e.payload
                    .insert("executor".into(), coglet_types::Value::Text(OWNER.into()));
            }
            3 => {
                e.payload
                    .insert("kind".into(), coglet_types::Value::Text("do".into()));
            }
            4 => {
                e.payload
                    .insert("extra".into(), coglet_types::Value::Bool(true));
            }
            5 => {
                e.payload.insert(
                    "request".into(),
                    coglet_types::Value::Text(format!("{}\n", "1".repeat(32))),
                );
            }
            6 => {
                e.payload
                    .insert("epoch".into(), coglet_types::Value::Integer(0.into()));
            }
            7 => {
                e.payload
                    .insert("text".into(), coglet_types::Value::Text("é".repeat(2049)));
            }
            _ => e.correlation_id.push('\n'),
        }
        run(&mut s, 1, 1, &[e]).unwrap();
        assert!(s.llms.is_empty(), "case {case}");
        assert!(s.actions.is_empty());
    }
}
#[test]
fn expired_binding_and_late_reply_never_dispatch_or_disclose() {
    let mut s = sim();
    run(&mut s, 1, 100, &[assign(1)]).unwrap();
    assert!(s.llms.is_empty());
    let mut s = sim();
    let id = accepted(&mut s);
    let e = inbox(
        &mut s,
        GATEWAY,
        &id,
        "succeeded",
        json!({"text":"late private answer"}),
    );
    run(&mut s, 2, 100, &[e, assign(1)]).unwrap();
    assert!(s.actions.is_empty());
    assert_eq!(s.llms.len(), 1);
    assert_eq!(
        serde_json::from_slice::<Value>(&s.files[STATE_PATH]).unwrap()["pending"],
        Value::Null
    );
}
#[test]
fn foreign_gateway_wrong_request_and_duplicate_assignment_cannot_complete() {
    let mut s = sim();
    let id = accepted(&mut s);
    let e = inbox(&mut s, STRANGER, &id, "succeeded", json!({"text":"forged"}));
    run(&mut s, 2, 2, &[e, assign(1)]).unwrap();
    let e = inbox(
        &mut s,
        GATEWAY,
        &"f".repeat(32),
        "succeeded",
        json!({"text":"wrong id"}),
    );
    run(&mut s, 3, 3, &[e]).unwrap();
    assert!(s.actions.is_empty());
    assert_eq!(s.llms.len(), 1);
    let e = inbox(
        &mut s,
        GATEWAY,
        &id,
        "succeeded",
        json!({"text":"real answer"}),
    );
    run(&mut s, 4, 4, &[e]).unwrap();
    assert_eq!(s.actions.len(), 1);
}
#[test]
fn provider_failure_and_invalid_answer_are_not_success() {
    for (status, output, code) in [
        ("failed", Value::Null, "unavailable"),
        (
            "succeeded",
            json!({"text":"x","command":"act"}),
            "invalid_argument",
        ),
        (
            "succeeded",
            json!({"text":"é".repeat(2049)}),
            "invalid_argument",
        ),
    ] {
        let mut s = sim();
        let id = accepted(&mut s);
        let e = inbox(&mut s, GATEWAY, &id, status, output);
        run(&mut s, 2, 2, &[e]).unwrap();
        assert_eq!(s.actions.len(), 1);
        assert_eq!(s.actions[0]["args"]["status"], "failed");
        assert_eq!(s.actions[0]["args"]["error"]["code"], code);
    }
}
#[test]
fn host_denial_remains_denial_and_busy_work_is_finite() {
    let mut s = sim();
    s.deny_llm = true;
    run(&mut s, 1, 1, &[assign(1)]).unwrap();
    assert!(s.llms.is_empty());
    assert_eq!(s.actions[0]["args"]["error"]["code"], "unavailable");
    run(&mut s, 2, 2, &[assign(1)]).unwrap();
    assert_eq!(s.actions.len(), 1);
    let mut s = sim();
    accepted(&mut s);
    run(&mut s, 2, 2, &[assign(2)]).unwrap();
    assert_eq!(s.llms.len(), 1);
    assert_eq!(s.actions[0]["args"]["error"]["code"], "resource_exhausted");
    let mut s = sim();
    let id = accepted(&mut s);
    s.deny_emit = true;
    let e = inbox(&mut s, GATEWAY, &id, "succeeded", json!({"text":"answer"}));
    assert_eq!(run(&mut s, 2, 2, &[e]), Err(HostError::PermissionDenied));
    assert!(s.actions.is_empty());
    // Real runtime rolls back the whole step on failure; this host does not model rollback.
}
#[test]
fn config_removal_fences_pending_and_replacement_cannot_rebind() {
    let mut s = sim();
    let id = accepted(&mut s);
    let raw = s.files.remove(CONFIG_PATH).unwrap();
    run(&mut s, 2, 2, &[]).unwrap();
    s.files.insert(CONFIG_PATH.into(), raw);
    let e = inbox(&mut s, GATEWAY, &id, "succeeded", json!({"text":"stale"}));
    run(&mut s, 3, 3, &[e, assign(1)]).unwrap();
    assert!(s.actions.is_empty());
    assert_eq!(s.llms.len(), 1);
    let mut c = config();
    c.route = "changed".into();
    s.files
        .insert(CONFIG_PATH.into(), serde_json::to_vec(&c).unwrap());
    assert_eq!(run(&mut s, 4, 4, &[]), Err(HostError::PermissionDenied));
}
#[test]
fn missing_bad_or_wildcard_config_fails_closed() {
    let mut s = Sim::default();
    run(&mut s, 1, 1, &[assign(1)]).unwrap();
    assert!(s.llms.is_empty());
    for field in [
        "catalog_sha256",
        "router_source",
        "owner",
        "executor",
        "llm_sender",
    ] {
        let mut s = sim();
        let mut c = serde_json::to_value(config()).unwrap();
        c[field] = json!("*");
        s.files
            .insert(CONFIG_PATH.into(), serde_json::to_vec(&c).unwrap());
        assert_eq!(
            run(&mut s, 1, 1, &[assign(1)]),
            Err(HostError::InvalidArgument)
        );
        assert!(s.llms.is_empty());
    }
}
#[test]
fn ledger_does_not_evict_and_private_observations_cannot_bypass_admission() {
    let mut s = sim();
    let mut e = assign(1);
    e.kind = "fast_loop.authorized_ask".into();
    run(&mut s, 1, 1, &[e]).unwrap();
    assert!(s.llms.is_empty());
    s.deny_llm = true;
    for i in 1..=128 {
        run(&mut s, i + 1, 1, &[assign(i)]).unwrap();
    }
    assert_eq!(s.actions.len(), 128);
    assert_eq!(
        run(&mut s, 130, 1, &[assign(129)]),
        Err(HostError::ResourceExhausted)
    );
    run(&mut s, 131, 1, &[assign(1)]).unwrap();
    assert_eq!(s.actions.len(), 128);
}
#[test]
fn remember_and_recall_persist_across_steps_and_query_seed() {
    use coglet_fast_loop_work::{MEMORY_STATE_PATH, SEED_PATH};
    use coglet_memory::index::{INDEX_VERSION, Index, IndexedRecord, Origin, Provenance};

    let seed = Index::build(
        INDEX_VERSION,
        vec![
            IndexedRecord {
                id: "brain:mug".into(),
                text: "favorite ceramic mug is cobalt blue".into(),
                revision: 1,
                provenance: Provenance {
                    origin: Origin::Imported,
                    source_id: "daveey/brain".into(),
                    source_generation: 1,
                    owner_principal: OWNER.into(),
                    scope: "brain:notes".into(),
                },
            },
            IndexedRecord {
                id: "brain:foreign".into(),
                text: "cobalt secret belongs to another principal".into(),
                revision: 1,
                provenance: Provenance {
                    origin: Origin::Imported,
                    source_id: "other/brain".into(),
                    source_generation: 1,
                    owner_principal: format!("coglet:{}", "f".repeat(64)),
                    scope: "brain:notes".into(),
                },
            },
        ],
    )
    .unwrap();
    let mut s = sim();
    s.files.insert(SEED_PATH.into(), seed.encode().unwrap());

    let mut rem = assign(1);
    rem.payload
        .insert("kind".into(), coglet_types::Value::Text("remember".into()));
    rem.payload.insert(
        "text".into(),
        coglet_types::Value::Text("spare studio key is under the terracotta pot".into()),
    );
    run(&mut s, 1, 1, &[rem]).unwrap();
    assert_eq!(s.actions.len(), 1);
    assert_eq!(s.actions[0]["args"]["status"], "succeeded");
    assert!(s.files.contains_key(MEMORY_STATE_PATH));
    assert!(s.llms.is_empty());

    let mut rec1 = assign(2);
    rec1.payload
        .insert("kind".into(), coglet_types::Value::Text("recall".into()));
    rec1.payload.insert(
        "text".into(),
        coglet_types::Value::Text("terracotta key".into()),
    );
    run(&mut s, 2, 1, &[rec1]).unwrap();
    assert_eq!(s.actions.len(), 2);
    assert_eq!(s.actions[1]["args"]["status"], "succeeded");
    let summary1 = s.actions[1]["args"]["summary"].as_str().unwrap();
    assert!(summary1.contains("terracotta pot"), "{summary1}");

    let mut rec2 = assign(3);
    rec2.payload
        .insert("kind".into(), coglet_types::Value::Text("recall".into()));
    rec2.payload.insert(
        "text".into(),
        coglet_types::Value::Text("cobalt mug".into()),
    );
    run(&mut s, 3, 1, &[rec2]).unwrap();
    assert_eq!(s.actions.len(), 3);
    assert_eq!(s.actions[2]["args"]["status"], "succeeded");
    let summary2 = s.actions[2]["args"]["summary"].as_str().unwrap();
    assert!(summary2.contains("brain:mug"), "{summary2}");
    assert!(!summary2.contains("brain:foreign"), "{summary2}");
    assert!(s.llms.is_empty());
}

use coglet_fast_loop_work::MEMORY_STATE_PATH as MEMORY;
fn put(s: &mut Sim, path: &str, value: &impl serde::Serialize) {
    s.files
        .insert(path.into(), serde_json::to_vec(value).unwrap());
}
fn answer(s: &mut Sim, id: &str, text: &str) -> Event {
    inbox(s, GATEWAY, id, "succeeded", json!({"text":text}))
}
fn mapped_sim(origin: u64, executor: u64) -> Sim {
    let mut s = sim();
    put(&mut s, CLOCK_PATH, &mapping(origin, executor));
    s
}
fn mapped_assign(n: u64, origin_deadline: u64, kind: &str) -> Event {
    let mut e = assign(n);
    e.payload.insert(
        "deadline".into(),
        coglet_types::Value::Integer(origin_deadline.into()),
    );
    e.payload
        .insert("kind".into(), coglet_types::Value::Text(kind.into()));
    e
}
fn assert_tuple(a: &Value, e: &Event) {
    let e = serde_json::to_value(e).unwrap();
    for field in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
    ] {
        assert_eq!(a["args"][field], e["payload"][field], "{field}");
    }
    assert_eq!(a["correlation_id"], e["correlation_id"]);
}
#[test]
fn unequal_clocks_in_both_signs_keep_origin_tuple_and_local_action_timer() {
    for (origin, executor) in [
        (378_159_776_647, 105_118_250_710),
        (105_118_250_710, 378_159_776_647),
    ] {
        let e = mapped_assign(128, origin + 100, "ask");
        let mut s = mapped_sim(origin, executor);
        run(&mut s, 1, executor, std::slice::from_ref(&e)).unwrap();
        assert_eq!(s.llms.len(), 1);
        assert_eq!(s.timers[0]["at"], executor + 100);
        let id = s.llms[0]["id"].as_str().unwrap().to_owned();
        let reply = answer(&mut s, &id, "real test answer");
        let mut state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
        state["ledger"] = json!((1..=128).map(|n| format!("{n:032x}")).collect::<Vec<_>>());
        put(&mut s, STATE_PATH, &state);
        let snapshot = s.clone();
        let extra = mapped_assign(129, origin + 100, "ask");
        let result = run(&mut s, 2, executor + 1, &[reply.clone(), extra]);
        if result.is_err() {
            s = snapshot;
        }
        assert_eq!(result, Ok(()));
        run(&mut s, 3, executor + 2, &[reply]).unwrap();
        assert_eq!(s.llms.len(), 1);
        assert_eq!(s.actions.len(), 1);
        assert_tuple(&s.actions[0], &e);
        assert_eq!(s.actions[0]["deadline"], executor + 100);
        assert_eq!(s.actions[0]["args"]["status"], "succeeded");
    }
}
#[test]
fn unequal_clocks_memory_effect_and_recall_keep_original_deadline() {
    for (origin, executor) in [(400_000_000, 1_000), (1_000, 400_000_000)] {
        let mut s = mapped_sim(origin, executor);
        let e = mapped_assign(1, origin + 100, "remember");
        run(&mut s, 1, executor, std::slice::from_ref(&e)).unwrap();
        assert!(s.files.contains_key(MEMORY));
        assert_tuple(&s.actions[0], &e);
        assert_eq!(s.actions[0]["deadline"], executor + 100);
        let rec = mapped_assign(2, origin + 100, "recall");
        run(&mut s, 2, executor + 1, std::slice::from_ref(&rec)).unwrap();
        assert_tuple(&s.actions[1], &rec);
        assert_eq!(s.actions[1]["args"]["status"], "succeeded");
    }
}
#[test]
fn missing_mapping_and_expired_or_overlong_projection_have_no_effects() {
    for case in 0..7 {
        let mut s = mapped_sim(400_000_000, 1_000);
        let mut e = mapped_assign(1, 400_000_100, "remember");
        let mut now = 1_000;
        match case {
            0 => {
                s.files.remove(CLOCK_PATH);
            }
            1 => now = 1_100,
            2 => now = 999,
            3 => e = mapped_assign(1, 430_000_001, "remember"),
            4 => e = mapped_assign(1, 399_999_999, "remember"),
            5 => now = 30_001_000,
            _ => {
                e.payload
                    .insert("epoch".into(), coglet_types::Value::Integer(2.into()));
            }
        }
        run(&mut s, 1, now, &[e]).unwrap();
        assert!(s.actions.is_empty(), "case {case}");
        assert!(s.llms.is_empty());
        assert!(s.timers.is_empty());
        assert!(!s.files.contains_key(MEMORY));
    }
}
#[test]
fn mapping_change_removal_and_legacy_pending_cannot_rebind_late_reply_after_restart() {
    for case in 0..5 {
        let mut s = mapped_sim(400_000_000, 1_000);
        run(&mut s, 1, 1_000, &[mapped_assign(1, 400_000_100, "ask")]).unwrap();
        let id = s.llms[0]["id"].as_str().unwrap().to_owned();
        let mut m = mapping(400_000_000, 1_000);
        match case {
            0 => m.peer_epoch = "4".repeat(32),
            1 => m.origin_anchor = "5".repeat(64),
            2 => m.executor_anchor = "6".repeat(64),
            3 => {
                s.files.remove(CLOCK_PATH);
            }
            _ => {
                let mut state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
                state["pending"]
                    .as_object_mut()
                    .unwrap()
                    .remove("execution");
                put(&mut s, STATE_PATH, &state);
            }
        }
        if case < 3 {
            put(&mut s, CLOCK_PATH, &m);
        }
        // Context/guest engine are newly constructed each run; only files survive.
        let reply = answer(&mut s, &id, "must not escape");
        run(&mut s, 2, 1_001, &[reply]).unwrap();
        put(&mut s, CLOCK_PATH, &mapping(400_000_000, 1_000));
        run(&mut s, 3, 1_002, &[mapped_assign(1, 400_000_100, "ask")]).unwrap();
        assert!(s.actions.is_empty(), "case {case}");
        assert_eq!(s.llms.len(), 1);
        let state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
        assert!(state["pending"].is_null());
        assert_eq!(state["ledger"].as_array().unwrap().len(), 1);
    }
}
#[test]
fn unequal_clocks_exact_expiry_and_late_reply_never_export() {
    for (origin, executor) in [(400_000_000, 1_000), (1_000, 400_000_000)] {
        for late in [100, 101] {
            let mut s = mapped_sim(origin, executor);
            let event = mapped_assign(1, origin + 100, "ask");
            run(&mut s, 1, executor, &[event]).unwrap();
            let id = s.llms[0]["id"].as_str().unwrap().to_owned();
            let reply = answer(&mut s, &id, "late answer");
            run(&mut s, 2, executor + late, &[reply]).unwrap();
            assert!(s.actions.is_empty());
            assert_eq!(s.llms.len(), 1);
        }
    }
}
#[test]
fn mapping_uncertainty_shortens_expiry_and_rollback_refuses() {
    let mut s = mapped_sim(400_000_000, 1_000);
    let mut m = mapping(400_000_000, 1_000);
    m.executor_after = 1_020;
    m.valid_until = 1_080;
    put(&mut s, CLOCK_PATH, &m);
    run(&mut s, 1, 1_020, &[mapped_assign(1, 400_000_100, "ask")]).unwrap();
    assert_eq!(s.timers[0]["at"], 1_080);
    run(&mut s, 2, 1_019, &[]).unwrap();
    let id = s.llms[0]["id"].as_str().unwrap().to_owned();
    let reply = answer(&mut s, &id, "in bounds");
    run(&mut s, 3, 1_079, &[reply]).unwrap();
    assert!(s.actions.is_empty());
    let state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
    assert!(state["pending"].is_null());
    assert_eq!(state["last_time"], 1_079);
}
#[test]
fn wrong_mapping_principals_and_checked_overflow_fail_closed() {
    for case in 0..7 {
        let mut s = mapped_sim(400_000_000, 1_000);
        let mut m = mapping(400_000_000, 1_000);
        let mut e = mapped_assign(1, 400_000_100, "remember");
        let mut now = 1_000;
        match case {
            0 => m.owner = format!("coglet:{}", "f".repeat(64)),
            1 => m.executor = format!("coglet:{}", "f".repeat(64)),
            2 => m.origin_anchor = "*".into(),
            3 => m.executor_before = 1_002,
            4 => m.valid_until = 30_001_001,
            5 => {
                m.executor_before = u64::MAX - 10;
                m.executor_after = u64::MAX - 10;
                m.valid_until = u64::MAX;
                now = u64::MAX - 10;
            }
            _ => e = mapped_assign(1, u64::MAX, "remember"),
        }
        put(&mut s, CLOCK_PATH, &m);
        run(&mut s, 1, now, &[e]).unwrap();
        assert!(s.actions.is_empty(), "case {case}");
        assert!(!s.files.contains_key(MEMORY));
    }
}
#[test]
fn malformed_mapping_quarantine_commits_before_valid_file_restoration() {
    for bad in [b"not-json".to_vec(), vec![b' '; 4097], b"{}".to_vec()] {
        let mut s = mapped_sim(400_000_000, 1_000);
        run(&mut s, 1, 1_000, &[mapped_assign(1, 400_000_100, "ask")]).unwrap();
        let id = s.llms[0]["id"].as_str().unwrap().to_owned();
        let original = s.files.insert(CLOCK_PATH.into(), bad).unwrap();
        run(&mut s, 2, 1_001, &[]).unwrap();
        let state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
        assert!(state["pending"].is_null(), "quarantine must commit");
        s.files.insert(CLOCK_PATH.into(), original);
        let reply = answer(&mut s, &id, "never revive");
        run(
            &mut s,
            3,
            1_002,
            &[reply, mapped_assign(1, 400_000_100, "ask")],
        )
        .unwrap();
        assert!(s.actions.is_empty());
        assert_eq!(s.llms.len(), 1);
    }
}

#[test]
fn whole_batch_expiry_and_quarantine_preserve_admission_and_replay_fences() {
    for (origin, local) in [(400_000_000, 1_000), (1_000, 400_000_000)] {
        for case in 0..5 {
            let mut s = mapped_sim(origin, local);
            if case != 0 {
                run(&mut s, 1, local, &[mapped_assign(1, origin + 10, "ask")]).unwrap();
            }
            let original = s.files[CLOCK_PATH].clone();
            match case {
                0 | 1 => {
                    s.files.remove(CLOCK_PATH);
                }
                2 => {
                    let mut map = mapping(origin, local);
                    map.peer_epoch = "4".repeat(32);
                    put(&mut s, CLOCK_PATH, &map);
                }
                3 => {
                    run(&mut s, 2, local + 1, &[]).unwrap();
                }
                _ => {}
            }
            let now = if case == 4 { local + 10 } else { local };
            let batch = [
                mapped_assign(2, origin + 100, "remember"),
                mapped_assign(3, origin + 100, "ask"),
            ];
            run(&mut s, 3, now, &batch).unwrap();
            let state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
            let ledger = state["ledger"].as_array().unwrap();
            for n in [2, 3] {
                assert!(ledger.contains(&json!(format!("{n:032x}"))), "case {case}");
            }
            let llms = usize::from(case != 0) + usize::from(case == 4);
            assert_eq!(s.actions.len(), usize::from(case == 4));
            assert_eq!(s.llms.len(), llms);
            s.files.insert(CLOCK_PATH.into(), original);
            run(&mut s, 4, local + 11, &batch).unwrap();
            assert_eq!(s.actions.len(), usize::from(case == 4));
            assert_eq!(s.llms.len(), llms);
        }
    }
}
#[test]
fn unmapped_batch_refusal_survives_capacity_pressure_and_restoration() {
    for (origin, local) in [(400_000_000, 1_000), (1_000, 400_000_000)] {
        let mut s = mapped_sim(origin, local);
        run(&mut s, 1, local, &[]).unwrap();
        let mut state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
        state["ledger"] = json!((1..128).map(|n| format!("{n:032x}")).collect::<Vec<_>>());
        put(&mut s, STATE_PATH, &state);
        let original = s.files.remove(CLOCK_PATH).unwrap();
        let event = mapped_assign(128, origin + 100, "remember");
        let snapshot = s.clone();
        let result = run(
            &mut s,
            2,
            local + 1,
            &[event.clone(), mapped_assign(129, origin + 100, "ask")],
        );
        if result.is_err() {
            s = snapshot;
        }
        assert_eq!(result, Ok(()));
        s.files.insert(CLOCK_PATH.into(), original);
        run(&mut s, 3, local + 2, &[event]).unwrap();
        assert!(s.actions.is_empty());
        assert!(s.llms.is_empty());
        assert!(!s.files.contains_key(MEMORY));
        let state: Value = serde_json::from_slice(&s.files[STATE_PATH]).unwrap();
        assert_eq!(state["ledger"].as_array().unwrap().len(), 128);
    }
}

#[test]
fn invalid_cache_telemetry_fails_completion() {
    for output in [
        json!({"text":"The answer.","input_tokens":5,"output_tokens":3,"cached_tokens":6}),
        json!({"text":"The answer.","cached_tokens":4}),
    ] {
        let mut s = sim();
        let id = accepted(&mut s);
        let e = inbox(&mut s, GATEWAY, &id, "succeeded", output);
        run(&mut s, 2, 2, &[e]).unwrap();
        assert_eq!(s.actions[0]["args"]["status"], "failed");
    }
}
