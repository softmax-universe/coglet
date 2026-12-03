//! Synthetic host tests exercise the real guest/SDK ABI. No test provider ships
//! in production; these do not claim daemon installation or live authorization.
use coglet_fast_loop_work::{CATALOG_SHA256, CONFIG_PATH, Config, STATE_PATH, wake};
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
#[derive(Default)]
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
    s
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
        json!({"text":"The answer.","input_tokens":5,"output_tokens":3}),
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
