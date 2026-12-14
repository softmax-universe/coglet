//! Actual `cogletd --router-service` qualification of the opt-in fixed gateway
//! origin (`TargetPin.gateway_origin`) over encrypted iroh, a real SIGKILL and
//! the real native WAMR engine. Synthetic fixtures only: the guest requests
//! `llm.complete` but no gateway, provider, network peer or secret exists.
//!
//! Scope: the configured daemon adopts the pin from its on-disk config, runs a
//! pinned guest, exposes the pending-LLM record at `@step/N`, refuses signed
//! successor patches that change code, manifest or auxiliary tree, keeps the
//! original receipts reconcilable, and cannot be disabled or rebound across
//! restart. The unpinned positive control proves the same patches are otherwise
//! admitted. This is not a configured or qualified shipping gateway host.
#![cfg(all(target_os = "linux", feature = "device", feature = "native-engine"))]
use coglet_mock::hub::MockHub;
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::code_tree_hash,
    signing,
    transport::Session,
    wire,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[allow(dead_code)]
#[path = "../support/manage_tail_daemon.rs"]
mod support;
use support::{Daemon, correlation, hash, identity, patch_at, session};

#[path = "../support/gateway_configured_host.rs"]
mod configured_host;

const TICKET: &str = "abababababababababababababababab";

#[path = "../support/managed_catalog_daemon.rs"]
mod managed_catalog_daemon;
const METHODS: [&str; 9] = [
    "manage.patch",
    "hub.install",
    "hub.start",
    "hub.status",
    "hub.receipt",
    "manage.read",
    "hub.inbox",
    "manage.pause",
    "manage.step",
];

/// A synthetic native guest whose single step requests `llm.complete` and logs.
fn guest(prompt: &str) -> (Vec<u8>, Value) {
    let request = json!({"id":"4".repeat(32),"correlation_id":"4".repeat(32),
        "capability":"llm.complete","model":"subscription","input":{"prompt":prompt}});
    let request_bytes = coglet_runtime::cbor(&request).unwrap();
    let log_bytes = coglet_runtime::cbor(
        &json!({"level":"info","message":"synthetic origin control","fields":{}}),
    )
    .unwrap();
    assert!(request_bytes.len() < 512);
    let escape = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|b| format!("\\{b:02x}"))
            .collect::<String>()
    };
    let wasm = wat::parse_str(format!(
        r#"(module
      (import "coglet_v0" "llm" (func $llm (param i32 i32) (result i32)))
      (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
      (memory (export "memory") 1 2)
      (data (i32.const 0) "{}") (data (i32.const 512) "{}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 4096)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
        i32.const 0 i32.const {} call $llm drop
        i32.const 512 i32.const {} call $log drop i32.const 0))"#,
        escape(&request_bytes),
        escape(&log_bytes),
        request_bytes.len(),
        log_bytes.len()
    ))
    .unwrap();
    (wasm, request)
}

/// Complete installed `/code` file map (hex values) for a guest and compute budget.
fn files(coglet: &str, wasm: &[u8], compute: u64, aux: Option<&[u8]>) -> BTreeMap<String, String> {
    let record = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),
        "policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),
        "original_sha256":hash(wasm),"rewritten_sha256":hash(wasm)});
    let manifest = json!({"version":"1.0","id":coglet,"subscriptions":[],"required_capabilities":[],
        "exclusive_outputs":[],"budgets":{"compute":compute,"compute_mode":coglet_engine_wamr::COMPUTE_MODE,
        "memory_pages":2,"wall_time_us":2_000_000,"max_events":16,"host_bytes":65536}});
    let mut files = BTreeMap::from([
        ("bin/step.wasm".into(), hex::encode(wasm)),
        (
            "build/provenance.cbor".into(),
            hex::encode(wire::encode(&record).unwrap()),
        ),
        (
            "manifest.json".into(),
            hex::encode(serde_json::to_vec(&manifest).unwrap()),
        ),
    ]);
    if let Some(aux) = aux {
        files.insert("payload".into(), hex::encode(aux));
    }
    files
}

