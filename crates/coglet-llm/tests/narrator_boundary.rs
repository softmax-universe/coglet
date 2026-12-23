//! The real narrator Wasm guest stages its opt-in compaction `llm.complete` inside the
//! real runtime; the committed request crosses the gateway outbox to the lease boundary
//! and its reply returns to the guest. Fake transport and canary key, no provider.
//!
//! The host composition is `Gateway` + `HostProvider` + `LeaseManager`, labelled the way
//! `coglet-hub`'s gateway worker labels its pinned origin. The daemon itself, its logs
//! and the HTTP transport are not exercised here.
#![cfg(unix)]
#[allow(dead_code)]
#[path = "../../../coglets/fast-loop/tests/support/mod.rs"]
mod wasi;

use coglet_engine::{Engine as _, GuestMemory, Host, Instance, Limits, StepBudget, StepInput};
use coglet_engine_wamr::{COMPUTE_MODE, Wamr};
use coglet_llm::{
    Call, Completion, Gateway, Provider, Route,
    driver::{Receiver, Report, StepTarget},
    inference_lease::*,
};
use coglet_runtime::{Engine, EngineReport, Runtime, StepHost, cbor, digest};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

const CANARY: &str = "canary-provider-key-7f3a9c1e";
const PROMPT_MARK: &str = "red moon";
const SUMMARY: &str = "I built a red moon.";

fn hex(bytes: &[u8]) -> String {
    hex::encode(bytes)
}
fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}
/// Journals, traces and snapshots carry file bytes as hex, so look for both forms.
fn assert_no_canary(what: &str, bytes: &[u8]) {
    assert!(!contains(bytes, CANARY), "key in {what}");
    assert!(
        !contains(bytes, &hex(CANARY.as_bytes())),
        "hex key in {what}"
    );
}
fn hub() -> String {
    format!("hub:{}", "1".repeat(64))
}

fn wasm() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
        .join("narrator-guest");
    let status = Command::new("cargo")
        .current_dir(&root)
        .args([
            "rustc",
            "--locked",
            "-p",
            "coglet-narrator",
            "--lib",
            "--release",
            "--target",
            "wasm32-wasip1",
            "--",
            "-C",
            "link-arg=--max-memory=16777216",
        ])
        .env("CARGO_TARGET_DIR", &target)
        .status()
        .unwrap();
    assert!(status.success(), "narrator guest build failed");
    let original =
        std::fs::read(target.join("wasm32-wasip1/release/coglet_narrator.wasm")).unwrap();
    coglet_transform::rewrite::rewrite(
        &original,
        &coglet_transform::rewrite::Pins {
            max_bytes: 8 * 1024 * 1024,
            max_ops: 5_000_000,
            ..Default::default()
        },
    )
    .unwrap()
    .output
}

fn profile(v: &Value) -> coglet_types::Value {
    use coglet_types::Value as C;
    match v {
        Value::Null => C::Null,
        Value::Bool(b) => C::Bool(*b),
        Value::Number(n) => C::Integer(n.as_u64().unwrap().into()),
        Value::String(s) => C::Text(s.clone()),
        Value::Array(a) => C::Array(a.iter().map(profile).collect()),
        Value::Object(m) => C::Map(
            m.iter()
                .map(|(k, v)| (C::Text(k.clone()), profile(v)))
                .collect(),
        ),
    }
}

/// Inspects the whole linear memory at every host import, before and after it.
struct Scanned {
    inner: wasi::Overlay,
    saw_prompt: bool,
}
impl Scanned {
    fn scan(&mut self, memory: &dyn GuestMemory) {
        let len = u32::try_from(memory.memory_len()).unwrap();
        let bytes = memory.read(0, len).unwrap();
        assert_no_canary("guest memory", &bytes);
        self.saw_prompt |= contains(&bytes, PROMPT_MARK);
    }
}
impl Host for Scanned {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[u64],
        memory: &mut dyn GuestMemory,
        budget: &mut StepBudget,
    ) -> coglet_engine::Result<u32> {
        self.scan(memory);
        let result = self.inner.call(module, name, args, memory, budget);
        self.scan(memory);
        result
    }
}

