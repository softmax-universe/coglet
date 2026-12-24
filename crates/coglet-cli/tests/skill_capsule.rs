//! The reference capsule guest (`sdk/guest-rust/tests/capsule_guest`) as
//! real Wasm under `Runtime::step`, with grants enforced by the host and each
//! archived trace re-executed by `coglet replay`. No provider or adapter runs:
//! the test supplies outcomes through the runtime's inbox boundary.
//! Needs the wasm32-wasip1 target.
use coglet_runtime::{NativeEngine, Runtime};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command, sync::OnceLock};

const ALL: &[&str] = &["inventory.select", "inventory.stage", "llm.complete"];

fn coglet_id() -> String {
    format!("coglet:{}", iroh::SecretKey::from_bytes(&[9; 32]).public())
}
fn guest_wasm() -> &'static PathBuf {
    static WASM: OnceLock<PathBuf> = OnceLock::new();
    WASM.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = root.join("target/capsule-guest");
        let out = Command::new(env!("CARGO"))
            .args(["rustc", "--locked", "--release", "--lib", "--manifest-path"])
            .arg(root.join("sdk/guest-rust/tests/capsule_guest/Cargo.toml"))
            .args(["--target", "wasm32-wasip1", "--"])
            .args(["-C", "link-arg=--max-memory=16777216"])
            .env("CARGO_TARGET_DIR", &target)
            .env_remove("RUSTC_WRAPPER")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        target.join("wasm32-wasip1/release/coglet_capsule_guest.wasm")
    })
}

struct Sandbox {
    dir: tempfile::TempDir,
    runtime: Runtime,
    engine: NativeEngine,
    grants: Value,
    time: u64,
}
impl Sandbox {
    fn new(grants: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let manifest = json!({"version":"1.0","id":coglet_id(),"subscriptions":[],
            "required_capabilities":[],"exclusive_outputs":[],
            "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":1_000_000_000u64,
                "memory_pages":256,"host_bytes":1_000_000,"wall_time_us":10_000_000,"max_events":4}});
        let path = |name: &str| dir.path().join(name);
        fs::write(path("manifest.json"), manifest.to_string()).unwrap();
        fs::write(path("recipe"), "capsule guest test").unwrap();
        fs::write(path("policy"), "unsigned local sandbox").unwrap();
        coglet_cli::build(
            guest_wasm(),
            &path("manifest.json"),
            &"a".repeat(64),
            &path("recipe"),
            &path("policy"),
            &path("package"),
        )
        .unwrap();
        let setup = coglet_cli::package_setup(&path("package")).unwrap();
        let code = hex::decode(
            setup["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        Self {
            runtime: Runtime::from_fixture(&setup).unwrap(),
            engine: NativeEngine::new(code, &manifest["budgets"], 16 * 1024 * 1024, 64 * 1024)
                .unwrap(),
            grants: json!(grants),
            dir,
            time: 0,
        }
    }

    fn file(&self, path: &str) -> Option<String> {
        let record = self.runtime.records().last()?;
        record["output_files"][path].as_str().map(str::to_owned)
    }

