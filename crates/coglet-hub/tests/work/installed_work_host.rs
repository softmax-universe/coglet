//! Signed installed native Work; requires COGLET_WORK_JOIN_WASM,
//! COGLET_BOOTSTRAP_BIN (native-engine), COGLET_WORK_HOST_BIN. No live host.
#![cfg(all(target_os = "linux", feature = "installed-work-host"))]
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
#[path = "../support/installed_work_bootstrap.rs"]
mod bootstrap;
use bootstrap::{Daemon, Rig, correlation, hash, identity, patch_at};
#[path = "../support/installed_work_peer.rs"]
mod peer;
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
const CATALOG: &str = include_str!("../../../../spec/catalogs/intent.catalog.v1.json");
const CATALOG_PIN: &str = "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346";
const MARKER: &str = "cobalt otter keeps the amber compass";
fn binary(name: &str) -> PathBuf {
    let path = PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("requires {name}")));
    assert!(
        path.is_absolute() && path.is_file(),
        "{name} must identify an actual compiled binary"
    );
    path
}
fn files(rig: &Rig, wasm: &[u8], source: &str, owner: &str) -> BTreeMap<String, String> {
    let manifest = json!({"version":"1.0","id":rig.coglet,"subscriptions":["intent.assign"],
        "required_capabilities":["intent.assign","intent.complete"],"exclusive_outputs":[],
        "budgets":{"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":100_000_000,
            "memory_pages":1024,"host_bytes":8_000_000,"wall_time_us":5_000_000,"max_events":16}});
    let provenance = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),
        "policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),
        "original_sha256":hash(wasm),"rewritten_sha256":hash(wasm)});
    let config = json!({"catalog_sha256":CATALOG_PIN,"owner":owner,"executor":rig.coglet,
        "router_source":source,"llm_sender":format!("hub:{}",rig.hub_key.public()),"route":"subscription"});
    BTreeMap::from([
        ("bin/step.wasm".into(), hex::encode(wasm)),
        (
            "manifest.json".into(),
            hex::encode(serde_json::to_vec(&manifest).unwrap()),
        ),
        (
            "build/provenance.cbor".into(),
            hex::encode(wire::encode(&provenance).unwrap()),
        ),
        (
            "fast-loop/work.json".into(),
            hex::encode(serde_json::to_vec(&config).unwrap()),
        ),
    ])
}
async fn listening(child: &mut Daemon, stdout: &Path) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            child.alive();
            if std::fs::read_to_string(stdout)
                .unwrap_or_default()
                .lines()
                .any(|line| {
                    serde_json::from_str::<Value>(line)
                        .is_ok_and(|v| v["installed_work"] == "listening")
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("actual installed Work listener readiness");
}
fn db_snapshot(path: &Path) -> Vec<(String, String, i64, String, i64)> {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut q = db.prepare("SELECT i.request,i.state,i.attempted,COALESCE(m.state,''),COALESCE(m.attempts,0) FROM work_router_items i LEFT JOIN work_router_msgs m ON m.role=i.role AND m.request=i.request AND m.kind='report' WHERE i.role='executor' ORDER BY i.request").unwrap();
    q.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}
fn assignment_records(path: &Path, wasm: &[u8]) -> Vec<Value> {
    let wal = coglet_runtime::DurableStore::open_completed(path).unwrap();
    wal.records()
        .iter()
        .filter(|r| {
            r["events"]
                .as_array()
                .is_some_and(|events| events.iter().any(|e| e["kind"] == "intent.assign"))
        })
        .map(|r| {
            assert_eq!(r["status"], "committed", "{r}");
            assert_eq!(r["code_hash"], hash(wasm));
            assert_eq!(r["engine"]["policy"], coglet_engine_wamr::COMPUTE_MODE);
            assert!(r["usage"]["compute"].as_u64().unwrap() > 0);
            r.clone()
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires COGLET_WORK_JOIN_WASM, COGLET_BOOTSTRAP_BIN and COGLET_WORK_HOST_BIN; real native subprocess acceptance"]
async fn signed_installed_work_host_memory_ask_timer_peers_and_restart_refuses_attempted_ids() {
    installed_work(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires actual native binaries and compiled Work guest"]
async fn signed_installed_work_host_stalled_provider_due_timer_cleanup() {
    installed_work(true).await;
}
async fn installed_work(stalled: bool) {
    tokio::time::timeout(Duration::from_secs(150), async {
        let bootstrap_bin = binary("COGLET_BOOTSTRAP_BIN");
        let host_bin = binary("COGLET_WORK_HOST_BIN");
        let raw = std::fs::read(std::env::var_os("COGLET_WORK_JOIN_WASM").expect("compiled Rust Work guest")).unwrap();
        let wasm = coglet_transform::rewrite(&raw, &coglet_transform::Pins {
            max_bytes:8*1024*1024, max_ops:5_000_000, ..Default::default()
        }).expect("qualify compiled Rust Work guest").output;
        let mut rig = Rig::new(0x50, &correlation(0x99)).await;
        let source = format!("surface:{}", "cd".repeat(32));
        rig.config["targets"][&rig.coglet]["trusted_extension_catalogs"] = json!([{ "json":CATALOG,"sha256":CATALOG_PIN }]);
        rig.config["catalog"] = json!([{"events":["intent.assign"],"reads":[],"actions":["intent.complete"],"exclusive":[]}]);
        rig.config["grants"]["operations"] = json!(["intent.assign","intent.complete"]);
        rig.write_config();
        let router_key = SecretKey::from_bytes(&[0x60;32]);
        let peer_key = SecretKey::from_bytes(&[0x61;32]);
        let origin = format!("coglet:{}", SecretKey::from_bytes(&[0x62;32]).public());
        let link = peer::provision(&rig, &router_key, &peer_key, &origin);
        let code = files(&rig, &wasm, &source, &link.owner);
        let tree = code_tree_hash(&code).unwrap();
        let mut child = Daemon::spawn(&bootstrap_bin, &rig.config_path, &rig.root.join("bootstrap.log"));
        let s = rig.connect(&mut child).await;
        let bytes = patch_at(&rig.hub_key, &rig.coglet, &code, &tree, None, 5);
        let mut forged = wire::decode(&bytes).unwrap();
        forged["signature"] = json!("00".repeat(64));
        let refused = rig.patch(&s, &wire::encode(&forged).unwrap()).await;
        assert_eq!(refused["reply"]["type"], "error", "unsigned bytes must be refused: {refused}");
        let patch = rig.patch(&s, &bytes).await;
        assert_eq!(patch["reply"]["result"]["state"], "applied", "{patch}");
        let delegation = rig.delegation.clone();
        let install = rig.call(&s, "hub.install", json!({"initial":tree,"delegation":delegation})).await;
        assert_eq!(install["result"]["state"], "applied", "{install}");
        let start = rig.call(&s, "hub.start", json!({})).await;
        assert_eq!(start["result"]["state"], "applied", "{start}");
        assert_eq!(rig.status(&s).await["live_tree"], tree);
        // A normal native manage step establishes the actual retained clock
        // before handoff. The guest sees no Work assignment in this warmup.
        let paused = rig.call(&s, "manage.pause", json!({})).await;
        assert_eq!(paused["result"]["state"], "applied", "{paused}");
        let actor = format!("hub:{}", rig.hub_key.public());
        let message = json!({"id":correlation(0x900),"sender":actor,"event":{"source":actor,
            "kind":"test.message","seq":1,"logical_time":1,"payload":{},"correlation_id":correlation(0x901)}});
        let mut inbox = rig.request("hub.inbox", json!({"message":message,"actor":actor,"ticket":TICKET}));
        inbox.as_object_mut().unwrap().remove("context");
        let queued = s.request(inbox).await.unwrap();
        let operation = queued["result"]["operation_id"].as_str().unwrap();
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let receipt = rig.call(&s, "hub.receipt", json!({"operation_id":operation})).await;
                if receipt["result"]["state"] != "queued" {
                    assert_eq!(receipt["result"]["state"], "applied", "{receipt}");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("ordinary bootstrap inbox admission");
        let stepped = rig.call(&s, "manage.step", json!({})).await;
        assert_eq!(stepped["result"]["receipt"]["state"], "applied", "{stepped}");
        let resumed = rig.call(&s, "hub.start", json!({})).await;
        assert_eq!(resumed["result"]["state"], "applied", "{resumed}");
        assert_eq!(rig.status(&s).await["state"], "running");
        rig.stop(&mut child).await;
        drop(s);
        // The executor is recovered from this signed managed WAL; no setup or
        // event is injected into its Runtime. The Hub Store remains the same DB.
        identity(&rig.root.join("router.key"), &router_key);
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let listen = socket.local_addr().unwrap();
        drop(socket);
        // Preserve an auxiliary pin before the Work original. Config order must
        // not select the executor's original or consume its once-only lifetime.
        let auxiliary = SecretKey::from_bytes(&[0x63;32]);
        {
            let mut store = coglet_hub::Store::open(rig.root.join("kernel.db")).unwrap();
            store.peering_pin_link(&coglet_hub::peering::PeerLinkPin {
                household: link.household.clone(), local_router: link.local_router.clone(),
                remote_router: format!("hub:{}", auxiliary.public()),
                attending: format!("hub:{}", auxiliary.public()),
            }).unwrap();
        }
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = provider.local_addr().unwrap();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        let provider_requests = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let captured = provider_requests.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = provider.accept().await.unwrap();
                let mut bytes = Vec::new();
                let mut buf = [0; 4096];
                loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    assert!(n > 0 && bytes.len() + n <= 16384);
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                        let length: usize = headers.lines().find_map(|l| l.strip_prefix("content-length:")).unwrap().trim().parse().unwrap();
                        if bytes.len() >= end + 4 + length {
                            let request: Value = serde_json::from_slice(&bytes[end+4..]).unwrap();
                            assert_eq!(request["model"], "fixture");
                            captured.lock().unwrap().push(request);
                            break;
                        }
                    }
                }
                observed.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                if stalled {
                    // Real HTTP request remains unanswered beyond the original
                    // native deadline. Do not inject a reply or synthetic wake.
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    continue;
                }
                let body = json!({"choices":[{"message":{"content":MARKER}}],"usage":{"prompt_tokens":1,"completion_tokens":2}}).to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        rig.config["work_executor"] = json!({"root":rig.root,"identity_path":rig.root.join("router.key"),
            "listen":listen,"target":rig.coglet,"source":source,"peering":{"links":[{
                "household":link.household,"local_router":link.local_router,
                "remote_router":format!("hub:{}", auxiliary.public()),"attending":format!("hub:{}", auxiliary.public())}, {
                "household":link.household,"local_router":link.local_router,
                "remote_router":link.remote_router,"attending":link.remote_router}]}});
        rig.config["work_executor"]["ask"] = json!({"route":"subscription",
            "sender":format!("hub:{}",rig.hub_key.public()),"provider":"injected-loopback",
            "endpoint":format!("http://{address}/v1/chat/completions"),"model":"fixture",
            "secret_name":"COGLET_INSTALLED_TEST_SECRET","max_output_tokens":16,"max_prompt_bytes":4096,
            "input_micro_per_token":1,"output_micro_per_token":1,"timeout_ms":if stalled { 30000 } else { 1000 },"budget":10000});
        rig.write_config();
        // Release readback owner before actual child recovery.
        {
            use coglet_runtime::router_service::Composition;
            let owner = coglet_hub::installed_work::Host::default();
            let providers = owner.entry_authorities(&rig.config["work_executor"]).expect("configured Work entry authority");
            drop(providers);
            drop(owner);
        }
        // Transport mapping only; ingress still needs authenticated Work-clock evidence.
        let receiver_anchor = {
            let wal = coglet_runtime::DurableStore::open_completed(&rig.wal()).unwrap();
            wal.state().unwrap()["clock_anchor"].clone()
        };
        assert!(receiver_anchor.is_object(), "bootstrap must establish a native epoch");
        let mut child = Daemon::spawn(&host_bin, &rig.config_path, &rig.root.join("host.log"));
        listening(&mut child, &rig.root.join("host.stdout")).await;
        let s = rig.connect(&mut child).await;
        assert_eq!(rig.status(&s).await["live_tree"], tree);
        // Both cases observe past this original ask deadline: a fast reply
        // cancels its timer, while a stalled provider leaves it due.
        let mut original = peer::Original::new(&rig.root, &link, 10_000_000);
        let remote = Arc::new(peer::Peer { original:original.runtime.clone(), link:link.clone(), remote:router_key.public(),
            reports:Default::default(), samples:Default::default(), actions:original.actions.clone() });
        // Auxiliary-first enrollment/closure must neither consume the executor
        // nor terminate the installed original's host lifetime.
        let mut aux_link = link.clone();
        aux_link.remote_router = format!("hub:{}",auxiliary.public());
        let aux_peer = Arc::new(peer::Peer { original:original.runtime.clone(),link:aux_link,
            remote:router_key.public(),reports:Default::default(),samples:Default::default(),actions:vec![] });
        let aux_connection = peer::Connection::open(&auxiliary,router_key.public(),listen,aux_peer).await;
        aux_connection.close().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        child.alive();
        let mut routes = Vec::new();
        let connection = peer::Connection::open(&peer_key, router_key.public(), listen, remote.clone()).await;
        for index in 0..3 {
            let action = original.emit(index);
            let mut routed = peer::route(&link, &action);
            let sample = coglet_runtime::RuntimeClockSource::bind(original.runtime.clone())
                .unwrap().observe().unwrap();
            let (boot, continuous) = coglet_runtime::supervisor_clock_sample().unwrap();
            assert_eq!(receiver_anchor["boot"], boot);
            let receiver_now = receiver_anchor["runtime_micros"].as_u64().unwrap()
                .checked_add(continuous.checked_sub(receiver_anchor["boot_micros"].as_u64().unwrap()).unwrap()).unwrap();
            let offset = i64::try_from(i128::from(receiver_now) - i128::from(sample.logical_us())).unwrap();
            routed["deadline"] = json!(action["deadline"].as_u64().unwrap().checked_add_signed(offset).unwrap());
            let accepted = connection.session.route(routed.clone()).await.unwrap();
            assert_eq!(accepted["method"], "peer.accepted", "{accepted}");
            assert_eq!(accepted["correlation_id"], routed["correlation_id"]);
            let id = action["id"].as_str().unwrap();
            tokio::time::timeout(Duration::from_secs(12), async {
                loop {
                    child.alive();
                    if stalled && index == 2 && calls.load(std::sync::atomic::Ordering::Acquire) == 1 { break; }
                    if remote.reports.lock().unwrap().contains_key(id) && db_snapshot(&rig.root.join("kernel.db")).iter().any(|row| row.0==id && row.3=="accepted") { break; }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.expect("actual native Work report delivered and durably acknowledged");
            routes.push(routed);
        }
        let samples = remote.samples.lock().unwrap().clone();
        assert_eq!(samples.len(), 3, "one exact calibration per original ID");
        assert_ne!(samples[0].0, samples[1].0);
        assert_eq!((&samples[0].1,&samples[0].2), (&samples[1].1,&samples[1].2), "same original anchor and instance; no renewal");
        assert_eq!(calls.load(std::sync::atomic::Ordering::Acquire),1);
        {
            let requests = provider_requests.lock().unwrap();
            assert_eq!(requests.len(), 1, "capture the actual HTTP provider request");
            let messages = requests[0]["messages"].as_array().unwrap();
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0]["role"], "user");
            let prompt = messages[0]["content"].as_str().unwrap();
            assert!(prompt.contains(original.actions[2]["args"]["text"].as_str().unwrap()),
                "provider prompt must retain the original ask: {prompt}");
        }
        {
            let db = rusqlite::Connection::open_with_flags(rig.root.join("kernel.db"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            let ledger: (String,i64,i64,i64) = db.query_row("SELECT requests.state,accounts.reserved,accounts.spent,(SELECT COUNT(*) FROM work_ask_binding) FROM requests JOIN accounts USING(coglet)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
            if !stalled { assert_eq!(ledger,("terminal".into(),0,3,1)); }
        }
        let before_db = db_snapshot(&rig.root.join("kernel.db"));
        assert_eq!(before_db.len(), 3);
        if !stalled { assert!(before_db.iter().all(|row| row.2==1 && row.3=="accepted" && row.4==1)); }
        else {
            let pending = before_db.iter().find(|row| row.0 == original.actions[2]["id"].as_str().unwrap()).unwrap();
            assert_eq!((&pending.1, pending.2, &pending.3, pending.4), (&"assigned".to_owned(), 1, &String::new(), 0));
        }
        // Successful replies cancel their timer. Only the unanswered actual
        // provider case retains a pending ask through the native deadline.
        tokio::time::sleep(Duration::from_secs(11)).await;
        child.alive();
        connection.close().await;
        child.stopped_after_original_close().await;
        drop(s);
        let records = assignment_records(&rig.wal(), &wasm);
        assert_eq!(records.len(), 3, "one native assignment per original request");
        let wal = coglet_runtime::DurableStore::open_completed(&rig.wal()).unwrap();
        let completions: Vec<_> = wal.records().iter()
            .flat_map(|record| record["actions"].as_array().into_iter().flatten())
            .filter(|action| action["capability"] == "intent.complete").collect();
        assert_eq!(completions.len(), if stalled { 2 } else { 3 }, "expiry is not a completion");
        for action in completions {
            let id = action["args"]["request"].as_str().unwrap();
            assert_eq!(action["args"], remote.reports.lock().unwrap()[id]);
        }
        assert_eq!(records[2]["timers"].as_array().unwrap().len(), 1);
        assert_eq!(records[2]["timers"][0]["id"], original.actions[2]["id"]);
        let timer = &records[2]["timers"][0];
        let fired: Vec<_> = wal.records().iter().flat_map(|record|
            record["events"].as_array().into_iter().flatten().map(move |event| (record, event)))
            .filter(|(_, event)| event["kind"] == "runtime.timer" && event["payload"]["id"] == timer["id"])
            .collect();
        assert_eq!(fired.len(), if stalled { 1 } else { 0 }, "only the pending ask deadline timer fires");
        if stalled {
        let (timer_record, event) = fired[0];
        assert_eq!(timer_record["status"], "committed");
        assert_eq!(timer_record["code_hash"], hash(&wasm));
        assert_eq!(timer_record["engine"]["policy"], coglet_engine_wamr::COMPUTE_MODE);
        assert!(timer_record["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(event["source"], rig.coglet);
        assert_eq!(event["correlation_id"], timer["id"]);
        assert_eq!(event["payload"], json!({"id":timer["id"],"at":timer["at"]}));
        assert!(event["logical_time"].as_u64().unwrap() >= timer["at"].as_u64().unwrap(),
            "timer cannot fire before its committed deadline");
        assert_eq!(timer_record["actions"], json!([]));
        assert_eq!(timer_record["llm_requests"], json!([]));
        assert_eq!(timer_record["timers"], json!([]));
        assert_eq!(timer_record["grants"], json!([]));
        let cleared: Value = serde_json::from_slice(&hex::decode(timer_record["output_files"]["/data/fast-loop-work.json"].as_str().unwrap()).unwrap()).unwrap();
        assert!(cleared["pending"].is_null(), "installed guest clears pending without a completion");
        let retained = wal.state().unwrap();
        assert!(retained["runtime"]["pending_llm"].as_object().unwrap().is_empty());
        assert!(retained["runtime"]["pending_timers"].as_object().unwrap().is_empty());
        assert!(retained["work_admissions"][timer["id"].as_str().unwrap()]["fenced"].as_bool().unwrap());
        } else {
        assert!(wal.records().iter().any(|r|
            r["events"].as_array().is_some_and(|es| es.iter().any(|e| e["kind"] == "runtime.inbox"))
            && r["actions"].as_array().is_some_and(|actions| actions.iter().any(|a|
                a["capability"] == "intent.complete" && a["args"]["request"] == original.actions[2]["id"]))),
            "ask completion must come from the installed inbox continuation");
        }
        drop(wal);
        let memory = hex::decode(records[1]["output_files"]["/data/memory-state.json"].as_str().unwrap()).unwrap();
        assert!(String::from_utf8(memory).unwrap().contains(MARKER));
        let mut child = Daemon::spawn(&host_bin, &rig.config_path, &rig.root.join("restart.log"));
        listening(&mut child, &rig.root.join("restart.stdout")).await;
        let s = rig.connect(&mut child).await;
        let connection = peer::Connection::open(&peer_key, router_key.public(), listen, remote.clone()).await;
        for routed in &routes {
            // Transport may acknowledge a retained duplicate, but it must never
            // grant another execution, calibration or report attempt.
            let reply = connection.session.route(routed.clone()).await.unwrap();
            assert!(matches!(reply["method"].as_str(), Some("peer.accepted" | "peer.failure")), "{reply}");
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        child.alive();
        assert_eq!(db_snapshot(&rig.root.join("kernel.db")), before_db);
        assert_eq!(*remote.samples.lock().unwrap(), samples);
        assert_eq!(remote.reports.lock().unwrap().len(), if stalled { 2 } else { 3 });
        rig.stop(&mut child).await;
        drop(s);
        connection.close().await;
        assert_eq!(assignment_records(&rig.wal(), &wasm), records, "restart cannot replay attempted IDs");
        assert_eq!(calls.load(std::sync::atomic::Ordering::Acquire),1,"restart must not resend provider request");
        server.abort();
        let mut store = coglet_hub::Store::open(rig.root.join("kernel.db")).unwrap();
        let witness = store.work_router_pinned_witness(coglet_hub::work_router::WorkRole::Executor, &rig.coglet).unwrap();
        for routed in &routes {
            assert!(store.work_executor_original(&witness, routed["payload"]["request"].as_str().unwrap()).is_err());
        }
    }).await.expect("bounded signed installed Work subprocess acceptance");
}