/// The compiled guest behind the runtime's engine seam.
struct Guest {
    code: Vec<u8>,
    saw_prompt: bool,
}
impl Engine for Guest {
    fn execute(
        &mut self,
        inputs: &Value,
        host: &mut StepHost,
    ) -> coglet_runtime::Result<EngineReport> {
        let engine = Wamr::interpreter();
        let limits = || Limits {
            compute_mode: COMPUTE_MODE.into(),
            compute: 100_000_000,
            memory_pages: 256,
            // Scanning memory is charged as host bytes, so leave ample headroom.
            host_bytes: 1 << 40,
            runtime_bytes: 64 * 1024 * 1024,
            stack_bytes: 1024 * 1024,
            deadline: Instant::now() + Duration::from_secs(60),
        };
        let files: BTreeMap<String, Vec<u8>> = host
            .files
            .files()
            .iter()
            .map(|(path, bytes)| (path.clone(), hex::decode(bytes).unwrap()))
            .collect();
        let mut scanned = Scanned {
            inner: wasi::Overlay::new(files.clone(), false),
            saw_prompt: false,
        };
        let module = engine.load(&self.code, &limits()).unwrap();
        let outcome = engine.instantiate(&module, limits()).unwrap().handle(
            StepInput {
                events: coglet_types::encode("hub::hub-event-batch", &profile(&inputs["events"]))
                    .unwrap(),
                step: inputs["step"].as_u64().unwrap(),
                logical_time: inputs["logical_time"].as_u64().unwrap(),
                seed: 42,
            },
            &mut scanned,
        );
        assert_eq!(outcome.result, Ok(()));
        self.saw_prompt |= scanned.saw_prompt;
        for call in &scanned.inner.calls {
            let raw = hex::decode(call["argument_hex"].as_str().unwrap()).unwrap();
            assert_eq!(host.import(call["op"].as_str().unwrap(), &raw)?, 0);
        }
        for (path, bytes) in &scanned.inner.files {
            if files.get(path) != Some(bytes) {
                host.guest_write(path, bytes)?;
            }
        }
        Ok(EngineReport {
            // Scripted like `MockEngine`: the engine's count includes the memory scans.
            usage: json!({"compute":outcome.compute_used,"host_bytes":0,
                "memory_pages":256,"wall_time_us":1}),
            failure: None,
        })
    }
}

/// A real runtime hosting the narrator, plus the ordinary `hub.inbox` it receives on.
struct World {
    runtime: Runtime,
    guest: Guest,
    base: Value,
    inbox: Vec<u8>,
    delivered: Option<Value>,
}
impl World {
    fn new(code: Vec<u8>) -> Self {
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "async-llm-two-wakes")
            .unwrap()["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|s| s.get("send"))
            .unwrap()
            .clone();
        let raw = hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut provenance: Value = coglet_types::decode_profile(&raw)
            .unwrap()
            .deserialized()
            .unwrap();
        provenance["rewritten_sha256"] = json!(digest(&code));
        setup["initial_files"] = json!({
            "/code/bin/step.wasm": hex(&code),
            "/code/build/provenance.cbor": hex(&cbor(&provenance).unwrap()),
        });
        let mut manifest: Value =
            serde_json::from_str(include_str!("../../../coglets/narrator/manifest.json")).unwrap();
        manifest["required_capabilities"] = json!(["llm.complete"]);
        manifest["budgets"]["compute_mode"] = json!(COMPUTE_MODE);
        setup["manifest"] = manifest;
        Self {
            runtime: Runtime::from_fixture(&setup).unwrap(),
            guest: Guest {
                code,
                saw_prompt: false,
            },
            base: setup,
            inbox: Vec::new(),
            delivered: None,
        }
    }
    fn coglet(&self) -> String {
        self.base["manifest"]["id"].as_str().unwrap().into()
    }
    fn trace_id(&self) -> String {
        self.base["inputs"]["trace_id"].as_str().unwrap().into()
    }
    fn command(&self, n: u64, command: Value) -> Value {
        let source = format!("coglet:{}", "a".repeat(64));
        let id = format!("{n:032x}");
        json!({"index":n,"id":id,"sender":source,"event":{"source":source,"seq":n,
            "logical_time":n,"kind":"narrator.command",
            "payload":{"version":1,"command":command},"correlation_id":id}})
    }
    /// Append one inbox row at the boundary and wake the guest on it.
    fn step(&mut self, row: Value) -> Value {
        let n = self.runtime.records().len() as u64;
        let coglet = self.coglet();
        let before = (!self.inbox.is_empty()).then(|| hex(&self.inbox));
        self.inbox.extend(serde_json::to_vec(&row).unwrap());
        self.inbox.push(b'\n');
        let mut inputs = self.base["inputs"].clone();
        inputs["coglet"] = json!(coglet);
        inputs["step"] = json!(n);
        inputs["logical_time"] = json!(10 * (n + 1));
        inputs["previous"] = self
            .runtime
            .records()
            .last()
            .map_or(Value::Null, |r| r["record_hash"].clone());
        inputs["budgets"] = self.base["manifest"]["budgets"].clone();
        inputs["grants"] = json!(["llm.complete"]);
        inputs["events"] = json!([{"source":coglet,"seq":n,"logical_time":10 * (n + 1),
            "kind":"runtime.inbox","payload":{"index":row["index"],"id":row["id"]},
            "correlation_id":row["event"]["correlation_id"]}]);
        inputs["boundary"] = json!([{"actor":hub(),"audit_id":format!("{:032x}", 100 + n),
            "ticket":null,"method":"hub.inbox","target":coglet,"path":"/data/inbox.jsonl",
            "before":before,"after":hex(&self.inbox)}]);
        let record = self.runtime.step(&inputs, &mut self.guest).unwrap()["journal"].clone();
        assert_eq!(record["status"], "committed", "{}", record["failure"]);
        record
    }
    fn file(&self, record: &Value, path: &str) -> Value {
        serde_json::from_slice(
            &hex::decode(record["output_files"][path].as_str().unwrap()).unwrap(),
        )
        .unwrap()
    }
}

