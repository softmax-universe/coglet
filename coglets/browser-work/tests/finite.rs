//! Guest state-machine tests only: mock Host, not authenticated runtime custody.
use coglet_browser_work::{CONFIG_PATH, STATE_PATH, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use coglet_types::{Value, browser_work::*};
use serde_json::json;
use std::collections::BTreeMap;
#[derive(Default, Clone)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, raw: &[u8]) -> i32 {
        match op {
            Operation::Emit => self.actions.push(
                coglet_types::decode("action", raw)
                    .unwrap()
                    .deserialized()
                    .unwrap(),
            ),
            Operation::Timer => (),
            _ => panic!("no model or logging allowed"),
        };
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
        assert!(limit <= 64 * 1024);
        Ok(self.files.get(p).map(|b| {
            b.get(usize::try_from(offset).unwrap()..)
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
fn val(j: serde_json::Value) -> Value {
    serde_json::from_str(&j.to_string()).unwrap()
}
fn event(kind: &str, source: &str, seq: u64, payload: serde_json::Value) -> Event {
    Event {
        kind: kind.into(),
        source: source.into(),
        seq,
        logical_time: 100,
        correlation_id: "d".repeat(32),
        payload: payload
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), val(v.clone())))
            .collect(),
    }
}
fn router() -> String {
    format!("surface:{}", "a".repeat(64))
}
fn browser() -> String {
    format!("surface:{}", "b".repeat(64))
}
fn setup() -> Memory {
    let mut m = Memory::default();
    m.files.insert(CONFIG_PATH.into(),serde_json::to_vec(&json!({"binding":{"role":ROLE,
        "browser_executor":format!("coglet:{}","e".repeat(64)),"wasm_sha256":"f".repeat(64),
        "browser_adapter":browser(),"intent_catalog_sha256":INTENT_PIN,"browser_catalog_sha256":BROWSER_PIN,"generation":1},
        "owner":format!("coglet:{}","c".repeat(64)),"router_source":router(),"origins":["https://example.com"]})).unwrap());
    m
}
#[test]
fn closed_configuration_refuses_positional_arrays_without_effects() {
    let mut m = setup();
    let v: serde_json::Value = serde_json::from_slice(&m.files[CONFIG_PATH]).unwrap();
    let positional = json!([v["binding"], v["router_source"], v["owner"], v["origins"]]);
    m.files
        .insert(CONFIG_PATH.into(), serde_json::to_vec(&positional).unwrap());
    assert!(matches!(
        run(&mut m, 1, 100, &[assign()]),
        Err(HostError::InvalidArgument)
    ));
    assert!(m.actions.is_empty());
}
fn assign() -> Event {
    event(
        "intent.assign",
        &router(),
        1,
        json!({"request":"1".repeat(32),"owner":format!("coglet:{}","c".repeat(64)),
        "executor":format!("coglet:{}","e".repeat(64)),"turn":"2".repeat(32),"call":"3".repeat(32),
        "epoch":5,"deadline":1000,"kind":"do","app":"browser","text":"open https://example.com/"}),
    )
}
fn run(m: &mut Memory, step: u64, now: u64, es: &[Event]) -> Result<(), HostError> {
    let mut overlay = m.clone();
    wake(&mut Context::new(&mut overlay, step, now, 42), es)?;
    *m = overlay;
    Ok(())
}
fn receipt(
    m: &mut Memory,
    action: &Action,
    status: &str,
    result: serde_json::Value,
    index: u64,
) -> Event {
    let mut p = json!({"id":action.id,"correlation_id":action.correlation_id,"status":status,"result":result});
    if status == "failed" {
        p.as_object_mut().unwrap().remove("result");
        p["error"] = json!({"code":"unavailable","message":"private https://secret.example/", "retryable":true,"details":{"effect":"unknown"}});
    }
    let e = event("action.outcome", &browser(), index + 1, p);
    let line = json!({"id":format!("{index:032x}"),"index":index,"sender":browser(),"event":e});
    let raw = m.files.entry("/data/inbox.jsonl".into()).or_default();
    raw.extend(serde_json::to_vec(&line).unwrap());
    raw.push(b'\n');
    event(
        "runtime.inbox",
        &format!("coglet:{}", "e".repeat(64)),
        index + 1,
        json!({"index":index,"id":format!("{index:032x}")}),
    )
}
fn opened() -> serde_json::Value {
    json!({"tab_id":8,"nav_seq":1,"url":"https://example.com/","title":"private page title","nodes":[],"truncated":false})
}
#[test]
fn finite_open_keep_complete_and_no_page_material_in_guest_state_or_completion() {
    let mut m = setup();
    let a = assign();
    run(&mut m, 1, 100, std::slice::from_ref(&a)).unwrap();
    assert_eq!(m.actions.len(), 1);
    assert_eq!(m.actions[0].capability, "browser.open");
    assert_eq!(m.actions[0].args.len(), 2);
    assert_eq!(m.actions[0].args["task_label"].as_text(), Some(TASK_LABEL));
    let open = m.actions[0].clone();
    let r = receipt(&mut m, &open, "succeeded", opened(), 0);
    run(&mut m, 2, 200, &[r]).unwrap();
    assert_eq!(m.actions.len(), 2);
    let keep = m.actions[1].clone();
    assert_eq!(keep.capability, "browser.keep");
    assert_eq!(keep.args["why"].as_text(), Some(KEEP_REASON));
    assert_eq!(keep.args["tab_id"], Value::Integer(8.into()));
    let r = receipt(&mut m, &keep, "succeeded", json!({}), 1);
    run(&mut m, 3, 300, &[r]).unwrap();
    assert_eq!(m.actions.len(), 3);
    let complete = &m.actions[2];
    assert_eq!(complete.capability, "intent.complete");
    assert_eq!(complete.args["summary"].as_text(), Some(SUMMARY));
    assert_eq!(complete.args["status"].as_text(), Some("succeeded"));
    let bytes = serde_json::to_string(&complete).unwrap();
    assert!(!bytes.contains("example.com") && !bytes.contains("private page"));
    assert!(
        !String::from_utf8(m.files[STATE_PATH].clone())
            .unwrap()
            .contains("example.com")
    );
    run(&mut m, 4, 400, &[a]).unwrap();
    assert_eq!(m.actions.len(), 3);
}
#[test]
fn direct_forged_outcome_is_not_a_receipt_and_no_fresh_retry_after_timeout() {
    let mut m = setup();
    run(&mut m, 1, 100, &[assign()]).unwrap();
    let open = m.actions[0].clone();
    let forged = event(
        "action.outcome",
        &browser(),
        2,
        json!({"id":open.id,"correlation_id":open.correlation_id,"status":"succeeded","result":opened()}),
    );
    run(&mut m, 2, 200, &[forged]).unwrap();
    assert_eq!(m.actions.len(), 1);
    run(&mut m, 3, 1000, &[]).unwrap();
    run(&mut m, 4, 1100, &[assign()]).unwrap();
    assert_eq!(m.actions.len(), 1);
}
#[test]
fn keep_failure_is_failed_unknown_nonretryable_and_redacted() {
    let mut m = setup();
    run(&mut m, 1, 100, &[assign()]).unwrap();
    let open = m.actions[0].clone();
    let r = receipt(&mut m, &open, "succeeded", opened(), 0);
    run(&mut m, 2, 200, &[r]).unwrap();
    let keep = m.actions[1].clone();
    let r = receipt(&mut m, &keep, "failed", json!(null), 1);
    run(&mut m, 3, 300, &[r]).unwrap();
    let a = &m.actions[2];
    assert_eq!(a.args["status"].as_text(), Some("failed"));
    assert_eq!(a.args["summary"].as_text(), Some(""));
    let j: serde_json::Value = a.args["error"].deserialized().unwrap();
    assert_eq!(j["details"]["effect"], "unknown");
    assert_eq!(j["retryable"], false);
    assert!(!serde_json::to_string(a).unwrap().contains("secret.example"));
}
#[test]
fn stop_precedes_open_receipt_in_same_batch_and_never_redispatches() {
    let mut m = setup();
    run(&mut m, 1, 100, &[assign()]).unwrap();
    let open = m.actions[0].clone();
    let r = receipt(&mut m, &open, "succeeded", opened(), 0);
    let stop = event(
        "browser.stopped",
        &browser(),
        9,
        json!({"reason":"user_toolbar_stop"}),
    );
    run(&mut m, 2, 200, &[r, stop]).unwrap();
    run(&mut m, 3, 300, &[assign()]).unwrap();
    assert_eq!(m.actions.len(), 1);
}
#[test]
fn disallowed_final_origin_never_keeps_and_missing_config_stages_nothing() {
    let mut m = Memory::default();
    run(&mut m, 1, 100, &[assign()]).unwrap();
    assert!(m.actions.is_empty());
    let mut m = setup();
    run(&mut m, 1, 100, &[assign()]).unwrap();
    let open = m.actions[0].clone();
    let mut result = opened();
    result["url"] = json!("https://other.example/");
    let r = receipt(&mut m, &open, "succeeded", result, 0);
    run(&mut m, 2, 200, &[r]).unwrap();
    assert_eq!(m.actions.len(), 2);
    assert_eq!(m.actions[1].capability, "intent.complete");
    assert_eq!(m.actions[1].args["status"].as_text(), Some("failed"));
}
#[test]
fn large_snapshot_and_accumulated_inbox_are_consumed_by_byte_cursor() {
    let mut m = setup();
    run(&mut m, 1, 100, &[assign()]).unwrap();
    let open = m.actions[0].clone();
    let mut result = opened();
    result["nodes"]=json!((0..512).map(|i|json!({"ref":i.to_string(),"role":"text","name":"n".repeat(256),"value":"x".repeat(1024),"interactive":false,"disabled":false})).collect::<Vec<_>>());
    result["url"] = json!("https://example.com/?welcome=1#section");
    let r = receipt(&mut m, &open, "succeeded", result, 0);
    assert!(m.files["/data/inbox.jsonl"].len() > 512 * 1024);
    run(&mut m, 2, 200, &[r]).unwrap();
    assert_eq!(m.actions[1].capability, "browser.keep");
    let keep = m.actions[1].clone();
    let r = receipt(&mut m, &keep, "succeeded", json!({}), 1);
    run(&mut m, 3, 300, &[r]).unwrap();
    assert_eq!(m.actions[2].args["status"].as_text(), Some("succeeded"));
    assert!(
        !String::from_utf8(m.files[STATE_PATH].clone())
            .unwrap()
            .contains("welcome")
    );
}
#[test]
fn binding_replacement_or_removal_fences_pending_and_preserves_ledger() {
    for remove in [true, false] {
        let mut m = setup();
        run(&mut m, 1, 100, &[assign()]).unwrap();
        let open = m.actions[0].clone();
        if remove {
            m.files.remove(CONFIG_PATH);
        } else {
            let mut c: serde_json::Value = serde_json::from_slice(&m.files[CONFIG_PATH]).unwrap();
            c["binding"]["generation"] = json!(2);
            m.files
                .insert(CONFIG_PATH.into(), serde_json::to_vec(&c).unwrap());
        }
        let r = receipt(&mut m, &open, "succeeded", opened(), 0);
        run(&mut m, 2, 200, &[r]).unwrap();
        assert_eq!(m.actions.len(), 1);
    }
}