    /// Append one inbox message across the runtime boundary and run its wake.
    fn deliver(&mut self, method: &str, sender: &str, kind: &str, payload: Value) -> Value {
        self.time += 1;
        let step = self.runtime.records().len() as u64;
        let before = self.file("/data/inbox.jsonl").unwrap_or_default();
        let mut bytes = hex::decode(&before).unwrap();
        let index = bytes.iter().filter(|b| **b == b'\n').count() as u64;
        let id = format!("{:032x}", step + 1);
        let correlation = if payload["correlation_id"].is_string() {
            payload["correlation_id"].clone()
        } else {
            json!("c".repeat(32))
        };
        let event = json!({"source":sender,"kind":kind,"seq":step,"logical_time":self.time,
            "payload":payload,"correlation_id":correlation});
        let message = json!({"index":index,"id":id,"sender":sender,"event":event});
        bytes.extend(serde_json::to_vec(&message).unwrap());
        bytes.push(b'\n');
        let actor = if method == "hub.inbox" {
            format!("hub:{}", "b".repeat(64))
        } else {
            coglet_id()
        };
        let change = json!({"actor":actor,"target":coglet_id(),"audit_id":id,"ticket":null,
            "method":method,"path":"/data/inbox.jsonl","before":before,"after":hex::encode(bytes)});
        let wake = json!({"source":coglet_id(),"kind":"runtime.inbox","seq":step,
            "logical_time":self.time,"payload":{"index":index,"id":id},"correlation_id":correlation});
        let previous = self.runtime.records().last();
        let input = json!({"trace_id":"1".repeat(32),"coglet":coglet_id(),"step":step,
            "logical_time":self.time,"seed":step,
            "previous":previous.map(|r| r["record_hash"].clone()),
            "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":1_000_000_000u64,
                "memory_pages":256,"host_bytes":1_000_000,"wall_time_us":10_000_000,"max_events":4},
            "grants":self.grants,"events":[wake],"boundary":[change]});
        let record = self.runtime.step(&input, &mut self.engine).unwrap()["journal"].clone();
        assert_eq!(record["status"], "committed", "{}", record["failure"]);
        record
    }

    fn invoke(&mut self, item: &str, available: &str) -> Value {
        let sender = format!("hub:{}", "b".repeat(64));
        let payload = json!({"params":{"item":item},
            "state":{"available":available,"selected":null,"staged":null,"ready":true}});
        self.deliver("hub.inbox", &sender, "skill.invoke", payload)
    }

    /// Answer the single action in `record` as its adapter would.
    fn outcome(&mut self, record: &Value, status: &str, state: Value) -> Value {
        let action = &record["actions"][0];
        let mut payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],
            "status":status});
        if status == "succeeded" {
            payload["result"] = json!({"state":state});
        } else {
            payload["error"] = json!({"code":"unavailable","message":"no","retryable":false});
        }
        let sender = format!("surface:{}", "d".repeat(64));
        self.deliver("runtime.receipt", &sender, "action.outcome", payload)
    }

    fn progress(&self) -> Value {
        let raw = hex::decode(self.file("/data/capsule.json").unwrap()).unwrap();
        serde_json::from_slice(&raw).unwrap()
    }

    fn actions(&self) -> Vec<String> {
        self.effects("actions", "capability")
    }
    fn model_calls(&self) -> Vec<String> {
        self.effects("llm_requests", "capability")
    }
    fn effects(&self, list: &str, field: &str) -> Vec<String> {
        self.runtime
            .records()
            .iter()
            .flat_map(|r| r[list].as_array().unwrap())
            .map(|e| e[field].as_str().unwrap().to_owned())
            .collect()
    }

    /// Export the trace and re-execute it in a separate `coglet replay` process.
    fn assert_replays(&self) {
        let trace = self.runtime.export_trace(&json!("1".repeat(32))).unwrap();
        let path = self.dir.path().join("trace.json");
        fs::write(&path, serde_json::to_vec(&trace).unwrap()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_coglet"))
            .arg("replay")
            .arg(&path)
            .arg("--package")
            .arg(self.dir.path().join("package"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let replay: Value = serde_json::from_slice(&out.stdout).unwrap();
        let recorded: Vec<_> = self
            .runtime
            .records()
            .iter()
            .map(|r| r["output_hash"].clone())
            .collect();
        assert_eq!(replay["state_hashes"], json!(recorded));
        assert_eq!(replay["final_hash"], trace["final_hash"]);
    }

    /// One model call naming the pinned source, and a later reply does nothing.
    fn assert_handed_off(&mut self, record: &Value, region: u64, reason: &str) {
        assert_eq!(record["actions"], json!([]));
        let request = record["llm_requests"][0].clone();
        assert_eq!(request["input"]["region"], region);
        assert_eq!(request["input"]["reason"], reason);
        assert_eq!(
            request["input"]["sourceSkill"],
            format!("sha256:{}", "a".repeat(64))
        );
        assert_eq!(self.progress()["phase"], "handed_off");
        let data = self.file("/data/capsule.json");
        let actions = self.actions();
        let reply = json!({"request_id":request["id"],"status":"succeeded","output":{}});
        let sender = format!("hub:{}", "b".repeat(64));
        let after = self.deliver("hub.inbox", &sender, "llm.reply", reply);
        assert_eq!(after["actions"], json!([]));
        assert_eq!(self.file("/data/capsule.json"), data);
        assert_eq!(self.actions(), actions);
        assert_eq!(self.model_calls(), ["llm.complete"]);
        self.assert_replays();
    }
}

fn state(selected: &str, staged: Option<&str>, ready: bool) -> Value {
    json!({"available":"elm","selected":selected,"staged":staged,"ready":ready})
}

#[test]
fn warm_path_dispatches_in_the_guest_without_a_model_call_and_replays() {
    let mut sandbox = Sandbox::new(ALL);
    // "elm" differs from the recorded "oak": the capsule is parameterized.
    let first = sandbox.invoke("elm", "elm");
    assert_eq!(first["actions"][0]["capability"], "inventory.select");
    assert_eq!(first["actions"][0]["args"], json!({"item":"elm"}));
    let second = sandbox.outcome(&first, "succeeded", state("elm", None, true));
    assert_eq!(second["actions"][0]["capability"], "inventory.stage");
    let last = sandbox.outcome(&second, "succeeded", state("elm", Some("elm"), true));
    assert_eq!(last["actions"], json!([]));
    assert_eq!(sandbox.progress()["phase"], "done");
    assert_eq!(sandbox.progress()["state"], state("elm", Some("elm"), true));
    assert_eq!(sandbox.actions(), ["inventory.select", "inventory.stage"]);
    assert!(sandbox.model_calls().is_empty());
    sandbox.assert_replays();
}

#[test]
fn precondition_trip_before_any_action_hands_off_once() {
    let mut sandbox = Sandbox::new(ALL);
    let record = sandbox.invoke("elm", "oak");
    assert!(sandbox.actions().is_empty());
    sandbox.assert_handed_off(&record, 0, "precondition");
}

#[test]
fn mid_run_trips_hand_off_once_and_keep_the_last_confirmed_state() {
    let invoked = json!({"available":"elm","selected":null,"staged":null,"ready":true});
    for (status, observed, region, reason, kept) in [
        // Region 0 is confirmed; region 1's precondition then fails.
        (
            "succeeded",
            state("elm", None, false),
            1,
            "precondition",
            state("elm", None, false),
        ),
        // A wrong observation is never committed.
        (
            "succeeded",
            state("oak", None, true),
            0,
            "postcondition",
            invoked.clone(),
        ),
        ("failed", Value::Null, 0, "action failed", invoked.clone()),
    ] {
        let mut sandbox = Sandbox::new(ALL);
        let first = sandbox.invoke("elm", "elm");
        let record = sandbox.outcome(&first, status, observed);
        assert_eq!(sandbox.actions(), ["inventory.select"], "{reason}");
        assert_eq!(sandbox.progress()["state"], kept, "{reason}");
        sandbox.assert_handed_off(&record, region, reason);
    }
}

#[test]
fn an_action_the_runtime_rejects_is_handed_off_once() {
    let mut sandbox = Sandbox::new(ALL);
    let first = sandbox.invoke("elm", "elm");
    let action = &first["actions"][0];
    let payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],
        "accepted":false,
        "error":{"code":"permission_denied","message":"no","retryable":false}});
    let kind = "runtime.action_rejected";
    let record = sandbox.deliver("runtime.receipt", &coglet_id(), kind, payload);
    assert_eq!(sandbox.actions(), ["inventory.select"]);
    sandbox.assert_handed_off(&record, 0, "action failed");
}

#[test]
fn a_refused_model_grant_ends_the_invocation_without_wedging_the_guest() {
    let mut sandbox = Sandbox::new(&["inventory.select", "inventory.stage"]);
    let record = sandbox.invoke("elm", "oak");
    assert_eq!(record["calls"][0]["op"], "llm");
    assert_eq!(record["calls"][0]["result"], 2, "permission denied");
    assert_eq!(sandbox.progress()["phase"], "refused");
    assert!(sandbox.model_calls().is_empty());
    let next = sandbox.invoke("elm", "elm");
    assert_eq!(next["actions"][0]["capability"], "inventory.select");
    sandbox.assert_replays();
}

#[test]
fn an_ungranted_region_is_refused_by_the_host_and_handed_off() {
    let mut sandbox = Sandbox::new(&["inventory.select", "llm.complete"]);
    let first = sandbox.invoke("elm", "elm");
    let record = sandbox.outcome(&first, "succeeded", state("elm", None, true));
    assert_eq!(record["calls"][0]["op"], "emit");
    assert_eq!(record["calls"][0]["result"], 2, "permission denied");
    assert_eq!(sandbox.actions(), ["inventory.select"]);
    sandbox.assert_handed_off(&record, 1, "permission denied");
}
