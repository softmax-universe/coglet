//! A host for tests: real Wasm in real `RuntimeService`s, with the rest of a
//! host (routing, `coglet.*` management, faults) in memory. A code change or a
//! restart opens a new service from the last committed files, timers and open
//! actions. A real host needs a journal checkpoint for that.
use coglet_kinds::manage::Info;
use coglet_runtime::{NativeEngine, RuntimeService, TrustedExtensionCatalog, cbor, digest};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Actions and events of the two namespaces, with the text fields of each.
const ACTIONS: &[(&str, &[&str])] = &[
    (
        "router.send",
        &["target_path", "kind", "payload_json", "correlation_id"],
    ),
    ("page.render", &["target", "text"]),
    ("coglet.create", &["name", "revision"]),
    ("coglet.copy", &["coglet", "name"]),
    ("coglet.start", &["coglet"]),
    ("coglet.stop", &["coglet"]),
    ("coglet.read", &["coglet"]),
    ("coglet.set_code", &["coglet", "revision", "expected"]),
    ("coglet.redeliver", &["coglet", "event_id"]),
    ("coglet.drop", &["coglet", "event_id"]),
];
const EVENTS: &[(&str, &[&str])] = &[
    (
        "router.message",
        &["sender_coglet_id", "sender_path", "kind", "payload_json"],
    ),
    ("page.submit", &["target", "text"]),
    (
        "coglet.faulted",
        &["coglet", "revision", "reason", "event_id", "fault_id"],
    ),
];

/// What Cogora gives an engine.
const RUNTIME_BYTES: u32 = 8 * 1024 * 1024;
const STACK_BYTES: u32 = 64 * 1024;

/// The manifest Group ships with, for the coglet `id`. Every coglet here runs under it.
fn manifest(id: &str) -> Value {
    let raw = include_str!("../../../../coglets/group/manifest.json");
    let mut manifest: Value = serde_json::from_str(raw).unwrap();
    manifest["id"] = json!(id);
    manifest
}

fn catalog() -> TrustedExtensionCatalog {
    let record = |fields: &[&str]| {
        let fields: Vec<_> = fields
            .iter()
            .map(|name| json!({"name": name, "optional": false, "type": {"op": "primitive", "name": "tstr"}}))
            .collect();
        json!({"op": "record", "fields": fields})
    };
    let units = ["router", "coglet", "page"].map(|ns| {
        let uri = |rule: &str| format!("https://example.invalid/{ns}/1#{rule}");
        let mut rules = Map::from_iter([("outcome".into(), record(&["status", "payload_json"]))]);
        let mut schemas = Map::from_iter([(uri("outcome"), json!("outcome"))]);
        let mut operations = Map::new();
        for (list, direction) in [(ACTIONS, "action"), (EVENTS, "event")] {
            for (name, fields) in list.iter().filter(|(n, _)| n.split('.').next() == Some(ns)) {
                rules.insert((*name).into(), record(fields));
                schemas.insert(uri(name), json!(name));
                let mut op = json!({"entry": format!("{ns}.catalog"), "direction": direction,
                    "input": uri(name), "resources": [], "single_owner": true});
                if direction == "action" {
                    op["output"] = json!(uri("outcome"));
                }
                operations.insert((*name).into(), op);
            }
        }
        let raw = json!({"version": 1, "namespace": ns, "entries": {format!("{ns}.catalog"): []},
            "schemas": schemas, "operations": operations, "rules": rules})
        .to_string();
        TrustedExtensionCatalog::from_pinned_bytes(raw.as_bytes(), &digest(raw.as_bytes())).unwrap()
    });
    TrustedExtensionCatalog::compose(units.into()).unwrap()
}

/// An engine takes a module of at most a quarter of its runtime bytes.
const SMALL: [(&str, &str); 4] = [
    ("CARGO_PROFILE_RELEASE_OPT_LEVEL", "s"),
    ("CARGO_PROFILE_RELEASE_LTO", "true"),
    ("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1"),
    ("CARGO_PROFILE_RELEASE_STRIP", "true"),
];