struct Inbox<'a>(&'a mut Option<Value>, u64);
impl Receiver for Inbox<'_> {
    fn authorize(&mut self, _: &str) -> coglet_llm::Result<()> {
        Ok(())
    }
    fn deliver(&mut self, message: &Value) -> coglet_llm::Result<()> {
        let mut line = message.clone();
        line["index"] = json!(self.1);
        *self.0 = Some(line);
        Ok(())
    }
    fn inbox_line(&mut self, _: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
        Ok(self.0.as_ref().map(|m| {
            let mut bytes = serde_json::to_vec(m).unwrap();
            bytes.push(b'\n');
            bytes
        }))
    }
}

struct Transport {
    status: u16,
    sent: Vec<(Value, Value)>,
}
impl InferenceTransport for &mut Transport {
    fn send(
        &mut self,
        attributed: AttributedCall<'_>,
        key: &LeaseKey,
    ) -> Result<Completion, ProviderFailure> {
        assert_eq!(
            key.authorization().to_str().unwrap(),
            format!("Bearer {CANARY}")
        );
        assert_no_canary("key debug", format!("{key:?}").as_bytes());
        let call = attributed.call();
        self.sent
            .push((attributed.attribution().metadata(), call.request.clone()));
        if self.status != 200 {
            return Err(ProviderFailure {
                status: Some(self.status),
            });
        }
        Ok(Completion {
            reply: json!({"request_id":call.request["id"],"status":"succeeded",
                "output":{"text":SUMMARY}}),
            cost: 1,
        })
    }
}

/// Keeps what the boundary surfaces to the outbox driver.
struct Errors<P>(P, Vec<String>);
impl<P: Provider> Provider for Errors<P> {
    fn complete(&mut self, call: &Call) -> coglet_llm::Result<Completion> {
        let result = self.0.complete(call);
        if let Err(error) = &result {
            self.1.push(error.clone());
        }
        result
    }
}

struct Outcome {
    report: Report,
    errors: Vec<String>,
}

