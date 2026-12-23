//! The compiled narrator's opt-in compaction `llm.complete` through the production
//! `coglet-hub serve` binary: its gateway worker, `HttpInferenceTransport`, a broker
//! subprocess and a loopback fake provider. The receiver is the real `cogletd` router
//! service (run in-process) with the native engine. Canary key, no real provider.
#![cfg(unix)]
use coglet_mock::hub::MockHub;
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::{Patch, code_tree_hash},
    signing,
    transport::Session,
    wire,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const TICKET: &str = "abababababababababababababababab";
const SUMMARY: &str = "I built a red moon.";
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

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn id(n: u64) -> String {
    format!("{n:032x}")
}
fn private(path: &Path, bytes: &[u8], mode: u32) {
    std::fs::write(path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}
fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn narrator_wasm() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
        .join("narrator-guest");
    let status = Command::new(env!("CARGO"))
        .current_dir(&root)
        .args(["rustc", "--locked", "-p", "coglet-narrator", "--lib"])
        .args(["--release", "--target", "wasm32-wasip1", "--"])
        .args(["-C", "link-arg=--max-memory=16777216"])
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

/// The installed `/code` map for the narrator, with its shipped manifest plus the grant.
fn code_files(coglet: &str, wasm: &[u8]) -> (BTreeMap<String, String>, Value) {
    let mut manifest: Value =
        serde_json::from_str(include_str!("../../../../coglets/narrator/manifest.json")).unwrap();
    manifest["id"] = json!(coglet);
    manifest["required_capabilities"] = json!(["llm.complete"]);
    manifest["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
    manifest["budgets"]["wall_time_us"] = json!(30_000_000);
    let build = json!({"version":"2.0","source_tree":"aa".repeat(32),
        "recipe_sha256":"bb".repeat(32),"policy_sha256":"cc".repeat(32),
        "transform_sha256":"dd".repeat(32),"original_sha256":hash(wasm),
        "rewritten_sha256":hash(wasm)});
    let files = BTreeMap::from([
        ("bin/step.wasm".to_owned(), hex::encode(wasm)),
        (
            "build/provenance.cbor".to_owned(),
            hex::encode(wire::encode(&build).unwrap()),
        ),
        (
            "manifest.json".to_owned(),
            hex::encode(serde_json::to_vec(&manifest).unwrap()),
        ),
    ]);
    (files, manifest)
}

/// The real router service on its own thread. It ends when its hub closes the connection.
struct Device(Option<JoinHandle<Result<(), String>>>);
impl Device {
    fn start(config: &Path, value: &Value) -> Self {
        private(config, &serde_json::to_vec(value).unwrap(), 0o600);
        let path = config.to_str().unwrap().to_owned();
        Self(Some(std::thread::spawn(move || {
            coglet_runtime::router_service::run(&path)
        })))
    }
    fn alive(&mut self) {
        if self.0.as_ref().unwrap().is_finished() {
            panic!(
                "receiver exited: {:?}",
                self.0.take().unwrap().join().unwrap()
            );
        }
    }
    async fn ended(mut self) {
        let thread = self.0.take().unwrap();
        tokio::time::timeout(Duration::from_secs(60), async {
            while !thread.is_finished() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("receiver stops after its hub closes");
        let _ = thread.join().unwrap();
    }
}

/// The production Hub binary with captured output.
struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Loopback provider that sees the real request and echoes the key back where a careless
/// host could retain it: an ignored success field, or a decline body with a billing link.
struct FakeProvider {
    endpoint: String,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}
impl Drop for FakeProvider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.join.take().unwrap().join();
    }
}
impl FakeProvider {
    fn start(canary: String, status: u16) -> Self {
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        tcp.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1/chat/completions", tcp.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, stopped) = (requests.clone(), stop.clone());
        let join = std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = tcp.accept() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut chunk = [0; 1024];
                let (headers, body) = loop {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0 && raw.len() < 1 << 20);
                    raw.extend_from_slice(&chunk[..n]);
                    let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let headers = String::from_utf8(raw[..end].to_vec()).unwrap();
                    let length: usize = headers
                        .lines()
                        .find_map(|l| {
                            let (name, value) = l.split_once(": ")?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.parse().unwrap())
                        })
                        .unwrap();
                    if raw.len() >= end + 4 + length {
                        break (headers, serde_json::from_slice(&raw[end + 4..]).unwrap());
                    }
                };
                seen.lock().unwrap().push((headers, body));
                let reply = if status == 200 {
                    json!({"debug":canary,"choices":[{"message":{"content":SUMMARY},
                        "finish_reason":"stop"}],
                        "usage":{"prompt_tokens":2,"completion_tokens":1}})
                } else {
                    json!({"error":{"message":format!(
                        "declined key {canary}; fix at https://billing.invalid/keys?key={canary}")}})
                }
                .to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        Self {
            endpoint,
            requests,
            stop,
            join: Some(join),
        }
    }
}