/// Builds a guest once per test process and makes its float operators deterministic.
pub fn build(package: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = root.join("target/guests");
    let status = Command::new("cargo")
        .current_dir(&root)
        .args([
            "rustc",
            "--locked",
            "--release",
            "--target",
            "wasm32-wasip1",
            "--lib",
            "-p",
            package,
        ])
        .args(["--", "-C", "link-arg=--max-memory=16777216"])
        .env("CARGO_TARGET_DIR", &out)
        .envs(SMALL)
        .status()
        .unwrap();
    assert!(status.success(), "{package} did not build");
    let file = format!("wasm32-wasip1/release/{}.wasm", package.replace('-', "_"));
    let wasm = std::fs::read(out.join(file)).unwrap();
    coglet_engine::nancanon::canonicalize(&wasm).unwrap().0
}
pub fn worker_wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| build("coglet-kinds-test-worker"))
}

/// One revision: a Wasm module and the JSON files next to it.
pub struct Code {
    pub wasm: &'static [u8],
    pub files: Value,
}

#[derive(Clone, Debug)]
enum Work {
    Event {
        kind: &'static str,
        payload: Value,
    },
    Outcome {
        id: String,
        result: Result<Value, Value>,
    },
}

struct Slot {
    path: String,
    owner: Option<String>,
    revision: String,
    state: &'static str,
    service: RuntimeService,
    engine: NativeEngine,
    dir: PathBuf,
    queue: VecDeque<Work>,
    held: Option<(String, Work)>,
    /// Files from before a delivery whose step failed.
    undo: Option<BTreeMap<String, String>>,
    open: BTreeMap<String, Value>,
    used: [BTreeSet<String>; 2],
    seq: u64,
    steps: u64,
}

pub struct Host {
    dir: tempfile::TempDir,
    pub codes: BTreeMap<String, Code>,
    slots: BTreeMap<String, Slot>,
    pub now: u64,
    count: u64,
    /// Messages to paths that are no coglet: the outside callers.
    pub outside: Vec<(String, String, Value)>,
    pub faults: Vec<(String, String)>,
    /// Reopen every coglet from its committed state after every step.
    pub restarts: bool,
    pub check_wal: bool,
    pub steps: u64,
    /// Synthetic routing denial, without changing production ACLs.
    pub denied_sends: BTreeSet<String>,
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap().into()
}

impl Host {
    pub fn new(codes: impl IntoIterator<Item = (&'static str, Code)>) -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            codes: codes.into_iter().map(|(n, c)| (n.into(), c)).collect(),
            slots: BTreeMap::new(),
            now: 1_000_000,
            count: 0,
            outside: Vec::new(),
            faults: Vec::new(),
            restarts: false,
            check_wal: false,
            steps: 0,
            denied_sends: BTreeSet::new(),
        }
    }