/// Operator-derived fixed-origin pin of one exact file map and trace.
fn origin(coglet: &str, trace: &str, files: &BTreeMap<String, String>) -> Value {
    let manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    json!({"trace_id":trace,"coglet":coglet,
        "code_hash":hash(&hex::decode(&files["bin/step.wasm"]).unwrap()),
        "manifest_hash":coglet_runtime::digest(&coglet_runtime::cbor(&manifest).unwrap()),
        "code_tree_hash":code_tree_hash(files).unwrap()})
}

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
    hub: MockHub,
    hub_key: SecretKey,
    device: iroh::EndpointId,
    coglet: String,
    delegation: Value,
    config: Value,
    config_path: PathBuf,
    n: u64,
}

impl Rig {
    async fn new(seed: u8, trace: &str, gateway_origin: Option<Value>) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("gateway-origin-")
            .tempdir()
            .unwrap();
        let root = dir.path().to_owned();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let hub_key = SecretKey::from_bytes(&[seed; 32]);
        let device_key = SecretKey::from_bytes(&[seed + 1; 32]);
        let coglet_key = SecretKey::from_bytes(&[seed + 2; 32]);
        let coglet = format!("coglet:{}", coglet_key.public());
        let device = device_key.public();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires = now + 3600;
        let hub = MockHub::with_clock(hub_key.clone(), Arc::new(move || Some(now)))
            .await
            .unwrap();
        let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.to_string(),
            "coglet":coglet,"generation":9,"expires":expires,"methods":METHODS});
        let delegation = json!({"statement":statement,"signer":coglet_key.public().to_string(),
            "signature":hex::encode(coglet_key.sign(&signing::preimage("delegation",&statement).unwrap()).to_bytes())});
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path).unwrap();
            authority.open_window(Duration::from_secs(60)).unwrap();
            let grants: Vec<_> = METHODS
                .iter()
                .map(|m| Grant {
                    method: (*m).into(),
                    target: Some(coglet.clone()),
                    expires,
                    generation: 7,
                })
                .collect();
            let invite = authority
                .issue_invite(hub.id(), Duration::from_secs(60), grants.clone())
                .unwrap();
            authority.enroll(hub.id(), Some(&invite)).unwrap();
            let scope = Scope {
                actor: format!("hub:{}", hub.id()),
                ticket: Some(TICKET.into()),
            };
            for grant in &grants {
                authority.provision_scope(hub.id(), &scope, grant).unwrap();
            }
            authority
                .accept_delegation(hub.id(), device, &coglet, &delegation, || Some(now))
                .unwrap();
        }
        let invite = hub
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        identity(&root.join("identity"), &device_key);
        std::fs::write(root.join("kill.json"), br#"{"latched":false}"#).unwrap();
        let mut target = json!({"grant_generation":7,"delegation_generation":9,
            "manage":{"read_paths":["/data/","@step/"],"write_paths":[]},
            "native_schedule":{"trace_id":trace,"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536}});
        if let Some(pin) = gateway_origin {
            target["gateway_origin"] = pin;
        }
        let config = json!({"hub":hub.id().to_string(),"device":device.to_string(),
            "identity_path":root.join("identity"),"authority_path":authority_path,
            "validator_path":root.join("no-git-validator"),"wal_root":root.join("wal"),
            "quarantine":root.join("quarantine"),"catalog":[],
            "grants":{"coglet":coglet,"operations":["llm.complete"],"resources":[]},
            "kill_switch":root.join("kill.json"),"hub_addr":hub.addr().ip_addrs().next().unwrap(),
            "invite":invite,"targets":{(coglet.clone()):target}});
        let config_path = root.join("router.json");
        let rig = Self {
            _dir: dir,
            root,
            hub,
            hub_key,
            device,
            coglet,
            delegation,
            config,
            config_path,
            n: 0x100,
        };
        rig.write_config();
        rig
    }
    fn write_config(&self) {
        std::fs::write(&self.config_path, serde_json::to_vec(&self.config).unwrap()).unwrap();
    }
    fn wal(&self) -> PathBuf {
        self.root
            .join("wal")
            .join(coglet_runtime::digest(self.coglet.as_bytes()))
            .join("state.wal")
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.n += 1;
        json!({"correlation_id":correlation(self.n),"method":method,"target":self.coglet,"params":params,
            "context":{"actor":format!("hub:{}",self.hub_key.public()),"ticket":TICKET},"timeout_ms":10000})
    }
    async fn call(&mut self, s: &Session, method: &str, params: Value) -> Value {
        let request = self.request(method, params);
        s.request(request).await.unwrap()
    }
    async fn patch(&mut self, s: &Session, bytes: &[u8]) -> Value {
        let request = self.request(
            "manage.patch",
            json!({"size":bytes.len(),"sha256":hash(bytes)}),
        );
        let reply = s.patch(request.clone(), &mut &*bytes).await.unwrap();
        assert!(
            matches!(reply["type"].as_str(), Some("reply" | "error")),
            "{reply}"
        );
        json!({"request":request,"reply":reply})
    }
    /// Terminal `hub.receipt` of an original operation (never a new operation).
    async fn terminal(&mut self, s: &Session, id: &str) -> Value {
        let actor = format!("hub:{}", self.hub_key.public());
        self.terminal_as(s, id, &actor).await
    }
    async fn terminal_as(&mut self, s: &Session, id: &str, actor: &str) -> Value {
        for _ in 0..600 {
            let mut request = self.request("hub.receipt", json!({"operation_id":id}));
            request["context"]["actor"] = json!(actor);
            let r = s.request(request).await.unwrap();
            assert_eq!(r["type"], "reply", "{r}");
            if r["result"]["state"] != "queued" {
                return r["result"].clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("operation {id} never terminalized")
    }
    async fn status(&mut self, s: &Session) -> Value {
        let r = self.call(s, "hub.status", json!({})).await;
        assert_eq!(r["type"], "reply", "{r}");
        r["result"].clone()
    }
    async fn read(&mut self, s: &Session, path: &str) -> String {
        let (mut text, mut offset) = (String::new(), 0u64);
        loop {
            let r = self
                .call(
                    s,
                    "manage.read",
                    json!({"path":path,"offset":offset,"limit":65536}),
                )
                .await;
            assert_eq!(r["type"], "reply", "{r}");
            text.push_str(r["result"]["text"].as_str().unwrap());
            if r["result"]["eof"] == true {
                return text;
            }
            offset = r["result"]["next_offset"].as_u64().unwrap();
        }
    }
    async fn connect(&self, child: &mut Daemon) -> Session {
        session(&self.hub, self.device, child).await
    }
    /// SIGKILL, wait for transport retirement, then reopen with committed enrollment.
    async fn restart(&mut self, mut child: Daemon, log: &str) -> Daemon {
        child.kill();
        tokio::time::timeout(Duration::from_secs(50), async {
            while self.hub.session(self.device).await.is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("SIGKILL transport retires");
        self.config["invite"] = Value::Null;
        self.write_config();
        Daemon::spawn(&self.config_path, &self.root.join(log))
    }
    /// Run the installed daemon on the current config and require refusal before serving.
    fn refused_start(&self, log: &str) -> String {
        let log = self.root.join(log);
        let mut child = Command::new(env!("CARGO_BIN_EXE_cogletd"))
            .arg("--router-service")
            .arg(&self.config_path)
            .env("TOKIO_WORKER_THREADS", "2")
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(!status.success(), "refused daemon must not exit success");
                return std::fs::read_to_string(&log).unwrap();
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "daemon kept running instead of refusing: {}",
                    std::fs::read_to_string(&log).unwrap_or_default()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Patch, install, start and one pending-LLM step; returns the three original
/// operation replies, the step number and the exact `@step/N` record text.
struct Started {
    patch: Value,
    install: Value,
    start: Value,
    step: u64,
    record: String,
    tree: String,
}
async fn bring_up(rig: &mut Rig, s: &Session, files: BTreeMap<String, String>) -> Started {
    let actor = format!("hub:{}", rig.hub_key.public());
    let message = json!({"id":correlation(0x900),"sender":actor,"event":{"source":actor,
        "kind":"test.message","seq":1,"logical_time":1,"payload":{},"correlation_id":correlation(0x901)}});
    bring_up_message(rig, s, files, message).await
}
async fn bring_up_message(
    rig: &mut Rig,
    s: &Session,
    files: BTreeMap<String, String>,
    message: Value,
) -> Started {
    let tree = code_tree_hash(&files).unwrap();
    let bytes = patch_at(&rig.hub_key, &rig.coglet, &files, &tree, None, 5);
    let patch = rig.patch(s, &bytes).await;
    assert_eq!(patch["reply"]["result"]["state"], "applied", "{patch}");
    let install = rig.request(
        "hub.install",
        json!({"initial":tree,"delegation":rig.delegation}),
    );
    let install_reply = s.request(install.clone()).await.unwrap();
    assert_eq!(
        install_reply["result"]["state"], "applied",
        "{install_reply}"
    );
    let start = rig.request("hub.start", json!({}));
    let start_reply = s.request(start.clone()).await.unwrap();
    assert_eq!(start_reply["result"]["state"], "applied", "{start_reply}");
    let paused = rig.call(s, "manage.pause", json!({})).await;
    assert_eq!(paused["result"]["state"], "applied", "{paused}");
    // Ordinary frozen inbox admission, then one explicit step of the real guest.
    let actor = message["sender"].as_str().unwrap().to_owned();
    let mut inbox = rig.request(
        "hub.inbox",
        json!({"message":message,"actor":actor,"ticket":TICKET}),
    );
    inbox.as_object_mut().unwrap().remove("context");
    let inbox_reply = s.request(inbox).await.unwrap();
    let id = inbox_reply["result"]["operation_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{inbox_reply}"))
        .to_owned();
    assert_eq!(rig.terminal_as(s, &id, &actor).await["state"], "applied");
    let stepped = rig.call(s, "manage.step", json!({})).await;
    assert_eq!(
        stepped["result"]["receipt"]["state"], "applied",
        "{stepped}"
    );
    let step = stepped["result"]["step"].as_u64().unwrap();
    let record = rig.read(s, &format!("@step/{step}")).await;
    Started {
        patch,
        install: json!({"request":install,"reply":install_reply}),
        start: json!({"request":start,"reply":start_reply}),
        step,
        record,
        tree,
    }
}

fn assert_pending_record(started: &Started, trace: &str, pin_wasm: &[u8], request: &Value) {
    let record: Value = serde_json::from_str(&started.record).unwrap();
    assert_eq!(record["status"], "committed", "{record}");
    assert_eq!(record["trace_id"], trace);
    assert_eq!(record["code_hash"], hash(pin_wasm));
    assert_eq!(record["actions"], json!([]));
    assert_eq!(
        record["llm_requests"],
        json!([request]),
        "pending LLM request"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fixed_origin_daemon_adopts_pin_refuses_successors_and_stays_fixed_across_restart() {
    tokio::time::timeout(Duration::from_secs(200), async {
        let trace = "11".repeat(16);
        let (wasm, request) = guest("synthetic origin discovery");
        // Pre-patched baseline tree with no auxiliary file; the pin names exact bytes.
        let probe = Rig::new(0x40, &trace, None).await;
        let base = files(&probe.coglet, &wasm, 100_000, None);
        let pin = origin(&probe.coglet, &trace, &base);
        drop(probe);
        let mut rig = Rig::new(0x40, &trace, Some(pin.clone())).await;
        assert_eq!(rig.config["targets"][&rig.coglet]["gateway_origin"], pin);
        let mut child = Daemon::spawn(&rig.config_path, &rig.root.join("first.log"));
        let first = rig.connect(&mut child).await;
        let up = bring_up(&mut rig, &first, base.clone()).await;
        child.alive();
        assert_pending_record(&up, &trace, &wasm, &request);
        let status = rig.status(&first).await;
        assert_eq!(status["live_tree"], up.tree);
        assert_eq!(status["state"], "paused");

        // Signed successors: changed code, changed manifest, changed auxiliary tree.
        let (other_wasm, _) = guest("changed code under signed patch");
        let candidates = [
            ("code", files(&rig.coglet, &other_wasm, 100_000, None)),
            ("manifest", files(&rig.coglet, &wasm, 100_001, None)),
            (
                "aux-tree",
                files(&rig.coglet, &wasm, 100_000, Some(b"extra")),
            ),
        ];
        let mut refused = Vec::new();
        for (name, candidate) in &candidates {
            let tree = code_tree_hash(candidate).unwrap();
            assert_ne!(tree, up.tree, "{name} candidate must change the tree");
            let bytes = patch_at(
                &rig.hub_key,
                &rig.coglet,
                candidate,
                &tree,
                Some(&up.tree),
                6,
            );
            let sent = rig.patch(&first, &bytes).await;
            let id = sent["request"]["correlation_id"]
                .as_str()
                .unwrap()
                .to_owned();
            // Admission refusal: an immediate non-retryable conflict, never a half-applied
            // receipt. The identical class of patch is admitted by the unpinned control.
            assert_eq!(sent["reply"]["type"], "error", "{name}: {sent}");
            assert_eq!(sent["reply"]["error"]["code"], "conflict", "{name}: {sent}");
            assert_eq!(sent["reply"]["error"]["retryable"], false, "{name}: {sent}");
            eprintln!("REFUSED {name}: {}", sent["reply"]);
            let probe = rig
                .call(&first, "hub.receipt", json!({"operation_id":id}))
                .await;
            assert_eq!(
                probe["error"]["code"], "not_found",
                "{name}: no operation: {probe}"
            );
            let live = rig.status(&first).await;
            assert_eq!(live["live_tree"], up.tree, "{name}");
            assert_eq!(live["generation"], 5, "{name}");
            assert_eq!(
                rig.read(&first, &format!("@step/{}", up.step)).await,
                up.record
            );
            refused.push((name, id));
        }
        // Original operation receipts remain exactly reconcilable.
        for (op, expected) in [
            (&up.patch["request"], &up.patch["reply"]),
            (&up.install["request"], &up.install["reply"]),
            (&up.start["request"], &up.start["reply"]),
        ] {
            let id = op["correlation_id"].as_str().unwrap();
            assert_eq!(rig.terminal(&first, id).await, expected["result"]);
        }

        // Actual restart with the identical config: fixed origin, record and receipts persist.
        let mut restarted = rig.restart(child, "restart.log").await;
        let second = rig.connect(&mut restarted).await;
        let status = rig.status(&second).await;
        assert_eq!(status["live_tree"], up.tree);
        assert_eq!(status["generation"], 5);
        assert_eq!(
            rig.read(&second, &format!("@step/{}", up.step)).await,
            up.record
        );
        for (op, expected) in [
            (&up.patch["request"], &up.patch["reply"]),
            (&up.install["request"], &up.install["reply"]),
        ] {
            let id = op["correlation_id"].as_str().unwrap();
            assert_eq!(rig.terminal(&second, id).await, expected["result"]);
        }
        for (name, id) in &refused {
            let probe = rig
                .call(&second, "hub.receipt", json!({"operation_id":id}))
                .await;
            assert_eq!(
                probe["error"]["code"], "not_found",
                "{name} after restart: {probe}"
            );
        }
        let tree = code_tree_hash(&candidates[0].1).unwrap();
        let bytes = patch_at(
            &rig.hub_key,
            &rig.coglet,
            &candidates[0].1,
            &tree,
            Some(&up.tree),
            7,
        );
        let sent = rig.patch(&second, &bytes).await;
        assert_eq!(sent["reply"]["error"]["code"], "conflict", "{sent}");
        assert_eq!(rig.status(&second).await["live_tree"], up.tree);
        assert_eq!(
            rig.read(&second, &format!("@step/{}", up.step)).await,
            up.record
        );

        // No disable and no rebind through the real daemon: both are refused before
        // serving and leave the retained WAL bytes untouched.
        restarted.kill();
        while rig.hub.session(rig.device).await.is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let wal = std::fs::read(rig.wal()).unwrap();
        let good = rig.config.clone();
        rig.config["targets"][&rig.coglet]
            .as_object_mut()
            .unwrap()
            .remove("gateway_origin");
        rig.write_config();
        let error = rig.refused_start("disabled.log");
        eprintln!("DISABLE REFUSED: {error}");
        assert!(
            error.contains("original WAL origin/catalog/profile pins differ from configuration"),
            "{error}"
        );
        assert_eq!(std::fs::read(rig.wal()).unwrap(), wal);
        rig.config = good.clone();
        let mut rebound = pin.clone();
        rebound["code_hash"] = json!("f".repeat(64));
        rig.config["targets"][&rig.coglet]["gateway_origin"] = rebound;
        rig.write_config();
        let error = rig.refused_start("rebound.log");
        eprintln!("REBIND REFUSED: {error}");
        assert!(
            error.contains("original WAL origin/catalog/profile pins differ from configuration"),
            "{error}"
        );
        assert_eq!(std::fs::read(rig.wal()).unwrap(), wal);

        // The exact original config is still adoptable after both refused starts.
        rig.config = good;
        rig.write_config();
        let mut again = Daemon::spawn(&rig.config_path, &rig.root.join("final.log"));
        let third = rig.connect(&mut again).await;
        assert_eq!(rig.status(&third).await["live_tree"], up.tree);
        assert_eq!(
            rig.read(&third, &format!("@step/{}", up.step)).await,
            up.record
        );
        again.kill();
    })
    .await
    .expect("bounded fixed-origin daemon qualification");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unpinned_daemon_control_admits_the_same_signed_successor_patches() {
    tokio::time::timeout(Duration::from_secs(200), async {
        let trace = "11".repeat(16);
        let (wasm, request) = guest("synthetic origin discovery");
        let mut rig = Rig::new(0x50, &trace, None).await;
        let base = files(&rig.coglet, &wasm, 100_000, None);
        let mut child = Daemon::spawn(&rig.config_path, &rig.root.join("first.log"));
        let first = rig.connect(&mut child).await;
        let up = bring_up(&mut rig, &first, base).await;
        // Same pending-LLM discovery works without a policy.
        assert_pending_record(&up, &trace, &wasm, &request);
        let (other_wasm, _) = guest("changed code under signed patch");
        // The same three classes the pinned daemon refuses, each admitted in turn here.
        let chain = [
            ("code", files(&rig.coglet, &other_wasm, 100_000, None)),
            ("manifest", files(&rig.coglet, &other_wasm, 100_001, None)),
            (
                "aux-tree",
                files(&rig.coglet, &other_wasm, 100_001, Some(b"extra")),
            ),
        ];
        let mut base_tree = up.tree.clone();
        for (generation, (name, next)) in (6u64..).zip(&chain) {
            let tree = code_tree_hash(next).unwrap();
            let bytes = patch_at(
                &rig.hub_key,
                &rig.coglet,
                next,
                &tree,
                Some(&base_tree),
                generation,
            );
            let sent = rig.patch(&first, &bytes).await;
            let id = sent["request"]["correlation_id"]
                .as_str()
                .unwrap()
                .to_owned();
            let receipt = rig.terminal(&first, &id).await;
            assert_eq!(
                receipt["state"], "applied",
                "positive control {name}: {receipt}"
            );
            let live = rig.status(&first).await;
            assert_eq!(live["live_tree"], tree, "{name}");
            assert_eq!(live["generation"], generation, "{name}");
            base_tree = tree;
        }
        child.alive();
    })
    .await
    .expect("bounded unpinned daemon control");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fixed_origin_config_mismatch_and_wrong_pin_are_refused_by_actual_daemon() {
    tokio::time::timeout(Duration::from_secs(150), async {
        let trace = "11".repeat(16);
        let (wasm, _) = guest("synthetic origin discovery");
        let probe = Rig::new(0x60, &trace, None).await;
        let base = files(&probe.coglet, &wasm, 100_000, None);
        let pin = origin(&probe.coglet, &trace, &base);
        drop(probe);
        // The configured trace must equal the native schedule trace.
        let mut skew = pin.clone();
        skew["trace_id"] = json!("22".repeat(16));
        let rig = Rig::new(0x60, &trace, Some(skew)).await;
        let error = rig.refused_start("trace-skew.log");
        eprintln!("TRACE SKEW REFUSED: {error}");
        assert!(
            error.contains("gateway origin configured target/schedule mismatch"),
            "{error}"
        );
        assert!(!rig.wal().exists());
        drop(rig);
        // A pin that does not name the signed patch's exact code is refused at install,
        // and the daemon leaves no unmanaged policy WAL.
        let mut wrong = pin.clone();
        wrong["code_tree_hash"] = json!("e".repeat(40));
        let mut rig = Rig::new(0x60, &trace, Some(wrong)).await;
        let mut child = Daemon::spawn(&rig.config_path, &rig.root.join("first.log"));
        let s = rig.connect(&mut child).await;
        let tree = code_tree_hash(&base).unwrap();
        let bytes = patch_at(&rig.hub_key, &rig.coglet, &base, &tree, None, 5);
        let sent = rig.patch(&s, &bytes).await;
        assert_eq!(sent["reply"]["result"]["state"], "applied", "{sent}");
        let install = rig.request(
            "hub.install",
            json!({"initial":tree,"delegation":rig.delegation}),
        );
        let reply = s.request(install.clone()).await.unwrap();
        let terminal = if reply["type"] == "reply" && reply["result"]["state"] == "queued" {
            rig.terminal(&s, install["correlation_id"].as_str().unwrap())
                .await
        } else {
            reply.clone()
        };
        eprintln!("WRONG PIN INSTALL: {terminal}");
        assert_ne!(terminal["state"], "applied", "{terminal}");
        assert_ne!(reply["result"]["state"], "applied", "{reply}");
        assert!(!rig.wal().exists() || std::fs::read(rig.wal()).unwrap().is_empty());
        child.alive();
    })
    .await
    .expect("bounded config-refusal daemon qualification");
}