fn assert_no_canary(what: &str, bytes: &[u8], canary: &str) {
    for needle in [canary.to_owned(), hex::encode(canary)] {
        assert!(
            !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
            "key in {what}"
        );
    }
}
/// Every retained regular file: daemon output, ledgers, stores, WAL and trace exports.
fn scan(root: &Path, canary: &str) -> Vec<PathBuf> {
    let mut scanned = Vec::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            scanned.extend(scan(&entry.path(), canary));
        } else if !kind.is_socket() {
            assert!(kind.is_file(), "{}", entry.path().display());
            // SQLite may unlink a journal between the listing and the read.
            if let Ok(bytes) = std::fs::read(entry.path()) {
                assert_no_canary(&entry.path().display().to_string(), &bytes, canary);
                scanned.push(entry.path());
            }
        }
    }
    scanned
}

struct Rig {
    root: PathBuf,
    hub_key: SecretKey,
    hub: MockHub,
    device: iroh::EndpointId,
    coglet: String,
    coglet_key: SecretKey,
    actor: String,
    config: Value,
    n: u64,
}
impl Rig {
    fn delegation(&self, generation: u64, methods: &[&str]) -> Value {
        let statement = json!({"purpose":"delegation","hub":self.hub.id().to_string(),
            "device":self.device.to_string(),"coglet":self.coglet,"generation":generation,
            "expires":now() + 3600,"methods":methods});
        let signature = self
            .coglet_key
            .sign(&signing::preimage("delegation", &statement).unwrap());
        json!({"statement":statement,"signer":self.coglet_key.public().to_string(),
            "signature":hex::encode(signature.to_bytes())})
    }
    fn start_device(&self) -> Device {
        Device::start(&self.root.join("router.json"), &self.config)
    }
    async fn connect(&self, device: &mut Device) -> Session {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                device.alive();
                if let Some(s) = self.hub.session(self.device).await {
                    return s;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("receiver connects")
    }
    async fn disconnect(&self, session: Session, device: Device) {
        session.close(0, b"test handoff");
        device.ended().await;
        tokio::time::timeout(Duration::from_secs(50), async {
            while self.hub.session(self.device).await.is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("old session retires");
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.n += 1;
        json!({"correlation_id":id(self.n),"method":method,"target":self.coglet,"params":params,
            "context":{"actor":format!("hub:{}",self.hub_key.public()),"ticket":TICKET},
            "timeout_ms":30000})
    }
    async fn call(&mut self, s: &Session, method: &str, params: Value) -> Value {
        let request = self.request(method, params);
        let reply = s.request(request).await.unwrap();
        assert_eq!(reply["type"], "reply", "{method}: {reply}");
        reply["result"].clone()
    }
    async fn read(&mut self, s: &Session, path: &str) -> String {
        let (mut out, mut offset) = (String::new(), 0);
        loop {
            let page = self
                .call(
                    s,
                    "manage.read",
                    json!({"path":path,"offset":offset,"limit":65536}),
                )
                .await;
            out.push_str(page["text"].as_str().unwrap());
            if page["eof"] == true {
                return out;
            }
            offset = page["next_offset"].as_u64().unwrap();
        }
    }
    async fn step(&mut self, s: &Session) -> (u64, Value) {
        let stepped = self.call(s, "manage.step", json!({})).await;
        assert_eq!(stepped["receipt"]["state"], "applied", "{stepped}");
        let step = stepped["step"].as_u64().unwrap();
        let record: Value =
            serde_json::from_str(&self.read(s, &format!("@step/{step}")).await).unwrap();
        assert_eq!(record["status"], "committed", "{}", record["failure"]);
        (step, record)
    }
    /// Ordinary inbox admission of one narrator command, then one real guest step.
    async fn command(&mut self, s: &Session, seq: u64, command: Value) -> Value {
        let actor = self.actor.clone();
        let correlation = id(0x900 + seq);
        let message = json!({"id":correlation,"sender":actor,"event":{"source":actor,"seq":seq,
            "logical_time":seq,"kind":"narrator.command",
            "payload":{"version":1,"command":command},"correlation_id":correlation}});
        let mut inbox = self.request(
            "hub.inbox",
            json!({"message":message,"actor":actor,"ticket":TICKET}),
        );
        inbox.as_object_mut().unwrap().remove("context");
        let reply = s.request(inbox).await.unwrap();
        let operation = reply["result"]["operation_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}"))
            .to_owned();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let mut query = self.request("hub.receipt", json!({"operation_id":operation}));
                query["context"]["actor"] = json!(actor);
                let receipt = s.request(query).await.unwrap();
                if receipt["result"]["state"] != "queued" {
                    assert_eq!(receipt["result"]["state"], "applied", "{receipt}");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("inbox receipt");
        self.step(s).await.1
    }
}

fn file_json(record: &Value, path: &str) -> Value {
    let encoded = record["output_files"][path]
        .as_str()
        .unwrap_or_else(|| panic!("missing {path}"));
    serde_json::from_slice(&hex::decode(encoded).unwrap()).unwrap()
}
/// The record itself, and every file and log it carries, decoded.
fn scan_record(record: &Value, canary: &str) {
    assert_no_canary("journal record", record.to_string().as_bytes(), canary);
    for field in ["input_files", "output_files"] {
        for (path, encoded) in record[field].as_object().unwrap() {
            let bytes = hex::decode(encoded.as_str().unwrap()).unwrap();
            assert_no_canary(path, &bytes, canary);
        }
    }
}

/// One compaction summarization, dispatched once, answered with `status`.
async fn narrate(wasm: &[u8], status: u16) {
    // Short root: the readiness socket must fit in `sun_path`.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let hub_key = SecretKey::generate();
    let device_key = SecretKey::generate();
    let coglet_key = SecretKey::generate();
    let coglet = format!("coglet:{}", coglet_key.public());
    let device = device_key.public();
    // The gateway's dedicated sender, never the router identity itself.
    let actor = format!("hub:{}", SecretKey::generate().public());
    let trace = hash(coglet.as_bytes())[..32].to_owned();
    let expires = now() + 3600;
    let hub = MockHub::with_clock(hub_key.clone(), Arc::new(|| Some(now())))
        .await
        .unwrap();
    let (files, manifest) = code_files(&coglet, wasm);
    let tree = code_tree_hash(&files).unwrap();
    let pin = json!({"trace_id":trace,"coglet":coglet,"code_hash":hash(wasm),
        "manifest_hash":coglet_runtime::digest(&coglet_runtime::cbor(&manifest).unwrap()),
        "code_tree_hash":tree});
    let authority_path = root.join("authority.sqlite");
    let ready = root.join("r/s");
    private(&root.join("identity"), &device_key.to_bytes(), 0o600);
    private(&root.join("kill.json"), br#"{"latched":false}"#, 0o600);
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
    let config = json!({"hub":hub.id().to_string(),"device":device.to_string(),
        "identity_path":root.join("identity"),"authority_path":authority_path,
        "validator_path":root.join("no-git-validator"),"wal_root":root.join("wal"),
        "quarantine":root.join("quarantine"),
        "catalog":[{"events":[],"reads":[],"actions":["llm.complete"],"exclusive":[]}],
        "grants":{"coglet":coglet,"operations":["llm.complete"],"resources":[]},
        "kill_switch":root.join("kill.json"),"hub_addr":hub.addr().ip_addrs().next().unwrap(),
        "invite":invite,"readiness":{"socket":ready,"uid":unsafe{libc::geteuid()},"target":coglet},
        "targets":{(coglet.clone()):{"grant_generation":7,"delegation_generation":9,
            "manage":{"read_paths":["/data/","@step/","/logs/events.jsonl"],"write_paths":[]},
            "native_schedule":{"trace_id":trace,"seed":1,"runtime_bytes":67_108_864,
                "stack_bytes":1_048_576},
            "trace_archive":root.join("trace-receipts"),
            "gateway_origin":pin}}});
    let mut rig = Rig {
        root: root.clone(),
        hub_key,
        hub,
        device,
        coglet: coglet.clone(),
        coglet_key,
        actor: actor.clone(),
        config,
        n: 0x100,
    };
    let delegation = rig.delegation(9, &METHODS);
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
        let hub_id = rig.hub.id();
        let invite = authority
            .issue_invite(hub_id, Duration::from_secs(60), grants.clone())
            .unwrap();
        authority.enroll(hub_id, Some(&invite)).unwrap();
        let router = Scope {
            actor: format!("hub:{hub_id}"),
            ticket: Some(TICKET.into()),
        };
        for grant in &grants {
            authority.provision_scope(hub_id, &router, grant).unwrap();
            if ["hub.inbox", "manage.read", "hub.receipt"].contains(&grant.method.as_str()) {
                for ticket in [None, Some(TICKET.into())] {
                    let scope = Scope {
                        actor: actor.clone(),
                        ticket,
                    };
                    authority.provision_scope(hub_id, &scope, grant).unwrap();
                }
            }
        }
        authority
            .accept_delegation(hub_id, device, &coglet, &delegation, || Some(now()))
            .unwrap();
    }
    // The gateway requires the receiver's authority file itself to be private.
    std::fs::set_permissions(&authority_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    // Setup: install the compiled narrator and let it stage the request. No gateway yet.
    let mut receiver = rig.start_device();
    let s = rig.connect(&mut receiver).await;
    let bytes = patch(&rig.hub_key, &coglet, &files, &tree);
    let request = rig.request(
        "manage.patch",
        json!({"size":bytes.len(),"sha256":hash(&bytes)}),
    );
    let patched = s.patch(request, &mut &*bytes).await.unwrap();
    assert_eq!(patched["result"]["state"], "applied", "{patched}");
    for (method, params) in [
        (
            "hub.install",
            json!({"initial":tree,"delegation":delegation}),
        ),
        ("hub.start", json!({})),
        ("manage.pause", json!({})),
    ] {
        let result = rig.call(&s, method, params).await;
        assert_eq!(result["state"], "applied", "{method}: {result}");
    }
    rig.command(
        &s,
        1,
        json!({"op":"run_completion","run_id":"r0","coglet":"own","outcome":"completed",
            "at_ms":10,"facts":["built synthetic blue moon"]}),
    )
    .await;
    let staged = rig
        .command(
            &s,
            2,
            json!({"op":"summarize","own":"own","route":"narrator","llm_sender":actor,
                "runs_kept":1,"budget":1,"diary_lines":50,"batches":[
                    {"run_id":"old","seq":0,"cost":2,"text":"I built a red moon."},
                    {"run_id":"new","seq":1,"cost":99,"text":"newest batch"}]}),
        )
        .await;
    assert_eq!(staged["llm_requests"].as_array().unwrap().len(), 1);
    let llm = staged["llm_requests"][0].clone();
    assert_eq!(llm["capability"], "llm.complete");
    assert_eq!(llm["model"], "narrator");
    rig.disconnect(s, receiver).await;

    // The production Hub binary, with a fake `token-broker` on PATH.
    let canary = format!("canary-provider-key-{}", SecretKey::generate().public());
    let provider = FakeProvider::start(canary.clone(), status);
    let state = root.join("host");
    let bin = root.join("bin");
    for path in [&state, &bin] {
        std::fs::create_dir(path).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    private(
        &state.join("hub.key"),
        hex::encode(rig.hub_key.to_bytes()).as_bytes(),
        0o600,
    );
    private(
        &bin.join("token-broker"),
        b"#!/bin/sh\n[ \"$1 $2 $3 $6\" = 'exec --scope user/synthetic --' ] || exit 1\nshift 6\nprintf . >> \"$SYNTHETIC_COUNT\"\nSYNTHETIC_SECRET=\"$SYNTHETIC_CANARY\" exec \"$@\"\n",
        0o700,
    );
    let host_config = json!({
        "bind_loopback":true,
        "peers":[{"device":device.to_string(),"pre_enroll":true,"grants":[
            {"method":"hub.health","expires":expires,"generation":0}]}],
        // Registration only feeds the opt-in metadata export, the Hub's `console.json`.
        "coglets":[{"coglet":coglet,"device":device.to_string(),"grant_generation":1,
            "delegation":rig.delegation(1, &["hub.inbox"]),"events":[],"actions":[]}],
        "console":{"actor":actor,"targets":[coglet]},
        "gateway":{"device":device.to_string(),"actor":actor,"origin":pin,
            "authority_file":authority_path,"readiness_socket":ready,
            "runtime_uid":unsafe{libc::geteuid()},"grant_generation":7,"delegation_generation":9,
            "budget":100_000,"route":"narrator","provider":"pool","endpoint":provider.endpoint,
            "model":"synthetic","secret_name":"synthetic","broker_scope":"user/synthetic",
            "broker_env":"SYNTHETIC_SECRET","ceiling":50_000,"max_output_tokens":64,
            "max_prompt_bytes":16_384,"input_micro_per_token":1,"output_micro_per_token":1}});
    private(
        &root.join("host.json"),
        &serde_json::to_vec(&host_config).unwrap(),
        0o600,
    );
    let (stdout, stderr) = (root.join("host.stdout"), root.join("host.stderr"));
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .arg("serve")
            .arg(&state)
            .arg(root.join("host.json"))
            .env("PATH", path)
            .env("SYNTHETIC_CANARY", &canary)
            .env("SYNTHETIC_COUNT", root.join("broker-count"))
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&stdout).unwrap())
            .stderr(std::fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap(),
    );
    let address = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            assert!(daemon.0.try_wait().unwrap().is_none(), "{}", text(&stderr));
            if let Ok(info) = serde_json::from_str::<Value>(&text(&stdout)) {
                return info["direct_addresses"][0].clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("daemon bootstrap");
    rig.config["hub_addr"] = address;
    rig.config["invite"] = Value::Null;
    let mut receiver = rig.start_device();

    // 402 is uncertain (no reply, reconciliation); 200 and 401 confirm a reply line.
    let ledger = state.join("llm-gateway.db");
    let mut exported = Value::Null;
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            if let Ok(raw) = std::fs::read(state.join("console.json")) {
                assert_no_canary("console export", &raw, &canary);
                exported = serde_json::from_slice(&raw).unwrap();
            }
            if let Some(exit) = daemon.0.try_wait().unwrap() {
                assert_eq!(status, 402, "daemon stopped: {}", text(&stderr));
                assert!(!exit.success());
                break;
            }
            receiver.alive();
            let confirmed = rusqlite::Connection::open_with_flags(
                &ledger,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .and_then(|db| {
                db.query_row(
                    "SELECT COUNT(*) FROM requests WHERE inbox IS NOT NULL",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            })
            .is_ok_and(|n| n == 1);
            // For the successful call also wait until the export reports its usage.
            if status != 402
                && confirmed
                && (status != 200 || exported["targets"][0]["usage"]["tokens_per_min"] == 2)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let db = rusqlite::Connection::open(&ledger).unwrap();
        let tables: Vec<String> = db
            .prepare("SELECT name FROM sqlite_master WHERE type='table'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for table in tables {
            let mut q = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let names: Vec<String> = q.column_names().iter().map(|s| s.to_string()).collect();
            let mut rows = q.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let cells: Vec<String> = (0..names.len())
                    .map(|i| {
                        let v = format!("{:?}", row.get::<_, rusqlite::types::Value>(i).unwrap());
                        format!("{}={}", names[i], v.chars().take(120).collect::<String>())
                    })
                    .collect();
                eprintln!("DBG {table} {cells:?}");
            }
        }
        eprintln!("DBG provider={} status={status}", provider.requests.lock().unwrap().len());
        panic!(
            "gateway did not finish: {} export={exported}",
            text(&stderr)
        )
    });
    // Live SQLite journals included, before shutdown checkpoints or removes anything.
    let live = scan(&root, &canary);
    assert!(live.contains(&ledger) && live.contains(&stderr));
    if status != 402 {
        // SAFETY: signalling the child this test owns and has not yet reaped.
        assert_eq!(unsafe { libc::kill(daemon.0.id() as i32, libc::SIGINT) }, 0);
        tokio::time::timeout(Duration::from_secs(30), async {
            while daemon.0.try_wait().unwrap().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("daemon stops");
        assert!(daemon.0.wait().unwrap().success(), "{}", text(&stderr));
    }
    receiver.ended().await;
    let log = text(&stderr);
    assert!(log.contains("gateway committed origin bound"), "{log}");
    assert_eq!(
        log.contains("gateway worker stopped: reconciliation_required"),
        status == 402,
        "{log}"
    );

    // Exactly one authenticated, attributed dispatch of the narrator's own prompt.
    {
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let (headers, body) = &requests[0];
        let header = |wanted: &str| {
            headers
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(": ")?;
                    name.eq_ignore_ascii_case(wanted).then_some(value)
                })
                .unwrap_or_else(|| panic!("missing {wanted}"))
        };
        assert_eq!(header("authorization"), format!("Bearer {canary}"));
        assert_eq!(
            serde_json::from_str::<Value>(header("x-coglet-attribution")).unwrap(),
            json!({"cogent_id":actor,"coglet_id":coglet,"session_id":trace,
                "world_id":rig.hub.id().to_string()})
        );
        assert!(
            body["messages"].to_string().contains("red moon"),
            "compaction prompt: {body}"
        );
        assert_no_canary(
            "provider request body",
            body.to_string().as_bytes(),
            &canary,
        );
    }
    assert!(!std::fs::read(root.join("broker-count")).unwrap().is_empty());

    // Hand the receiver back, let the guest consume any reply, then read what it kept.
    rig.config["hub_addr"] = json!(rig.hub.addr().ip_addrs().next().unwrap());
    let mut receiver = rig.start_device();
    let s = rig.connect(&mut receiver).await;
    let (last_step, done) = rig.step(&s).await;
    let summary = "/data/narrator-summary-0000000000000001.json";
    match status {
        200 => {
            assert_eq!(file_json(&done, summary)["kind"], "summary");
            assert_eq!(file_json(&done, summary)["text"], SUMMARY);
        }
        401 => assert_eq!(file_json(&done, summary)["kind"], "summary_failed"),
        _ => assert!(done["output_files"].get(summary).is_none()),
    }
    for step in 0..=last_step {
        let record: Value =
            serde_json::from_str(&rig.read(&s, &format!("@step/{step}")).await).unwrap();
        scan_record(&record, &canary);
    }
    for path in done["output_files"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|p| p.starts_with("/data/"))
    {
        let disclosed = rig.read(&s, path).await;
        assert_no_canary(path, disclosed.as_bytes(), &canary);
    }
    // A settled trace export exists once the guest has its reply.
    if status != 402 {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let settled = std::fs::read_dir(root.join("trace-receipts"))
                    .into_iter()
                    .flatten()
                    .map(|e| e.unwrap().path())
                    .filter(|p| p.to_string_lossy().ends_with(".trace.json"))
                    .any(|p| {
                        let export: Value =
                            serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
                        export["records"].as_array().unwrap().last().unwrap()["step"] == last_step
                    });
                if settled {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("settled trace export");
    }
    rig.disconnect(s, receiver).await;
    scan(&root, &canary);
}

fn patch(key: &SecretKey, coglet: &str, files: &BTreeMap<String, String>, tree: &str) -> Vec<u8> {
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let mut value =
        json!({"revision":tree,"generation":5,"files":changes,"signature":"00".repeat(64)});
    let preimage = Patch::from_value(value.clone())
        .unwrap()
        .preimage(&key.public().to_string(), coglet)
        .unwrap();
    value["signature"] = json!(hex::encode(key.sign(&preimage).to_bytes()));
    wire::encode(&value).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn narrator_compaction_through_hub_daemon_is_attributed_and_never_retains_the_key() {
    let wasm = narrator_wasm();
    // Success, an authentication decline and a billing decline.
    for status in [200, 401, 402] {
        tokio::time::timeout(Duration::from_secs(240), narrate(&wasm, status))
            .await
            .unwrap_or_else(|_| panic!("bounded run for provider status {status}"));
    }
}