/// Stage the summarization, dispatch it once, and hand any reply back to the guest.
fn summarize(code: &[u8], status: u16, broker_fails: bool) -> Outcome {
    let mut world = World::new(code.to_vec());
    let coglet = world.coglet();
    let router = hub();
    world.step(world.command(
        0,
        json!({"op":"run_completion","run_id":"r0","coglet":"own","outcome":"completed",
            "at_ms":10,"facts":["built synthetic blue moon"]}),
    ));
    let staged = world.step(world.command(
        1,
        json!({"op":"summarize","own":"own","route":"narrator","llm_sender":router,
            "runs_kept":1,"budget":1,"diary_lines":50,"batches":[
                {"run_id":"old","seq":0,"cost":2,"text":"I built a red moon."},
                {"run_id":"new","seq":1,"cost":99,"text":"newest batch"}]}),
    ));
    let requests = staged["llm_requests"].as_array().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["capability"], "llm.complete");
    assert_eq!(requests[0]["model"], "narrator");

    let dir = std::env::temp_dir().join(format!(
        "coglet-narrator-boundary-{}-{status}-{broker_fails}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut gateway = Gateway::open(
        dir.join("gateway.sqlite"),
        BTreeMap::from([(
            "narrator".to_owned(),
            Route {
                provider: "fixture".into(),
                ceiling: 10,
            },
        )]),
    )
    .unwrap();
    gateway.set_budget(&coglet, 100).unwrap();
    let clock = Arc::new(MonotonicClock::default());
    let leases = LeaseManager::with_clock(
        SecretLeaseController::new("broker-fixture", Duration::from_secs(60), clock.clone()),
        move |_: &str| {
            if broker_fails {
                Err(format!("broker echoed {CANARY}"))
            } else {
                Ok(CANARY.to_owned())
            }
        },
        clock,
        DEFAULT_DECLINE_DEBOUNCE,
    );
    let trace_id = world.trace_id();
    // The gateway worker's four slots (sender actor, pinned coglet, origin trace, hub)
    // filled with fixture values; the worker's derivation of them is not under test.
    let attribution = Attribution::new(&router, &coglet, &trace_id, "fixture-world").unwrap();
    let mut transport = Transport {
        status,
        sent: Vec::new(),
    };
    let mut provider = Errors(
        HostProvider::new(&leases, attribution, &mut transport),
        Vec::new(),
    );
    let mut delivered = None;
    let mut inbox = Inbox(&mut delivered, 2);
    gateway
        .bind_step(
            &StepTarget {
                coglet: &coglet,
                router: &router,
                target: "device-pin",
                trace: &trace_id,
                step: 1,
                seq_floor: 100,
            },
            &staged,
            &mut inbox,
        )
        .unwrap();
    let report = gateway.pump(1_000, &mut inbox, &mut provider).unwrap();
    let errors = provider.1;
    world.delivered = delivered;

    if broker_fails {
        assert!(transport.sent.is_empty(), "no key, no dispatch");
    } else {
        assert_eq!(
            transport.sent,
            [(
                json!({"cogent_id":router,"coglet_id":coglet,"session_id":trace_id,
                    "world_id":"fixture-world"}),
                requests[0].clone()
            )]
        );
    }
    if let Some(reply) = world.delivered.take() {
        let done = world.step(reply);
        let summary = world.file(&done, "/data/narrator-summary-0000000000000001.json");
        if status == 200 {
            assert_eq!(summary["kind"], "summary");
            assert_eq!(summary["text"], SUMMARY);
        } else {
            assert_eq!(summary["kind"], "summary_failed");
        }
    }

    // Every record holds the guest's input and output files, calls and logs.
    let journal = serde_json::to_vec(world.runtime.records()).unwrap();
    assert!(contains(&journal, &hex(PROMPT_MARK.as_bytes())));
    assert_no_canary("journal", &journal);
    let export = world.runtime.export_trace(&json!(trace_id)).unwrap();
    assert_no_canary("trace export", &serde_json::to_vec(&export).unwrap());
    assert!(world.guest.saw_prompt, "memory scan saw no guest data");
    assert_no_canary(
        "surfaced errors",
        format!("{errors:?} {report:?} {leases:?}").as_bytes(),
    );
    drop(gateway);
    for entry in std::fs::read_dir(&dir).unwrap() {
        assert_no_canary(
            "gateway ledger",
            &std::fs::read(entry.unwrap().path()).unwrap(),
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
    Outcome { report, errors }
}

#[test]
fn narrator_compaction_call_is_attributed_and_never_sees_the_key() {
    let code = wasm();

    let ok = summarize(&code, 200, false);
    assert_eq!(ok.report.confirmed.len(), 1);
    assert!(ok.errors.is_empty());

    // 401 is a definitive failure reply that goes back into the guest.
    let denied = summarize(&code, 401, false);
    assert_eq!(denied.report.confirmed.len(), 1);
    assert!(denied.errors.is_empty());

    // 402 and a failing broker surface only the closed lease error.
    let billing = summarize(&code, 402, false);
    assert_eq!(billing.errors, ["inference billing declined"]);
    assert!(billing.report.confirmed.is_empty());
    let broker = summarize(&code, 200, true);
    assert_eq!(broker.errors, ["inference lease unavailable"]);
    assert!(broker.report.confirmed.is_empty());
}
