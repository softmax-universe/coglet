//! Configured production host + immutable compiled Baby Bear shadow guest.
//! No provider credentials or output adapters exist outside this synthetic rig.
use super::*;
pub(super) struct Retain(pub(super) PathBuf, pub(super) u8);
impl Drop for Retain {
    fn drop(&mut self) {
        if let Some(dest) = std::env::var_os("COGLET_GATEWAY_EVIDENCE_DIR") {
            fn copy(from: &Path, to: &Path) {
                std::fs::create_dir_all(to).unwrap();
                for entry in std::fs::read_dir(from).unwrap() {
                    let entry = entry.unwrap();
                    let kind = entry.file_type().unwrap();
                    let out = to.join(entry.file_name());
                    if kind.is_dir() {
                        copy(&entry.path(), &out);
                    } else if kind.is_file() {
                        std::fs::copy(entry.path(), out).unwrap();
                    }
                }
            }
            copy(
                &self.0,
                &PathBuf::from(dest).join(format!("mode-{}", self.1)),
            );
        }
    }
}

fn product_files(coglet: &str, actor: &str) -> BTreeMap<String, String> {
    let wasm = include_bytes!("../fixtures/babybear-shadow.wasm");
    assert_eq!(
        hash(wasm),
        "5beb78bf43ce713df52050488af89f3ce2fb30d9d225454d4498bf8ca67308e5"
    );
    let mut files = files(coglet, wasm, 2_000_000_000, None);
    let mut manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    manifest["budgets"]["memory_pages"] = json!(256);
    manifest["budgets"]["wall_time_us"] = json!(30_000_000);
    manifest["budgets"]["host_bytes"] = json!(4_000_000);
    files.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(&manifest).unwrap()),
    );
    files.insert("config.json".into(), hex::encode(serde_json::to_vec(&json!({"coglet":coglet,"router":actor,"route":"subscription","permitted_devices":["probe-device-1"],"memory_hits":3})).unwrap()));
    files.insert(
        "memory/seed.jsonl".into(),
        hex::encode(b"{\"id\":\"m1\",\"text\":\"synthetic note: the probe garden gate sticks\"}\n"),
    );
    files
}
fn turn(actor: &str) -> Value {
    let utterance = "0123456789abcdef0123456789abcdef";
    let text = "[probe] synthetic garden gate question";
    json!({"id":correlation(0x950),"sender":actor,"event":{"source":actor,"kind":"babybear.transcript_turn","seq":1,"logical_time":1,"correlation_id":utterance,
        "payload":{"client_turn_id":"configured-product-1","utterance":utterance,"device_id":"probe-device-1",
            "speaker":{"reference":"ref-1","person_id":"person-1","utterance":utterance,"device_id":"probe-device-1"},
            "heard_user":{"text":text,"end_ms":10,"alignment":[{"end_ms":10,"utf8_end":text.len()}]},"heard_reply":null,
            "timing":{"clock_epoch":utterance,"mono_start_us":1,"mono_end_us":2,"wall_start_ms":3,"wall_end_ms":4}}}})
}
pub(super) fn inspect(label: &str, bytes: &[u8], canary: &str) {
    for needle in [canary.as_bytes().to_vec(), hex::encode(canary).into_bytes()] {
        let count = |raw: &[u8]| raw.windows(needle.len()).filter(|w| *w == needle).count();
        assert_eq!(count(bytes), 0, "canary in {label}");
        let mut probe = bytes.to_vec();
        probe.extend_from_slice(&needle);
        assert_eq!(count(&probe), 1, "positive detection control {label}");
    }
}
pub(super) fn scan(root: &Path, canary: &str) -> usize {
    let mut count = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        assert!(!kind.is_symlink());
        if kind.is_dir() {
            count += scan(&entry.path(), canary);
        } else {
            use std::os::unix::fs::FileTypeExt;
            // Live AF_UNIX control endpoints have no retained byte stream. Do
            // not follow/read them; all regular state files remain mandatory.
            if kind.is_socket() {
                continue;
            }
            assert!(
                kind.is_file(),
                "unexpected scan entry {}",
                entry.path().display()
            );
            inspect(
                &entry.path().display().to_string(),
                &std::fs::read(entry.path()).unwrap(),
                canary,
            );
            count += 1;
        }
    }
    count
}
fn custody(path: &Path) -> (String, Option<Vec<u8>>, Option<Vec<u8>>) {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row("SELECT state,reply,inbox FROM requests LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap()
}
pub(super) fn scan_record(record: &Value, canary: &str) {
    assert_eq!(record["status"], "committed");
    assert_eq!(record["actions"], json!([]));
    for field in ["input_files", "output_files"] {
        for (path, encoded) in record[field].as_object().unwrap() {
            inspect(
                path,
                &hex::decode(encoded.as_str().unwrap()).unwrap(),
                canary,
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit separately-built production host, native compiled product, synthetic local AWS/pool only"]
async fn configured_compiled_product_retention_success_error_timeout_restart() {
    tokio::time::timeout(Duration::from_secs(600), async {
        for mode in 0..3 {
            exercise(mode, None).await;
        }
    })
    .await
    .expect("bounded configured compiled product composition");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit native host + separately locked memory-runner fixture, synthetic local transport only"]
async fn configured_compiled_product_with_current_memory_git_retention() {
    let helper = PathBuf::from(
        std::env::var_os("COGLET_MEMORY_SYNC_FIXTURE_BIN")
            .expect("build the runner brain_sync_retention_fixture example explicitly"),
    );
    assert!(helper.is_absolute() && helper.is_file());
    tokio::time::timeout(Duration::from_secs(600), async {
        for mode in 0..3 {
            exercise(mode, Some(&helper)).await;
        }
    })
    .await
    .expect("bounded current Git/product composition");
}
fn check_memory_git(helper: Option<&Path>, root: &Path, canary: &str) {
    if let Some(helper) = helper {
        let mut child = Command::new(helper)
            .arg("check")
            .arg(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(canary.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "synthetic current Git retention check failed"
        );
        let result: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(result["canary_occurrences"], 0);
        assert_eq!(result["receive_attempts"], 0);
        eprintln!("current memory Git composition: {result}");
    }
}
async fn exercise(mode: u8, memory_helper: Option<&Path>) {
    let memory_root = tempfile::tempdir().unwrap();
    let seed = memory_helper.map(|helper| {
        let result = Command::new(helper)
            .arg("prepare")
            .arg(memory_root.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "synthetic memory preparation failed"
        );
        result.stdout
    });
    let seed_byte_pin =
        b"{\"id\":\"m1\",\"text\":\"synthetic note: the probe garden gate sticks\"}\n";
    if let Some(seed) = &seed {
        assert_eq!(seed, seed_byte_pin);
    }
    let memory_seed = hex::encode(seed.as_deref().unwrap_or(seed_byte_pin));
    // Separate ignored selectors may execute together; never share the process-wide
    // transport scheduler's deterministic (local, peer) identity pair.
    let seed = if memory_helper.is_some() { 0xd1 } else { 0xc1 } + mode * 3;
    let actor = format!("hub:{}", SecretKey::from_bytes(&[seed + 3; 32]).public());
    let trace = format!("{:032x}", 0x9100 + mode as u64);
    let probe = Rig::new(seed, &trace, None).await;
    let mut base = product_files(&probe.coglet, &actor);
    base.insert("memory/seed.jsonl".into(), memory_seed);
    let pin = origin(&probe.coglet, &trace, &base);
    drop(probe);
    let mut rig = Rig::new(seed, &trace, Some(pin.clone())).await;
    let memory_path = rig.root.join("memory-sync");
    std::fs::rename(memory_root.path(), &memory_path).unwrap();
    let _retain = Retain(
        rig.root.clone(),
        mode + if memory_helper.is_some() { 10 } else { 0 },
    );
    let ready = rig.root.join("r/s");
    rig.config["readiness"] =
        json!({"socket":ready,"uid":unsafe{libc::geteuid()},"target":rig.coglet});
    let target = &mut rig.config["targets"][&rig.coglet];
    target["native_schedule"]["runtime_bytes"] = json!(33_554_432);
    target["native_schedule"]["stack_bytes"] = json!(262_144);
    target["trace_archive"] = json!(rig.root.join("trace-receipts"));
    rig.write_config();
    {
        let authority = Authority::open(rig.root.join("authority.sqlite")).unwrap();
        for method in ["hub.inbox", "manage.read", "hub.receipt"] {
            // The test producer stops before configured host startup. Both
            // admission scopes belong to the same dedicated actor, never a
            // concurrent second sequencer. Host uses the no-ticket scope.
            for ticket in [None, Some(TICKET.into())] {
                authority
                    .provision_scope(
                        rig.hub_key.public(),
                        &Scope {
                            actor: actor.clone(),
                            ticket,
                        },
                        &Grant {
                            method: method.into(),
                            target: Some(rig.coglet.clone()),
                            expires: SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .unwrap()
                                .as_secs()
                                + 3600,
                            generation: 7,
                        },
                    )
                    .unwrap();
            }
        }
    }
    let mut native = Daemon::spawn(&rig.config_path, &rig.root.join("product-setup.log"));
    let session = rig.connect(&mut native).await;
    let up = bring_up_message(&mut rig, &session, base, turn(&actor)).await;
    let record: Value = serde_json::from_str(&up.record).unwrap();
    assert_eq!(
        record["llm_requests"].as_array().unwrap().len(),
        1,
        "actual compiled product must request once"
    );
    let request_id = record["llm_requests"][0]["id"].clone();
    assert!(
        record["llm_requests"][0]["input"]["prompt"]
            .as_str()
            .unwrap()
            .contains("synthetic note:")
    );
    native.kill();
    drop(session);
    tokio::time::timeout(Duration::from_secs(50), async {
        while rig.hub.session(rig.device).await.is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let canary = format!(
        "synthetic-configured-product-{}",
        SecretKey::generate().public()
    );
    let pool = Pool::with_mode(canary.clone(), mode);
    let fake = rig.root.join("fake");
    std::fs::create_dir(&fake).unwrap();
    let aws = fake.join("token-broker");
    std::fs::write(&aws, b"#!/usr/bin/python3\nimport os,sys\nassert sys.argv[1:4]==['exec','--scope','user/synthetic'] and sys.argv[6]=='--'\nwith open(os.environ['SYNTHETIC_COUNT'],'ab') as f: f.write(b'.')\nos.environ['SYNTHETIC_SECRET']=os.environ['SYNTHETIC_CANARY']\nos.execv(sys.argv[7],sys.argv[7:])\n").unwrap();
    std::fs::set_permissions(&aws, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = json!({"peers":[{"device":rig.device.to_string(),"grants":[{"method":"hub.health","expires":SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()+3600,"generation":0}]}],
        "gateway":{"device":rig.device.to_string(),"actor":actor,"origin":pin,"authority_file":rig.root.join("authority.sqlite"),"readiness_socket":ready,"runtime_uid":unsafe{libc::geteuid()},"grant_generation":7,"delegation_generation":9,"budget":100000,"route":"subscription","provider":"pool","endpoint":pool.endpoint,"model":"synthetic","secret_name":"synthetic","broker_scope":"user/synthetic","broker_env":"SYNTHETIC_SECRET","ceiling":10000,"max_output_tokens":64,"max_prompt_bytes":4096,"input_micro_per_token":1,"output_micro_per_token":1}});
    std::fs::set_permissions(
        rig.root.join("authority.sqlite"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let mut host = start_host(&rig, &config, &fake, &canary, 1);
    let info = bootstrap(&rig, &mut host, 1).await;
    rig.config["hub_addr"] = json!(ip(&info));
    rig.config["invite"] = info["invites"][rig.device.to_string()].clone();
    rig.write_config();
    let mut native = Daemon::spawn(&rig.config_path, &rig.root.join("product-configured.log"));
    let ledger = rig.root.join("host/llm-gateway.db");
    let mut timeout_streams = Vec::new();
    let first = if mode < 2 {
        Some(confirmation(&rig, &mut host).await)
    } else {
        tokio::time::timeout(Duration::from_secs(90), async {
            loop {
                if pool.hits.load(Ordering::SeqCst) == 1 && timeout_streams.is_empty() {
                    // Capture actual live WAL/SHM before the timeout's deliberate
                    // host exit checkpoints/unlinks them. Later scan the final DB too.
                    for name in ["llm-gateway.db", "llm-gateway.db-wal", "llm-gateway.db-shm"] {
                        let bytes = std::fs::read(rig.root.join("host").join(name)).unwrap();
                        std::fs::write(rig.root.join(format!("captured-{name}")), &bytes).unwrap();
                        timeout_streams.push((name, bytes));
                    }
                }
                if let Some(status) = host.0.try_wait().unwrap() {
                    assert!(!status.success());
                    let diagnostic = std::fs::read_to_string(&host.1).unwrap();
                    assert!(
                        diagnostic.contains("gateway worker stopped: reconciliation_required"),
                        "unexpected timeout stop: {diagnostic}"
                    );
                    assert_eq!(custody(&ledger).0, "uncertain");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("actual configured timeout retained uncertain");
        None
    };
    if let Some(bytes) = &first {
        let row: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(row["event"]["payload"]["request_id"], request_id);
        assert!(
            row["event"]["seq"].as_u64().unwrap() > 1,
            "handoff must preserve committed source watermark"
        );
    }
    assert_eq!(pool.hits.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read(rig.root.join("aws-count")).unwrap(), b".");
    let before_custody = custody(&ledger);
    scan_record(&record, &canary);
    for required in [
        "host/llm-gateway.db",
        "host/llm-gateway.db-wal",
        "host/llm-gateway.db-shm",
        "product-configured.log",
    ] {
        if mode == 2 && (required.ends_with("-wal") || required.ends_with("-shm")) {
            assert_eq!(timeout_streams.len(), 3, "live SQLite stream coverage");
        } else {
            assert!(
                rig.root.join(required).is_file(),
                "required scan stream {required}"
            );
        }
    }
    for (label, bytes) in &timeout_streams {
        inspect(label, bytes, &canary);
    }
    if mode == 2 {
        native.finish_peer_close().await;
    } else {
        native.kill();
    }
    host.kill();
    let scanned = scan(&rig.root, &canary);
    check_memory_git(memory_helper, &memory_path, &canary);
    let mut host = start_host(&rig, &config, &fake, &canary, 2);
    let info = bootstrap(&rig, &mut host, 2).await;
    rig.config["hub_addr"] = json!(ip(&info));
    rig.config["invite"] = Value::Null;
    rig.write_config();
    let mut native = Daemon::spawn(&rig.config_path, &rig.root.join("product-restart.log"));
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            if std::fs::read_to_string(&host.1)
                .unwrap()
                .lines()
                .any(|line| line == "gateway committed origin bound")
            {
                break;
            }
            host.alive();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("actual restarted worker revalidated live origin");
    if mode == 2 {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(status) = host.0.try_wait().unwrap() {
                    assert!(!status.success());
                    assert!(
                        std::fs::read_to_string(&host.1)
                            .unwrap()
                            .contains("gateway worker stopped: reconciliation_required")
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("restarted uncertain call requires original receipt reconciliation");
    }
    let confirmed = first.clone();
    if let Some(first) = first {
        assert_eq!(first, confirmation(&rig, &mut host).await);
    }
    assert_eq!(pool.hits.load(Ordering::SeqCst), 1, "no resend on restart");
    assert_eq!(
        std::fs::read(rig.root.join("aws-count")).unwrap(),
        b".",
        "no secret lookup on retained terminal/uncertain retry"
    );
    assert_eq!(
        before_custody,
        custody(&ledger),
        "byte-exact terminal/uncertain custody after live restart rebind"
    );
    if mode == 2 {
        native.finish_peer_close().await;
    } else {
        native.kill();
    }
    host.kill();
    // The configured host intentionally does not own guest scheduling. Reattach
    // the synthetic operator (same authenticated hub identity) only AFTER that
    // host exits, and consume its already-confirmed reply through frozen APIs.
    if let Some(confirmed) = confirmed {
        rig.config["hub_addr"] = json!(rig.hub.addr().ip_addrs().next().unwrap());
        rig.config["invite"] = Value::Null;
        rig.write_config();
        let mut native = Daemon::spawn(&rig.config_path, &rig.root.join("product-consume.log"));
        let s = rig.connect(&mut native).await;
        let inbox = rig.read(&s, "/data/inbox.jsonl").await;
        assert!(
            inbox.as_bytes().ends_with(&confirmed),
            "fresh postrestart native inbox read"
        );
        let row: Value = serde_json::from_slice(&confirmed).unwrap();
        let mut query = rig.request("hub.receipt", json!({"operation_id":row["id"]}));
        query["context"] = json!({"actor":actor});
        let receipt = s.request(query).await.unwrap();
        assert_eq!(
            receipt["result"]["state"], "applied",
            "fresh original no-ticket receipt: {receipt}"
        );
        let stepped = rig.call(&s, "manage.step", json!({})).await;
        assert_eq!(
            stepped["result"]["receipt"]["state"], "applied",
            "{stepped}"
        );
        let final_step = stepped["result"]["step"].as_u64().unwrap();
        let final_record: Value =
            serde_json::from_str(&rig.read(&s, &format!("@step/{final_step}")).await).unwrap();
        scan_record(&final_record, &canary);
        assert_eq!(
            final_record["llm_requests"],
            json!([]),
            "reply consumption cannot request again"
        );
        let state: Value =
            serde_json::from_str(&rig.read(&s, "/data/fast-loop.json").await).unwrap();
        if mode == 0 {
            assert_eq!(state["plan"]["text"], "Synthetic configured answer");
        }
        let trace = tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                for entry in std::fs::read_dir(rig.root.join("trace-receipts")).unwrap() {
                    let path = entry.unwrap().path();
                    if !path.to_string_lossy().ends_with(".trace.json") {
                        continue;
                    }
                    let trace: Value =
                        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                    if trace["records"].as_array().unwrap().last().unwrap()["step"] == final_step {
                        return trace;
                    }
                }
                native.alive();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("actual native settled trace publication");
        native.kill();
        drop(s);
        coglet_runtime::Runtime::import_trace(&trace).unwrap();
        for (digest, raw) in trace["blobs"].as_object().unwrap() {
            inspect(
                digest,
                &hex::decode(raw.as_str().unwrap()).unwrap(),
                &canary,
            );
        }
        let manifest = coglet_types::decode(
            "manifest",
            &hex::decode(
                trace["blobs"][trace["manifest_hash"].as_str().unwrap()]
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap()
        .deserialized::<Value>()
        .unwrap();
        let mut setup = json!({"manifest":manifest});
        for field in [
            "initial_files",
            "initial_effect_ids",
            "initial_actions",
            "initial_inbox_wakes",
            "initial_timers",
            "initial_llm_requests",
        ] {
            setup[field] = trace[field].clone();
        }
        // Independent native replay has no provider/receiver implementation.
        let mut replay = coglet_runtime::Runtime::from_fixture(&setup).unwrap();
        let mut engine = coglet_runtime::NativeEngine::new(
            include_bytes!("../fixtures/babybear-shadow.wasm").to_vec(),
            &setup["manifest"]["budgets"],
            33_554_432,
            262_144,
        )
        .unwrap();
        let records = trace["records"].as_array().unwrap();
        assert_eq!(records.len(), 2);
        let hashes = replay.replay(records, &mut engine).unwrap();
        for (record, hash) in records.iter().zip(&hashes) {
            scan_record(record, &canary);
            let files = serde_json::from_value(record["output_files"].clone()).unwrap();
            assert_eq!(
                coglet_runtime::Snapshot::new(files)
                    .unwrap()
                    .tree_hash()
                    .unwrap(),
                *hash
            );
        }
        assert_eq!(
            hashes.last().unwrap(),
            trace["final_hash"].as_str().unwrap()
        );
    }
    let after = scan(&rig.root, &canary);
    check_memory_git(memory_helper, &memory_path, &canary);
    assert!(scanned > 5 && after > 5);
    eprintln!(
        "configured compiled product mode={mode}: one native request, one HTTP call, raw/hex positive scan controls, {scanned}/{after} retained streams before/after restart, zero canary/actions; current memory Git composed={}; natural guest logs not credited",
        memory_helper.is_some()
    );
}
