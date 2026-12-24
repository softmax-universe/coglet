//! A run report from coglet A reaches the narrator through the existing cogent
//! message router (`spec/cogent-namespace.md`). Both ends have real
//! `RuntimeService` journals and the router has its real Store. The narrator is
//! its compiled Wasm; coglet A's guest is scripted.
#![cfg(unix)]

#[path = "support/wasm.rs"]
mod guest;

use coglet_hub::cogent_router;
use coglet_memory::diary::Diary;
use coglet_narrator::DIARY;
use coglet_runtime::{
    CogentMessages, Engine, MessageServices, MockEngine, NativeEngine, RuntimeService,
    cogent_namespace::CogentNamespace, digest,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

const NOW: u64 = 1_000_000;
const DEADLINE: u64 = 5_000_000;
const COMMAND: &str = "narrator.command";
const A: u32 = 1;
const NARRATOR: u32 = 2;

fn id(n: u32) -> String {
    format!("coglet:{n:064x}")
}

fn hex32(n: u32) -> String {
    format!("{n:032x}")
}

fn base() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let cases = cases.as_array().unwrap();
    let case = cases.iter().find(|c| c["name"] == "no-effects").unwrap();
    case["steps"][0]["send"].clone()
}

fn scripted_setup() -> Value {
    let mut setup = base();
    setup["manifest"]["id"] = json!(id(A));
    setup["manifest"]["subscriptions"] = json!([]);
    setup["manifest"]["required_capabilities"] = json!([COMMAND]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup
}

/// The shipped manifest. `opted_in` adds the subscription and the capability,
/// which the shipped file does not have.
fn narrator_setup(wasm: &[u8], opted_in: bool) -> Value {
    let mut manifest: Value = serde_json::from_str(include_str!("../manifest.json")).unwrap();
    manifest["id"] = json!(id(NARRATOR));
    if opted_in {
        manifest["subscriptions"] = json!([COMMAND]);
        manifest["required_capabilities"] = json!([COMMAND]);
    }
    let mut setup = base();
    setup["manifest"] = manifest;
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(wasm));
    let raw = setup["initial_files"]["/code/build/provenance.cbor"]
        .as_str()
        .unwrap();
    let mut provenance: Value = coglet_types::decode_profile(&hex::decode(raw).unwrap())
        .unwrap()
        .deserialized()
        .unwrap();
    provenance["rewritten_sha256"] = json!(digest(wasm));
    let provenance = coglet_types::Value::serialized(&provenance).unwrap();
    setup["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(
        coglet_types::encode_profile(&provenance).unwrap()
    ));
    setup
}

fn grants(n: u32, opted_in: bool) -> Value {
    let operations = if n == A || opted_in {
        vec![COMMAND]
    } else {
        vec![]
    };
    json!({"coglet": id(n), "operations": operations, "resources": []})
}

/// The report coglet A sends when a run of its own is complete.
fn report(n: u32, run: &str) -> Value {
    json!({"id": hex32(n), "capability": COMMAND, "deadline": DEADLINE,
        "correlation_id": hex32(n), "coglet": id(A),
        "args": {"to": "/narrator", "version": 1, "command": {"op": "run_completion",
            "run_id": run, "coglet": "speaker", "outcome": "completed", "at_ms": 10,
            "facts": ["built synthetic blue moon"]}}})
}

struct World {
    dir: tempfile::TempDir,
    wasm: &'static [u8],
    opted_in: bool,
    services: MessageServices,
    messages: Option<CogentMessages>,
}

impl World {
    fn new(opted_in: bool) -> Self {
        let mut world = Self {
            dir: tempfile::tempdir().unwrap(),
            wasm: guest::wasm(),
            opted_in,
            services: Default::default(),
            messages: None,
        };
        world.start();
        world
    }

    /// Open the router Store and both journals, as a host start does.
    fn start(&mut self) {
        let file = json!({"name": "alice", "messages": [COMMAND], "members": [
            {"path": "speaker", "coglet": id(A), "domains": []},
            {"path": "narrator", "coglet": id(NARRATOR), "domains": []},
        ]});
        let names = CogentNamespace::parse(file.to_string().as_bytes(), |_| true).unwrap();
        let store = cogent_router::open(&self.dir.path().join("router.db")).unwrap();
        self.messages = Some(CogentMessages::new(names, store).unwrap());
        self.open(A);
        self.open(NARRATOR);
    }

    fn restart(&mut self) {
        self.services.clear();
        self.messages = None;
        self.start();
    }

    fn journal(&self, n: u32) -> PathBuf {
        self.dir.path().join(n.to_string())
    }

    fn open(&mut self, n: u32) {
        std::fs::create_dir_all(self.journal(n)).unwrap();
        let setup = if n == A {
            scripted_setup()
        } else {
            narrator_setup(self.wasm, self.opted_in)
        };
        let wal = self.journal(n).join("state.wal");
        let mut service = RuntimeService::open(&wal, &setup, 16).unwrap();
        let messages = self.messages.as_ref().unwrap();
        messages
            .bind(&mut service, &grants(n, self.opted_in))
            .unwrap();
        self.services.insert(id(n), Arc::new(Mutex::new(service)));
    }

