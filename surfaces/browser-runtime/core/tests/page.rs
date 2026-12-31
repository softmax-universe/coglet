//! The page's catalog: what `page.describe` and `page.act` take and give, and how much.
use coglet_browser_core::{Hosted, unhex};
use coglet_runtime::{Engine, EngineReport, Result, StepHost, cbor, digest};
use serde_json::{Value, json};

const ID: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";

/// A guest that asks for one action for each click.
struct Guest {
    capability: &'static str,
    args: Value,
}

impl Engine for Guest {
    fn metadata(&self) -> Option<Value> {
        Some(json!({"build": "test", "policy": "wamr-2.4.3-fast-cumulative-v1"}))
    }
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        let events = inputs["events"].as_array().ok_or("events")?;
        if events.iter().any(|e| e["kind"] == "page.click") {
            let action = json!({"coglet": ID, "id": "3".repeat(32), "capability": self.capability,
                "args": self.args, "deadline": 2_000_000, "correlation_id": "4".repeat(32)});
            assert_eq!(host.import("emit", &cbor(&action)?)?, 0);
        }
        Ok(EngineReport {
            usage: json!({"compute": 1, "memory_pages": 1, "host_bytes": 1, "wall_time_us": 1}),
            failure: None,
        })
    }
}

/// One step that asks `capability`. Returns the coglet and what it handed out, if the step held.
fn ask(capability: &'static str, args: Value) -> (Hosted<Guest>, Vec<Value>, tempfile::TempDir) {
    let code = b"not run";
    let (unknown, hash) = ("0".repeat(64), digest(code));
    let provenance = json!({"version": "2.0", "source_tree": unknown, "recipe_sha256": unknown,
        "policy_sha256": unknown, "transform_sha256": unknown, "original_sha256": hash,
        "rewritten_sha256": hash});
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(unhex(&hex(code)).unwrap(), code);
    let launch = json!({
        "manifest": {"version": "1.0", "id": ID, "exclusive_outputs": [],
            "budgets": {"compute": 1000, "compute_mode": "wamr-2.4.3-fast-cumulative-v1",
                "memory_pages": 16, "wall_time_us": 1_000_000, "max_events": 4,
                "host_bytes": 1_000_000},
            "subscriptions": ["page.click", "runtime.inbox"],
            "required_capabilities": ["page.click", "page.describe", "page.act"]},
        "files": {"/code/bin/step.wasm": hex(code),
            "/code/build/provenance.cbor": hex(&cbor(&provenance).unwrap())},
        "catalogs": [], "trace_id": "2".repeat(32), "seed": 7,
    });
    let dir = tempfile::tempdir().unwrap();
    let guest = Guest { capability, args };
    let mut hosted = Hosted::open(&dir.path().join("a.wal"), &launch, |_, _| Ok(guest)).unwrap();
    let click = json!({"now": 1000, "kind": "page.click", "payload": {"target": "go"},
        "correlation_id": "5".repeat(32)});
    hosted.deliver(&click).unwrap();
    let out = hosted.step(1001).unwrap();
    let actions = out["actions"].as_array().unwrap().clone();
    (hosted, actions, dir)
}

fn answers(capability: &'static str, args: Value, result: Value) -> bool {
    let (mut hosted, actions, _dir) = ask(capability, args);
    assert_eq!(actions.len(), 1, "{capability}");
    let outcome = json!({"id": actions[0]["id"], "correlation_id": actions[0]["correlation_id"],
        "status": "succeeded", "result": result});
    hosted.outcome(&outcome, 1002).is_ok()
}

#[test]
fn page_describe_and_act_are_bounded_in_utf8_bytes() {
    let long = |bytes: usize| "é".repeat(bytes / 2);
    let describe = |text: String| answers("page.describe", json!({}), json!({ "text": text }));
    assert!(describe(long(12 * 1024)));
    assert!(!describe(long(12 * 1024 + 2)));
    let act = |result: String| {
        let args = json!({ "payload_json": long(16 * 1024) });
        answers("page.act", args, json!({ "payload_json": result }))
    };
    assert!(act(long(16 * 1024)));
    assert!(!act(long(16 * 1024 + 2)));
    let (_, actions, _dir) = ask("page.act", json!({ "payload_json": long(16 * 1024 + 2) }));
    assert!(actions.is_empty());
    let (_, actions, _dir) = ask("page.describe", json!({ "more": "" }));
    assert!(actions.is_empty());
}