    fn open(
        &self,
        id: &str,
        revision: &str,
        dir: &Path,
        old: Option<&Slot>,
    ) -> (RuntimeService, NativeEngine) {
        let code = &self.codes[revision];
        let mut manifest = manifest(id);
        if code.files["settings.json"]["cogent"].is_string() {
            manifest["subscriptions"]
                .as_array_mut()
                .unwrap()
                .push(json!("page.submit"));
            manifest["required_capabilities"]
                .as_array_mut()
                .unwrap()
                .push(json!("page.render"));
            manifest["required_capabilities"]
                .as_array_mut()
                .unwrap()
                .push(json!("page.submit"));
        }
        if code.files["audit_only"] == true {
            manifest["required_capabilities"]
                .as_array_mut()
                .unwrap()
                .retain(|c| c != "page.render");
        }
        let unknown = "0".repeat(64);
        let provenance = json!({"version": "2.0", "source_tree": unknown, "recipe_sha256": unknown,
            "policy_sha256": unknown, "transform_sha256": unknown,
            "original_sha256": digest(code.wasm), "rewritten_sha256": digest(code.wasm)});
        let mut files = BTreeMap::from([
            ("/code/bin/step.wasm".to_owned(), hex::encode(code.wasm)),
            (
                "/code/build/provenance.cbor".to_owned(),
                hex::encode(cbor(&provenance).unwrap()),
            ),
        ]);
        for (name, value) in code.files.as_object().unwrap() {
            files.insert(format!("/code/{name}"), hex::encode(value.to_string()));
        }
        let mut timers = Vec::new();
        if let Some(old) = old {
            let snapshot = old.service.state_snapshot();
            let committed = old.undo.clone().unwrap_or(snapshot.files);
            files.extend(
                committed
                    .into_iter()
                    .filter(|(p, _)| p.starts_with("/data/")),
            );
            timers = snapshot.pending_timers;
        }
        let [actions, all_timers] = old.map(|o| o.used.clone()).unwrap_or_default();
        let setup = json!({
            "manifest": manifest,
            "initial_files": files,
            "initial_effect_ids": {"actions": actions, "timers": all_timers, "llm_requests": []},
            "initial_actions": old.map(|o| o.open.values().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "initial_timers": timers, "initial_llm_requests": [], "initial_inbox_wakes": [],
        });
        let mut service =
            RuntimeService::open_with_catalog(&dir.join("wal"), &setup, 64, catalog()).unwrap();
        // Actions still open were carried out before the reopen.
        service.take_dispatches(self.now).unwrap();
        let engine = NativeEngine::new(
            code.wasm.to_vec(),
            &setup["manifest"]["budgets"],
            RUNTIME_BYTES,
            STACK_BYTES,
        )
        .unwrap();
        (service, engine)
    }

    fn fresh_dir(&mut self) -> PathBuf {
        self.count += 1;
        let dir = self.dir.path().join(self.count.to_string());
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn reopen(&mut self, id: &str, revision: &str) {
        if self.check_wal {
            self.replay_wal(id);
        }
        let dir = self.fresh_dir();
        let (service, engine) = self.open(id, revision, &dir, Some(&self.slots[id]));
        let slot = self.slots.get_mut(id).unwrap();
        std::fs::remove_dir_all(&slot.dir).unwrap();
        (slot.service, slot.engine, slot.dir, slot.revision) =
            (service, engine, dir, revision.into());
        slot.seq = 0;
        if self.check_wal {
            self.replay_wal(id);
        }
    }

    /// Creates a coglet, or finds the one with this path.
    pub fn create(&mut self, path: &str, revision: &str, owner: Option<&str>) -> String {
        let id = format!("coglet:{}", digest(path.as_bytes()));
        if !self.slots.contains_key(&id) {
            let dir = self.fresh_dir();
            let (service, engine) = self.open(&id, revision, &dir, None);
            let slot = Slot {
                path: path.into(),
                owner: owner.map(Into::into),
                revision: revision.into(),
                state: "stopped",
                service,
                engine,
                dir,
                queue: VecDeque::new(),
                held: None,
                undo: None,
                open: BTreeMap::new(),
                used: Default::default(),
                seq: 0,
                steps: 0,
            };
            self.slots.insert(id.clone(), slot);
        }
        id
    }
    pub fn start(&mut self, id: &str) {
        self.slots.get_mut(id).unwrap().state = "running";
    }
    pub fn set_code(&mut self, id: &str, revision: &str) {
        self.reopen(id, revision);
    }
    /// Makes one coglet the owner of another.
    #[allow(dead_code)]
    pub fn give(&mut self, id: &str, owner: &str) {
        self.slots.get_mut(id).unwrap().owner = Some(owner.into());
    }
    /// The state a coglet built on `step::run` saved.
    pub fn state(&self, path: &str) -> Value {
        let slot = self.slots.values().find(|s| s.path == path).unwrap();
        let files = slot.service.state_snapshot().files;
        serde_json::from_slice::<Value>(&hex::decode(&files["/data/state.json"]).unwrap()).unwrap()
            ["state"]
            .take()
    }

    #[allow(dead_code)]
    pub fn files(&self, id: &str) -> BTreeMap<String, String> {
        self.slots[id].service.state_snapshot().files
    }

    /// Replays the actual WAL, without replacing it with exported files.
    #[allow(dead_code)]
    pub fn replay_wal(&self, id: &str) {
        let slot = &self.slots[id];
        // Recover a copy of the log, as after a crash of the process that holds it.
        let copy = tempfile::tempdir().unwrap();
        for entry in std::fs::read_dir(&slot.dir).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), copy.path().join(entry.file_name())).unwrap();
        }
        let recovered = RuntimeService::open_with_catalog(
            &copy.path().join("wal"),
            slot.service.managed_setup(),
            64,
            catalog(),
        )
        .unwrap();
        let before = slot.service.state_snapshot();
        let after = recovered.state_snapshot();
        assert_eq!(before.files, after.files);
        assert_eq!(before.pending_timers, after.pending_timers);
    }

    #[allow(dead_code)]
    pub fn redeliver(&mut self, id: &str) {
        let slot = self.slots.get_mut(id).unwrap();
        let (_, work) = slot.held.take().expect("failed delivery");
        slot.queue.push_front(work);
    }

    /// Queues a message; one to an unknown path is kept in `outside`.
    pub fn send(&mut self, from: &str, to: &str, kind: &str, body: Value) {
        let Some(slot) = self.slots.values_mut().find(|s| s.path == to) else {
            // Outside peers implement the existing step health contract too.
            if kind == "health.ping" {
                return self.send(to, from, "health.pong", body);
            }
            return self.outside.push((to.into(), kind.into(), body));
        };
        let from_id = format!("coglet:{}", digest(from.as_bytes()));
        slot.queue.push_back(Work::Event {
            kind: "router.message",
            payload: json!({
            "sender_coglet_id": from_id, "sender_path": from, "kind": kind,
            "payload_json": body.to_string()}),
        });
    }

    #[allow(dead_code)] // Used by the face audit fixture, not group tests.
    pub fn page_submit(&mut self, id: &str, target: &str, text: String) {
        self.slots
            .get_mut(id)
            .unwrap()
            .queue
            .push_back(Work::Event {
                kind: "page.submit",
                payload: json!({"target":target,"text":text}),
            });
    }

    /// Runs until `done`, moving the clock to the next timer when nothing is queued.
    pub fn until(&mut self, done: impl Fn(&Self) -> bool) {
        for _ in 0..3000 {
            if done(self) {
                return;
            }
            let ready = self
                .slots
                .iter()
                .filter(|(_, s)| s.state == "running")
                .find(|(_, s)| !s.queue.is_empty() || s.service.queued() > 0)
                .map(|(id, _)| id.clone());
            if let Some(id) = ready {
                self.step(&id);
                continue;
            }
            let next = self
                .slots
                .values()
                .filter(|s| s.state == "running")
                .flat_map(|s| s.service.state_snapshot().pending_timers)
                .filter_map(|t| t["at"].as_u64())
                .min();
            self.now = self.now.max(next.expect("nothing left to run"));
            for slot in self.slots.values_mut().filter(|s| s.state == "running") {
                slot.service.queue_due_timers(self.now).unwrap();
            }
        }
        panic!(
            "still not done; outside: {:?}, faults: {:?}",
            self.outside, self.faults
        );
    }

    fn step(&mut self, id: &str) {
        self.now += 1000;
        self.count += 1;
        let (now, count) = (self.now, self.count);
        let slot = self.slots.get_mut(id).unwrap();
        // Timer wakes already queued in the service go first.
        let work = if slot.service.queued() == 0 {
            slot.queue.pop_front()
        } else {
            None
        };
        let before = slot.service.state_snapshot().files;
        match &work {
            Some(Work::Event { kind, payload }) => {
                let source = format!(
                    "surface:{}",
                    digest(format!("coglet-hosted-surface-v1:{id}").as_bytes())
                );
                slot.service.deliver_event(&json!({"source": source, "kind": kind, "seq": slot.seq,
                    "logical_time": now, "payload": payload, "correlation_id": format!("{count:032x}")})).unwrap();
            }
            Some(Work::Outcome { id, result }) => {
                let correlation = &slot.open[id]["correlation_id"];
                let outcome = match result {
                    Ok(v) => json!({"id": id, "correlation_id": correlation, "status": "succeeded",
                        "result": {"status": "ok", "payload_json": v.to_string()}}),
                    Err(e) => {
                        json!({"id": id, "correlation_id": correlation, "status": "failed", "error": e})
                    }
                };
                slot.service.deliver_outcome(&outcome, now).unwrap();
            }
            None => {}
        }
        slot.seq += 1;
        slot.steps += 1;
        self.steps += 1;
        let seed =
            u64::from_str_radix(&digest(format!("{id}:{}", slot.steps).as_bytes())[..15], 16)
                .unwrap();
        let budgets = slot.service.managed_setup()["manifest"]["budgets"].clone();
        let context = json!({"trace_id": &id[7..39], "seed": seed, "logical_time": now, "budgets": budgets,
            "grants": slot.service.managed_setup()["manifest"]["required_capabilities"], "boundary": []});
        let result = slot
            .service
            .step_hosted(&context, &mut slot.engine)
            .unwrap()
            .unwrap();
        let record = &result["journal"];
        if record["status"] != "committed" {
            let event_id = format!("event-{count}");
            let held = slot.held.take().map(|(e, _)| e);
            let work = work.expect("only queued work fails in these tests");
            slot.state = "faulted";
            slot.held = Some((held.unwrap_or(event_id), work));
            let payload = json!({"coglet": id, "revision": slot.revision, "reason": record["failure"].to_string(),
                "event_id": slot.held.as_ref().unwrap().0, "fault_id": format!("fault-{count}")});
            self.faults.push((slot.path.clone(), slot.revision.clone()));
            let (owner, revision) = (slot.owner.clone(), slot.revision.clone());
            self.slots.get_mut(id).unwrap().undo = Some(before);
            self.reopen(id, &revision);
            self.slots.get_mut(id).unwrap().undo = None;
            // Reports repeat until consumed, so an owner can see one twice.
            if let Some(owner) = owner.and_then(|o| self.slots.get_mut(&o)) {
                for _ in 0..2 {
                    owner.queue.push_back(Work::Event {
                        kind: "coglet.faulted",
                        payload: payload.clone(),
                    });
                }
            }
            return;
        }
        slot.held = None;
        if let Some(Work::Outcome { id, .. }) = &work {
            slot.open.remove(id);
        }
        for timer in record["timers"].as_array().unwrap() {
            slot.used[1].insert(text(timer, "id"));
        }
        let actions = slot.service.take_dispatches(now).unwrap();
        for d in &actions {
            slot.used[0].insert(d.id.clone());
            slot.open.insert(d.id.clone(), d.action.clone());
        }
        let mut failed = BTreeSet::new();
        for d in actions {
            let args = &d.action["args"];
            let target = args["coglet"].as_str().unwrap_or_default().to_owned();
            let result = if !target.is_empty() && failed.contains(&target) {
                Err(
                    json!({"code": "unavailable", "message": "an earlier action failed", "retryable": true}),
                )
            } else {
                self.act(id, &d.operation, args)
            };
            if result.is_err() {
                failed.insert(target);
            }
            self.slots
                .get_mut(id)
                .unwrap()
                .queue
                .push_back(Work::Outcome { id: d.id, result });
        }
        if self.restarts {
            let revision = self.slots[id].revision.clone();
            if self.slots[id].service.queued() == 0 {
                self.reopen(id, &revision);
            }
        }
    }

    fn act(&mut self, me: &str, operation: &str, args: &Value) -> Result<Value, Value> {
        let error = |code: &str| json!({"code": code, "message": code, "retryable": false});
        let my_path = self.slots[me].path.clone();
        if operation == "page.render" {
            self.outside.push((my_path, operation.into(), args.clone()));
            return Ok(json!({}));
        }
        if operation == "router.send" {
            if self
                .denied_sends
                .contains(args["target_path"].as_str().unwrap_or_default())
            {
                return Err(error("permission_denied"));
            }
            let body = serde_json::from_str(args["payload_json"].as_str().unwrap()).unwrap();
            self.send(
                &my_path,
                args["target_path"].as_str().unwrap(),
                args["kind"].as_str().unwrap(),
                body,
            );
            return Ok(json!({"status": "delivered"}));
        }
        let id = if operation == "coglet.create" {
            let revision = text(args, "revision");
            if !self.codes.contains_key(&revision) {
                return Err(error("not_found"));
            }
            self.create(
                &format!("{my_path}/{}", text(args, "name")),
                &revision,
                Some(me),
            )
        } else {
            text(args, "coglet")
        };
        let slot = self
            .slots
            .get_mut(&id)
            .filter(|s| s.owner.as_deref() == Some(me));
        let slot = slot.ok_or_else(|| error("permission_denied"))?;
        match operation {
            "coglet.create" | "coglet.read" => {}
            "coglet.start" => slot.state = "running",
            "coglet.stop" => slot.state = "stopped",
            "coglet.redeliver" | "coglet.drop" => match &slot.held {
                Some((event, work)) if *event == text(args, "event_id") => {
                    if operation == "coglet.redeliver" {
                        slot.queue.push_front(work.clone());
                    } else {
                        slot.held = None;
                    }
                }
                _ => return Err(error("not_found")),
            },
            "coglet.set_code" => {
                let revision = text(args, "revision");
                if slot.revision != text(args, "expected") {
                    return Err(error("conflict"));
                }
                let contract = |r: &str| self.codes.get(r).map(|c| &c.files["contract.json"]);
                if contract(&revision).is_none() || contract(&revision) != contract(&slot.revision)
                {
                    return Err(error("invalid_argument"));
                }
                self.reopen(&id, &revision);
            }
            other => panic!("unexpected {other}"),
        }
        let slot = &self.slots[&id];
        Ok(serde_json::to_value(Info {
            coglet: id.clone(),
            path: slot.path.clone(),
            revision: slot.revision.clone(),
            state: slot.state.into(),
        })
        .unwrap())
    }
}
