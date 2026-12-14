//! Actual `cogletd --router-service` qualification of the trusted-local live
//! gateway-origin readiness seam (`gateway_readiness.rs`). Synthetic fixtures only:
//! no gateway, provider, external network peer or private secret exists. The fixture helpers below
//! are copied from the reviewed `gateway_origin_daemon.rs` (PR 337, head 7060c942)
//! so this file stands alone. This is NOT a configured gateway host qualification.
#![allow(dead_code)]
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
use coglet_runtime::GatewayReadiness;
#[allow(dead_code)]
#[path = "../../../coglet-proto/tests/support/channel_binding.rs"]
mod binding_support;
use support::{Daemon, correlation, hash, identity, patch_at, session};

const TICKET: &str = "abababababababababababababababab";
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
        for _ in 0..600 {
            let r = self
                .call(s, "hub.receipt", json!({"operation_id":id}))
                .await;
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
        let session = session(&self.hub, self.device, child).await;
        tokio::time::timeout(Duration::from_secs(15), async {
            while session.selected_version().is_none() {
                child.alive();
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("actual daemon enrollment selected");
        session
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
    let actor = format!("hub:{}", rig.hub_key.public());
    let message = json!({"id":correlation(0x900),"sender":actor,"event":{"source":actor,
        "kind":"test.message","seq":1,"logical_time":1,"payload":{},"correlation_id":correlation(0x901)}});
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
    assert_eq!(rig.terminal(s, &id).await["state"], "applied");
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

// ---- Readiness seam qualification (new in this card) ----

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

/// Opt the rig's daemon into the private readiness socket; returns its path.
fn enable_readiness(rig: &mut Rig, target: &str) -> PathBuf {
    let socket = rig.root.join("r").join("s");
    rig.config["readiness"] = json!({"socket":socket,"uid":euid(),"target":target});
    rig.write_config();
    socket
}

fn ask(
    socket: &Path,
    rig: &Rig,
    challenge: &str,
    expect: Option<&str>,
    session: &Session,
) -> Result<GatewayReadiness, String> {
    GatewayReadiness::query(socket, euid(), &rig.coglet, challenge, expect, session)
}

fn chal() -> String {
    GatewayReadiness::fresh_challenge().unwrap()
}

/// Send raw bytes to the socket and return the first reply line (or None when
/// the server closed without replying).
fn raw(socket: &Path, bytes: &[u8]) -> Option<Value> {
    use std::io::{Read, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(socket).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let _ = stream.write_all(bytes);
    let mut reply = Vec::new();
    let _ = stream.read_to_end(&mut reply);
    let line = reply.split(|b| *b == b'\n').next()?;
    if line.is_empty() {
        return None;
    }
    Some(serde_json::from_slice(line).unwrap_or_else(|_| panic!("{reply:?}")))
}

fn request_frame(rig: &Rig, mutate: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut frame = json!({"version":2,"method":"gateway_origin_ready","target":rig.coglet,
        "challenge":chal(),"expect_instance":null});
    mutate(&mut frame);
    let mut bytes = serde_json::to_vec(&frame).unwrap();
    bytes.push(b'\n');
    bytes
}

fn refused(reply: Option<Value>, code: &str) {
    let reply = reply.unwrap_or_else(|| panic!("server closed without a {code} reply"));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], code, "{reply}");
    assert_eq!(reply["challenge"], Value::Null, "{reply}");
    assert!(reply.get("gateway_origin").is_none(), "{reply}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_readiness_reads_adopted_origin_and_fails_closed_on_stale_lifecycle() {
    tokio::time::timeout(Duration::from_secs(240), async {
        let trace = "11".repeat(16);
        let (wasm, request) = guest("synthetic origin discovery");
        let probe = Rig::new(0x70, &trace, None).await;
        let base = files(&probe.coglet, &wasm, 100_000, None);
        let pin_json = origin(&probe.coglet, &trace, &base);
        drop(probe);
        let pin: coglet_runtime::GatewayOriginPin = serde_json::from_value(pin_json.clone()).unwrap();
        let mut rig = Rig::new(0x70, &trace, Some(pin_json.clone())).await;
        let target = rig.coglet.clone();
        let socket = enable_readiness(&mut rig, &target);
        let mut child = Daemon::spawn(&rig.config_path, &rig.root.join("first.log"));
        let first = rig.connect(&mut child).await;

        // Nothing installed/opened yet: never ready, whatever the config says.
        let early = ask(&socket, &rig, &chal(), None, &first).unwrap_err();
        assert!(early.contains("unavailable"), "{early}");

        let up = bring_up(&mut rig, &first, base.clone()).await;
        assert_pending_record(&up, &trace, &wasm, &request);
        child.alive();
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
            assert_eq!(mode(&socket), 0o600);
            assert_eq!(mode(socket.parent().unwrap()), 0o700);
        }

        // Positive: the live service's actual adopted tuple, challenge-bound.
        let c1 = chal();
        let one = ask(&socket, &rig, &c1, None, &first).expect("pinned running daemon is ready");
        one.require_origin(&pin).unwrap();
        assert_eq!(one.session_binding, hex::encode(first.channel_binding().unwrap()));
        assert_eq!(one.gateway_origin, pin);
        assert_eq!(one.target, rig.coglet);
        assert_eq!(one.lifecycle, "paused");
        assert_ne!(one.daemon_instance, one.session_epoch);
        let two = ask(&socket, &rig, &chal(), Some(&one.daemon_instance), &first).unwrap();
        assert_eq!(
            (&two.daemon_instance, &two.session_epoch),
            (&one.daemon_instance, &one.session_epoch)
        );
        let foreign = binding_support::Pair::new(0x51, true).await;
        let foreign_error = ask(&socket, &rig, &chal(), None, &foreign.hub).unwrap_err();
        assert!(foreign_error.contains("session binding mismatch"), "{foreign_error}");
        // A different expected tuple is refused by the host-side comparison.
        for field in ["trace_id", "code_hash", "manifest_hash", "code_tree_hash"] {
            let mut skew = pin_json.clone();
            skew[field] = json!("0".repeat(40));
            let skew: coglet_runtime::GatewayOriginPin = serde_json::from_value(skew).unwrap();
            assert!(one.require_origin(&skew).is_err(), "{field}");
        }
        // Wrong trusted-server UID is refused before any frame is sent.
        assert!(GatewayReadiness::query(&socket, euid() + 1, &rig.coglet, &chal(), None, &first).is_err());
        // A wrong challenge shape never reaches the service.
        assert!(GatewayReadiness::query(&socket, euid(), &rig.coglet, "short", None, &first).is_err());

        // Exact input ceiling, including valid trailing JSON whitespace.
        for size in [1024, 1025] {
            let mut padded = request_frame(&rig, |_| {});
            padded.pop();
            padded.resize(size, b' ');
            padded.push(b'\n');
            let reply = raw(&socket, &padded).expect("bounded frame reply");
            if size == 1024 { assert_eq!(reply["ok"], true); }
            else { refused(Some(reply), "invalid_argument"); }
        }

        // Closed, bounded framing: every refusal is generic and discloses nothing.
        refused(raw(&socket, &request_frame(&rig, |f| f["target"] = json!("coglet:other"))), "permission_denied");
        refused(raw(&socket, &request_frame(&rig, |f| f["version"] = json!(1))), "invalid_argument");
        refused(raw(&socket, &request_frame(&rig, |f| f["method"] = json!("attest_applied"))), "invalid_argument");
        refused(raw(&socket, &request_frame(&rig, |f| f["challenge"] = json!("AA".repeat(32)))), "invalid_argument");
        refused(raw(&socket, &request_frame(&rig, |f| f["extra"] = json!(1))), "invalid_argument");
        refused(raw(&socket, &request_frame(&rig, |f| f["expect_instance"] = json!("short"))), "invalid_argument");
        let duplicate = format!(
            "{{\"version\":1,\"version\":1,\"method\":\"gateway_origin_ready\",\"target\":\"{}\",\"challenge\":\"{}\",\"expect_instance\":null}}\n",
            rig.coglet,
            chal()
        );
        refused(raw(&socket, duplicate.as_bytes()), "invalid_argument");
        let mut two_frames = request_frame(&rig, |_| {});
        two_frames.extend(request_frame(&rig, |_| {}));
        refused(raw(&socket, &two_frames), "invalid_argument");
        let mut oversize = vec![b'x'; 2048];
        oversize.push(b'\n');
        refused(raw(&socket, &oversize), "invalid_argument");
        refused(raw(&socket, b"not json\n"), "invalid_argument");
        // An earlier process instance the caller still pins is a conflict.
        refused(
            raw(&socket, &request_frame(&rig, |f| f["expect_instance"] = json!("f".repeat(64)))),
            "conflict",
        );
        // The service stayed untouched by every probe: same record, tree, generation.
        let status = rig.status(&first).await;
        assert_eq!((status["live_tree"].as_str(), status["generation"].as_u64()), (Some(up.tree.as_str()), Some(5)));
        assert_eq!(rig.read(&first, &format!("@step/{}", up.step)).await, up.record);

        // Real SIGKILL: the stale socket answers nothing; a restarted process is a
        // NEW instance/epoch, and a caller pinned to the old instance is refused.
        let mut restarted = rig.restart(child, "restart.log").await;
        let stale = ask(&socket, &rig, &chal(), None, &first);
        assert!(stale.is_err(), "no reply from a killed daemon: {stale:?}");
        let second = rig.connect(&mut restarted).await;
        let mut after = None;
        for _ in 0..200 {
            if let Ok(ready) = ask(&socket, &rig, &chal(), None, &second) {
                after = Some(ready);
                break;
            }
            restarted.alive();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let after = after.expect("restarted daemon becomes ready after recovery + serving");
        after.require_origin(&pin).unwrap();
        assert_eq!(after.session_binding, hex::encode(second.channel_binding().unwrap()));
        assert_ne!(after.session_binding, one.session_binding);
        assert!(ask(&socket, &rig, &chal(), None, &first).is_err());
        assert_ne!(after.daemon_instance, one.daemon_instance);
        assert_ne!(after.session_epoch, one.session_epoch);
        let err = ask(&socket, &rig, &chal(), Some(&one.daemon_instance), &second).unwrap_err();
        assert!(err.contains("conflict"), "{err}");
        assert_eq!(rig.status(&second).await["live_tree"], up.tree);

        // Disconnected serving connection: once the hub session is gone the daemon
        // stops serving; readiness never answers ready afterwards.
        assert!(rig.hub.disconnect_device(rig.device).await);
        let mut closed = false;
        for _ in 0..400 {
            if ask(&socket, &rig, &chal(), None, &second).is_err() {
                closed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(closed, "readiness must fail closed after the hub session ends");
        for _ in 0..20 {
            assert!(ask(&socket, &rig, &chal(), None, &second).is_err());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("bounded readiness qualification");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn readiness_refuses_startup_without_a_configured_origin_or_with_a_bad_profile() {
    tokio::time::timeout(Duration::from_secs(200), async {
        let trace = "11".repeat(16);
        let (wasm, _) = guest("synthetic origin discovery");
        // Absent policy: an unpinned daemon cannot offer readiness at all.
        let mut plain = Rig::new(0x80, &trace, None).await;
        let target = plain.coglet.clone();
        let socket = enable_readiness(&mut plain, &target);
        let error = plain.refused_start("unpinned.log");
        eprintln!("UNPINNED READINESS REFUSED: {error}");
        assert!(error.contains("readiness target needs a configured gateway_origin"), "{error}");
        assert!(!socket.exists());
        drop(plain);

        let probe = Rig::new(0x90, &trace, None).await;
        let base = files(&probe.coglet, &wasm, 100_000, None);
        let pin = origin(&probe.coglet, &trace, &base);
        drop(probe);
        // Wrong target, relative path and unknown member are refused before serving.
        let mut rig = Rig::new(0x90, &trace, Some(pin)).await;
        rig.config["readiness"] = json!({"socket":rig.root.join("r").join("s"),"uid":euid(),"target":"coglet:other"});
        rig.write_config();
        let error = rig.refused_start("wrong-target.log");
        assert!(error.contains("readiness target needs a configured gateway_origin"), "{error}");
        rig.config["readiness"] = json!({"socket":"r/s","uid":euid(),"target":rig.coglet});
        rig.write_config();
        let error = rig.refused_start("relative.log");
        assert!(error.contains("must be absolute"), "{error}");
        rig.config["readiness"] = json!({"socket":rig.root.join("r").join("s"),"uid":euid(),"target":rig.coglet,"extra":1});
        rig.write_config();
        let error = rig.refused_start("unknown.log");
        assert!(error.contains("unknown field"), "{error}");
        assert!(!rig.root.join("r").join("s").exists());
    })
    .await
    .expect("bounded readiness refusal qualification");
}