    fn service(&self, n: u32) -> MutexGuard<'_, RuntimeService> {
        self.services[&id(n)].lock().unwrap()
    }

    fn context(&self, n: u32, service: &RuntimeService) -> Value {
        let mut context = base()["inputs"].clone();
        context["coglet"] = json!(id(n));
        context["grants"] = grants(n, self.opted_in)["operations"].clone();
        context["logical_time"] = json!(service.state_snapshot().runtime_time.max(NOW));
        context
    }

    /// One scripted step of coglet A, if it has input.
    fn step_a(&self, calls: Vec<Value>) -> Option<Value> {
        let mut script = base()["guest_script"].clone();
        script["calls"] = json!(calls);
        let mut service = self.service(A);
        let context = self.context(A, &service);
        service
            .run_next(&context, &mut MockEngine::new(script))
            .unwrap()
    }

    /// A committed run of coglet A that emits `actions`.
    fn run_a(&self, actions: Vec<Value>) {
        while self.step_a(vec![]).is_some() {}
        let tick = json!({"source": format!("surface:{}", "2".repeat(64)), "kind": "sensor.tick",
            "seq": 0, "logical_time": NOW, "payload": {}, "correlation_id": hex32(0)});
        self.service(A).enqueue(tick).unwrap();
        let calls = actions
            .into_iter()
            .map(|action| json!({"op": "emit", "argument": action, "result": 0}))
            .collect();
        let step = self.step_a(calls).unwrap();
        assert_eq!(step["journal"]["status"], "committed");
    }

    fn deliver(&self) {
        let messages = self.messages.as_ref().unwrap();
        messages.deliver(&self.services, &|_| Ok(NOW));
    }

    /// Run the compiled narrator until it has no input. Returns its step count.
    fn step_narrator(&self) -> usize {
        let mut service = self.service(NARRATOR);
        let setup = narrator_setup(self.wasm, self.opted_in);
        let budgets = &setup["manifest"]["budgets"];
        let mut engine =
            NativeEngine::new(self.wasm.to_vec(), budgets, 64 * 1024 * 1024, 1024 * 1024).unwrap();
        let mut steps = 0;
        loop {
            let mut context = self.context(NARRATOR, &service);
            context["budgets"] = budgets.clone();
            context["engine"] = engine.metadata().unwrap();
            let Some(step) = service.run_next(&context, &mut engine).unwrap() else {
                return steps;
            };
            assert_eq!(step["journal"]["status"], "committed", "{step}");
            steps += 1;
        }
    }

    fn file(&self, n: u32, path: &str) -> Vec<u8> {
        let files = self.service(n).state_snapshot().files;
        hex::decode(files.get(path).map_or("", String::as_str)).unwrap()
    }

    fn diary(&self) -> Diary {
        Diary::parse(&self.file(NARRATOR, DIARY)).unwrap()
    }

    /// `succeeded` or the refusal code of each ended action of coglet A.
    fn ended(&self) -> Vec<String> {
        while self.step_a(vec![]).is_some() {}
        String::from_utf8(self.file(A, "/data/inbox.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|line| {
                let event = &serde_json::from_str::<Value>(line).unwrap()["event"];
                match event["kind"].as_str()? {
                    "action.outcome" => event["payload"]["status"].as_str(),
                    "runtime.action_rejected" => event["payload"]["error"]["code"].as_str(),
                    _ => None,
                }
                .map(str::to_owned)
            })
            .collect()
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

#[test]
fn completed_run_is_narrated_once_without_blocking_its_coglet() {
    let mut world = World::new(true);
    world.run_a(vec![report(7, "r0")]);
    // Keep A's journal as it was before delivery, to lose its outcome later.
    let saved = world.dir.path().join("saved");
    world.services.remove(&id(A));
    copy(&world.journal(A), &saved);
    world.open(A);

    world.deliver();
    // The report waits for the narrator, and A commits its next run anyway.
    assert_eq!(world.ended(), ["succeeded"]);
    world.run_a(vec![]);
    assert!(world.service(NARRATOR).records().is_empty());
    assert!(world.service(NARRATOR).queued() > 0);
    assert!(world.file(NARRATOR, DIARY).is_empty());

    assert_eq!(world.step_narrator(), 1);
    let diary = world.file(NARRATOR, DIARY);
    assert_eq!(world.diary().len(), 1);
    let text = String::from_utf8(diary.clone()).unwrap();
    assert!(text.contains("r0") && text.contains("built synthetic blue moon"));

    // Routing again, a restart, and a retry after A lost the outcome.
    world.deliver();
    world.restart();
    world.deliver();
    assert_eq!(world.step_narrator(), 0);
    world.services.remove(&id(A));
    std::fs::remove_dir_all(world.journal(A)).unwrap();
    copy(&saved, &world.journal(A));
    world.restart();
    assert!(world.ended().is_empty(), "the outcome was not lost");
    world.deliver();
    assert_eq!(world.ended(), ["succeeded"]);
    assert_eq!(world.step_narrator(), 0);
    assert_eq!(world.file(NARRATOR, DIARY), diary);

    // A later run adds its own entry, and the same reports give the same bytes.
    world.run_a(vec![report(8, "r1")]);
    world.deliver();
    world.step_narrator();
    assert_eq!(world.diary().len(), 2);
    let again = World::new(true);
    again.run_a(vec![report(7, "r0")]);
    again.deliver();
    again.step_narrator();
    assert_eq!(again.file(NARRATOR, DIARY), diary);
}

#[test]
fn narrator_without_opt_in_receives_nothing() {
    let world = World::new(false);
    world.run_a(vec![report(7, "r0")]);
    world.deliver();
    assert_eq!(world.ended(), ["permission_denied"]);
    assert_eq!(world.step_narrator(), 0);
    assert!(world.file(NARRATOR, DIARY).is_empty());
}
