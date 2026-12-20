//! Live-hub export and offline replica through the real `coglet` CLI. Synthetic
//! guest and data only; secret material below is fabricated sentinel bytes.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_coglet"))
        .args(args)
        .output()
        .unwrap()
}
fn ok(args: &[&str]) -> Value {
    let out = cli(args);
    assert!(
        out.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn fails(args: &[&str], needle: &str) {
    let out = cli(args);
    assert!(!out.status.success(), "{args:?} unexpectedly succeeded");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(needle), "{needle:?} not in {stderr}");
}
fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}
fn manifest() -> Value {
    json!({"version":"1.0","id":format!("coglet:{}",iroh::SecretKey::from_bytes(&[9;32]).public()),
        "subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":100000,"memory_pages":2,"host_bytes":1000000,"wall_time_us":2000000,"max_events":64}})
}

/// A real package + real `cogletd` run, producing a native-guest trace archive.
fn real_trace(dir: &Path) -> Value {
    let log = coglet_runtime::cbor(&json!({"level":"info","message":"backup fixture","fields":{}}))
        .unwrap();
    let escaped: String = log.iter().map(|b| format!("\\{b:02x}")).collect();
    let code = wat::parse_str(format!(
        r#"(module
        (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
        (memory (export "memory") 1 2) (data (i32.const 0) "{escaped}")
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
            i32.const 0 i32.const {} call $log drop i32.const 0))"#,
        log.len()
    ))
    .unwrap();
    fs::write(dir.join("input.wasm"), code).unwrap();
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&manifest()).unwrap(),
    )
    .unwrap();
    fs::write(dir.join("recipe"), b"precompiled WAT backup test").unwrap();
    fs::write(dir.join("policy"), b"unsigned local sandbox; no dispatch").unwrap();
    let package = dir.join("package");
    ok(&[
        "build",
        "--wasm",
        s(&dir.join("input.wasm")),
        "--manifest",
        s(&dir.join("manifest.json")),
        "--source-tree",
        &"a".repeat(64),
        "--recipe",
        s(&dir.join("recipe")),
        "--policy",
        s(&dir.join("policy")),
        "--output",
        s(&package),
    ]);
    let batches: Vec<_> = (0..2)
        .map(|step| json!([{"kind":"runtime.manage_step","source":manifest()["id"],"seq":step,"logical_time":step,"correlation_id":"1".repeat(32),"payload":{}}]))
        .collect();
    let events = dir.join("events.json");
    fs::write(&events, serde_json::to_vec(&batches).unwrap()).unwrap();
    let daemon = std::env::var_os("COGLET_TEST_DAEMON")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_coglet")).with_file_name("cogletd"));
    assert!(
        daemon.is_file(),
        "build cogletd first: cargo build -p coglet-runtime --features native-engine"
    );
    let trace = dir.join("trace.json");
    ok(&[
        "run",
        s(&package),
        "--events",
        s(&events),
        "--output",
        s(&trace),
        "--cogletd",
        s(&daemon),
    ]);
    serde_json::from_slice(&fs::read(trace).unwrap()).unwrap()
}

const SECRETS: &[(&str, &[u8])] = &[
    ("auth.json", b"SENTINEL-provider-auth-7f3a"),
    ("mcp-auth.json", b"SENTINEL-mcp-auth-91bc"),
    ("agent-token", b"SENTINEL-agent-token-5d20"),
    ("device.key", b"SENTINEL-device-private-key-c4e8"),
    (".softmax/bootstrap-credentials", b"SENTINEL-bootstrap-0a6f"),
    ("keys/hub-identity", b"SENTINEL-identity-b7d1"),
];

struct Hub {
    _root: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
    trace: Value,
}

fn hub() -> Hub {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    fs::create_dir(&state).unwrap();
    let trace = real_trace(root.path());
    {
        let mut store = coglet_runtime::trace::Store::open(
            state.join("traces.sqlite3"),
            coglet_runtime::trace::Limits {
                archive_bytes: 64 * 1024 * 1024,
                ..coglet_runtime::trace::Limits::default()
            },
        )
        .unwrap();
        store
            .ingest(
                "synthetic-run-1",
                1_000,
                &serde_json::to_vec(&trace).unwrap(),
            )
            .unwrap();
    }
    let receipts = state.join("receipts");
    fs::create_dir(&receipts).unwrap();
    let bytes = serde_json::to_vec(&trace).unwrap();
    let id = hex::encode(Sha256::digest(&bytes));
    fs::write(receipts.join(format!("{id}.trace.json")), &bytes).unwrap();
    fs::write(receipts.join(format!(".{id}.tmp")), b"partial").unwrap();
    for (path, bytes) in SECRETS {
        let path = state.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fs::write(state.join("notes.txt"), b"not allowlisted").unwrap();
    let config = root.path().join("export.json");
    fs::write(
        &config,
        serde_json::to_vec(&json!({"workspace_id":"ws-synthetic","state_root":state,
            "trace_store":"traces",
            "replay":{"runtime_bytes":16*1024*1024,"stack_bytes":64*1024,
                "archive_bytes":64*1024*1024,"max_traces":8,"min_traces":2}}))
        .unwrap(),
    )
    .unwrap();
    Hub {
        _root: root,
        state,
        config,
        trace,
    }
}

/// A WAL-mode gateway database that stays open (like the live hub) and keeps
/// committing paired rows in one transaction, so any torn snapshot is visible.
fn gateway(state: &Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(state.join("gateway.sqlite3")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
         CREATE TABLE a(id INTEGER PRIMARY KEY, pad BLOB NOT NULL);
         CREATE TABLE b(id INTEGER PRIMARY KEY, a INTEGER NOT NULL REFERENCES a(id));",
    )
    .unwrap();
    let tx = db.unchecked_transaction().unwrap();
    for _ in 0..20_000 {
        tx.execute("INSERT INTO a(pad) VALUES(zeroblob(1024))", [])
            .unwrap();
    }
    tx.commit().unwrap();
    db.execute_batch("PRAGMA wal_autocheckpoint=0; INSERT INTO b SELECT id,id FROM a;")
        .unwrap();
    db
}

fn export(h: &Hub, name: &str) -> (PathBuf, Value) {
    export_mode(h, name, false)
}

fn export_mode(h: &Hub, name: &str, compressed: bool) -> (PathBuf, Value) {
    let archive = h._root.path().join(name);
    let mut args = vec![
        "hub",
        "export",
        "--config",
        s(&h.config),
        "--output",
        s(&archive),
    ];
    if compressed {
        args.push("--zstd");
    }
    let out = ok(&args);
    (archive, out)
}

fn archive_bytes(archive: &Path) -> Vec<u8> {
    let bytes = fs::read(archive).unwrap();
    if bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        zstd::stream::decode_all(bytes.as_slice()).unwrap()
    } else {
        bytes
    }
}

fn manifest_of(archive: &Path) -> Value {
    let bytes = archive_bytes(archive);
    let magic = b"COGLET-HUB-EXPORT/1\n".len();
    let name = u16::from_be_bytes(bytes[magic..magic + 2].try_into().unwrap()) as usize;
    let at = magic + 2 + name;
    let len = u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    serde_json::from_slice(&bytes[at + 8..at + 8 + len]).unwrap()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

// Actual Store/Authority initializers, not a lookalike schema fixture. Private
// observation capsules exist independently of private-ownership-foundation.
const CAPSULE: &str = "SENTINEL-retained-private-capsule-83cd";

fn capsule(path: &Path) -> (coglet_hub::Store, coglet_hub::operator::Request) {
    use coglet_hub::operator::{PeerIdentity, Request, private::ObservationBasis};
    let mut store = coglet_hub::Store::open(path).unwrap();
    let request = Request::parse(
        &serde_json::to_vec(&json!({
            "version":"local-2", "operation_id":"ab".repeat(16), "timeout_ms":100,
            "op":"manage.tail_log", "params":{"device":"11".repeat(32),
            "target":format!("coglet:{}", "22".repeat(32)),"tail":{"from_offset":0}}
        }))
        .unwrap(),
    )
    .unwrap();
    let basis = ObservationBasis {
        actor: format!("coglet:{}", "33".repeat(32)),
        grant_generation: 1,
        delegation_generation: 1,
        policy_sha256: "44".repeat(32),
        monotonic_epoch: "55".repeat(16),
    };
    store
        .attach_admit(
            PeerIdentity {
                uid: 7,
                gid: None,
                pid: None,
            },
            &request,
            &basis,
            1000,
            u64::MAX,
        )
        .unwrap();
    store
        .attach_commit(
            7,
            &request,
            json!({"hex":hex::encode(CAPSULE),"next_offset":CAPSULE.len()}),
        )
        .unwrap();
    (store, request)
}

fn refusal_config(dir: &Path, state: &Path) -> PathBuf {
    let config = dir.join("export.json");
    fs::write(
        &config,
        serde_json::to_vec(&json!({
            "workspace_id":"ws-refusal", "state_root":state,
            "replay":{"runtime_bytes":16777216,"stack_bytes":65536,
            "archive_bytes":67108864,"min_traces":0,"max_traces":8}
        }))
        .unwrap(),
    )
    .unwrap();
    config
}

fn assert_export_refused(dir: &Path, state: &Path) {
    let config = refusal_config(dir, state);
    let output = dir.join("not-published");
    let out = cli(&[
        "hub",
        "export",
        "--config",
        s(&config),
        "--output",
        s(&output),
    ]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("protected Hub Store/Authority"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for bytes in [&out.stdout, &out.stderr] {
        assert!(!contains(bytes, CAPSULE.as_bytes()));
        assert!(!contains(bytes, hex::encode(CAPSULE).as_bytes()));
    }
    assert!(!output.exists());
    // The private staging snapshot is destroyed even when refusal occurs.
    assert!(fs::read_dir(dir).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".coglet-hub-export-")
    }));
}

#[test]
fn export_refuses_actual_hub_store_with_private_capsules() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    fs::create_dir(&state).unwrap();
    let path = state.join("kernel.db");
    let authority = coglet_proto::authority::Authority::open(&path).unwrap();
    let (mut store, request) = capsule(&path);
    let before = store.attach_retrieve(7, &request).unwrap();
    assert_export_refused(dir.path(), &state);
    assert_eq!(store.attach_retrieve(7, &request).unwrap(), before);
    // Both the retained capsule and real Store writer remain usable.
    assert_eq!(
        store
            .admit_events(
                "test-peer",
                "test-target",
                0,
                &[json!({"kind":"test.event","source":"test-source","seq":1,"payload":{}})]
            )
            .unwrap(),
        1
    );
    let reopened = coglet_hub::Store::open(&path).unwrap();
    assert_eq!(reopened.attach_retrieve(7, &request).unwrap(), before);
    drop(authority);
}

#[test]
fn export_refuses_renamed_store_and_authority_databases() {
    for authority_only in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        fs::create_dir(&state).unwrap();
        let path = state.join("ordinary.sqlite3");
        if authority_only {
            let _authority = coglet_proto::authority::Authority::open(&path).unwrap();
            let db = rusqlite::Connection::open(&path).unwrap();
            db.execute(
                "INSERT INTO proto_invites(hash,peer,grants) VALUES(?1,'peer','[]')",
                [CAPSULE],
            )
            .unwrap();
            assert_export_refused(dir.path(), &state);
            assert_eq!(
                db.query_row("SELECT hash FROM proto_invites", [], |r| r
                    .get::<_, String>(0))
                    .unwrap(),
                CAPSULE
            );
            db.execute("INSERT INTO proto_peers VALUES('still-writable')", [])
                .unwrap();
        } else {
            let (store, request) = capsule(&path);
            assert_export_refused(dir.path(), &state);
            assert_eq!(
                store.attach_retrieve(7, &request).unwrap()["result"]["hex"],
                hex::encode(CAPSULE)
            );
        }
    }
}

#[test]
fn export_refuses_database_disguised_as_content_addressed_receipt() {
    for authority_only in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.db");
        if authority_only {
            let _authority = coglet_proto::authority::Authority::open(&source).unwrap();
        } else {
            let _ = capsule(&source);
        }
        let db = rusqlite::Connection::open(&source).unwrap();
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        drop(db);
        let bytes = fs::read(&source).unwrap();
        let state = dir.path().join("state");
        let receipts = state.join("receipts");
        fs::create_dir_all(&receipts).unwrap();
        fs::write(
            receipts.join(format!(
                "{}.trace.json",
                hex::encode(Sha256::digest(&bytes))
            )),
            &bytes,
        )
        .unwrap();
        assert_export_refused(dir.path(), &state);
        assert_eq!(fs::read(&source).unwrap(), bytes);
    }
}

#[test]
fn export_refuses_store_without_private_ownership_feature() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    fs::create_dir(&state).unwrap();
    let path = state.join("ordinary.db");
    let _store = coglet_hub::Store::open(&path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    // Simulate the pre-ownership Store even in a feature-enabled test build.
    // The default build naturally has none of these tables.
    db.execute_batch(
        "DROP TABLE IF EXISTS private_policy;
        DROP TABLE IF EXISTS private_transfer; DROP TABLE IF EXISTS private_delivery_identity;",
    )
    .unwrap();
    assert!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='private_policy')",
            [],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert_export_refused(dir.path(), &state);
    db.execute(
        "INSERT INTO events(target,event) VALUES('target',?1)",
        [CAPSULE],
    )
    .unwrap();
}

#[test]
fn replica_refuses_protected_store_with_valid_manifest_and_digests() {
    for (authority_only, disguised) in [(false, false), (true, false), (false, true), (true, true)]
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.db");
        if authority_only {
            let _authority = coglet_proto::authority::Authority::open(&path).unwrap();
        } else {
            let _ = capsule(&path);
        }
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        drop(db);
        let bytes = fs::read(&path).unwrap();
        let digest = hex::encode(Sha256::digest(&bytes));
        let receipt = format!("traces/receipts/{digest}.trace.json");
        let file = if disguised {
            receipt.as_str()
        } else {
            "sqlite/ordinary.sqlite3"
        };
        let kind = if disguised { "trace" } else { "sqlite" };
        let name = if disguised { "receipts" } else { "ordinary" };
        let manifest = serde_json::to_vec(&json!({
            "format":1,"kind":"coglet-hub-export","workspace_id":"ws-forged",
            "export_id":"00".repeat(16),"exported_at_ms":0,
            "files":[{"name":name,"kind":kind,"file":file,
                "sha256":digest,"bytes":bytes.len(),"journal_head":null,"records":null,"observed_ms":null}],
            // Recheck would try to interpret this as a trace store. Refusal must win first.
            "trace_store":"ordinary", "excluded":[],"deny_rules":[],
            "replay":{"runtime_bytes":16777216,"stack_bytes":65536,
                "archive_bytes":67108864,"min_traces":0,"max_traces":8}
        })).unwrap();
        let mut archive = b"COGLET-HUB-EXPORT/1\n".to_vec();
        for (name, data) in [
            ("MANIFEST.json", manifest.as_slice()),
            (file, bytes.as_slice()),
        ] {
            archive.extend_from_slice(&(name.len() as u16).to_be_bytes());
            archive.extend_from_slice(name.as_bytes());
            archive.extend_from_slice(&(data.len() as u64).to_be_bytes());
            archive.extend_from_slice(data);
        }
        archive.extend_from_slice(&0u16.to_be_bytes());
        let input = dir.path().join("valid-archive");
        fs::write(&input, archive).unwrap();
        let root = dir.path().join("replica");
        let out = cli(&["hub", "replica", s(&input), "--root", s(&root)]);
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("protected Hub Store/Authority"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!contains(&out.stderr, hex::encode(CAPSULE).as_bytes()));
        assert!(!contains(&out.stdout, CAPSULE.as_bytes()));
        assert!(!root.exists());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn export_under_write_load_neither_blocks_writers_nor_corrupts_sqlite() {
    let h = hub();
    let writer = gateway(&h.state);
    let stop = Arc::new(AtomicBool::new(false));
    let commits = Arc::new(AtomicU64::new(0));
    let worst_us = Arc::new(AtomicU64::new(0));
    let handle = {
        let (stop, commits, worst_us, path) = (
            stop.clone(),
            commits.clone(),
            worst_us.clone(),
            h.state.join("gateway.sqlite3"),
        );
        std::thread::spawn(move || {
            let db = rusqlite::Connection::open(path).unwrap();
            db.busy_timeout(Duration::from_secs(5)).unwrap();
            while !stop.load(Ordering::Relaxed) {
                let begun = Instant::now();
                let tx = db.unchecked_transaction().unwrap();
                tx.execute("INSERT INTO a(pad) VALUES(zeroblob(1024))", [])
                    .unwrap();
                tx.execute("INSERT INTO b(a) VALUES(last_insert_rowid())", [])
                    .unwrap();
                tx.commit().unwrap(); // a blocked writer would error or stall here
                worst_us.fetch_max(begun.elapsed().as_micros() as u64, Ordering::Relaxed);
                commits.fetch_add(1, Ordering::Relaxed);
            }
        })
    };
    while commits.load(Ordering::Relaxed) < 20 {
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut during = 0;
    let mut archives = Vec::new();
    for round in 0..3 {
        let before = commits.load(Ordering::Relaxed);
        let (archive, out) = export_mode(&h, &format!("load-{round}"), round != 0);
        during += commits.load(Ordering::Relaxed) - before;
        assert!(out["excluded"].as_u64().unwrap() >= SECRETS.len() as u64);
        archives.push(archive);
    }
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    assert!(during > 0, "writer made no progress while exports ran");
    // No commit waited anywhere near the writer's 5 s busy timeout.
    assert!(
        worst_us.load(Ordering::Relaxed) < 2_000_000,
        "writer stalled {} us",
        worst_us.load(Ordering::Relaxed)
    );
    for (round, archive) in archives.iter().enumerate() {
        let root = h._root.path().join(format!("replica-{round}"));
        ok(&["hub", "replica", s(archive), "--root", s(&root)]);
        let copy = rusqlite::Connection::open(root.join("sqlite/gateway.sqlite3")).unwrap();
        let integrity: String = copy
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        // Single snapshot: every pair committed atomically is fully present or absent.
        let (a, b): (i64, i64) = copy
            .query_row(
                "SELECT (SELECT count(*) FROM a),(SELECT count(*) FROM b)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(a, b);
        assert!(a >= 20_000);
    }
    // The live database is intact and still writable after the exports.
    let total: i64 = writer
        .query_row("SELECT count(*) FROM b", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 20_000 + commits.load(Ordering::Relaxed) as i64);
}

#[test]
fn secret_material_is_absent_from_archive_and_listed_in_manifest() {
    secret_exclusions(false);
}

#[test]
fn compressed_export_preserves_secret_exclusions() {
    secret_exclusions(true);
}

fn secret_exclusions(compressed: bool) {
    let h = hub();
    let _writer = gateway(&h.state); // leaves live -wal/-shm sidecars on disk
    assert!(h.state.join("gateway.sqlite3-wal").exists());
    // A deleted value is not logical state, but SQLite online backup alone
    // retains it in freelist pages when secure_delete is off.
    let db = rusqlite::Connection::open(h.state.join("gateway.sqlite3")).unwrap();
    db.execute_batch("PRAGMA secure_delete=OFF; CREATE TABLE discarded(value);")
        .unwrap();
    db.execute(
        "INSERT INTO discarded VALUES (?1)",
        ["SENTINEL-deleted".repeat(1000)],
    )
    .unwrap();
    db.execute_batch("DROP TABLE discarded;").unwrap();
    let (archive, _) = export_mode(&h, "archive", compressed);
    let bytes = archive_bytes(&archive);
    for (path, secret) in SECRETS {
        assert!(!contains(&bytes, secret), "{path} content leaked");
    }
    assert!(!contains(&bytes, b"SENTINEL"));
    let manifest = manifest_of(&archive);
    let excluded: Vec<(String, String)> = manifest["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["path"].as_str().unwrap().into(),
                e["rule"].as_str().unwrap().into(),
            )
        })
        .collect();
    for (path, _) in SECRETS {
        let top = path.split('/').next().unwrap();
        assert!(
            excluded.iter().any(|(p, _)| p == path || p == top),
            "{path} not listed in the manifest exclusions: {excluded:?}"
        );
    }
    for sidecar in ["gateway.sqlite3-wal", "gateway.sqlite3-shm"] {
        assert!(excluded.contains(&(sidecar.into(), "sqlite-sidecar".into())));
    }
    assert!(excluded.contains(&("notes.txt".into(), "not-allowlisted".into())));
    assert_eq!(manifest["workspace_id"], "ws-synthetic");
    assert!(manifest["export_id"].as_str().unwrap().len() == 32);
    assert!(manifest["deny_rules"].as_array().unwrap().len() >= 4);
    let files: Vec<&str> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["file"].as_str().unwrap())
        .collect();
    assert!(
        files
            .iter()
            .all(|f| f.starts_with("sqlite/") || f.starts_with("traces/"))
    );
    assert!(files.contains(&"sqlite/gateway.sqlite3") && files.contains(&"sqlite/traces.sqlite3"));
    // A hub that holds a secret under an allowlisted-looking name is still denied.
    fs::write(h.state.join("provider-auth.sqlite3"), b"SENTINEL-db").unwrap();
    let (archive, _) = export_mode(&h, "second", compressed);
    assert!(!contains(&archive_bytes(&archive), b"SENTINEL"));
}

#[test]
fn replica_boots_offline_and_passes_inspect_and_replay_checks() {
    offline_roundtrip(false);
}

#[test]
fn compressed_export_roundtrips_offline() {
    offline_roundtrip(true);
}

fn offline_roundtrip(compressed: bool) {
    let h = hub();
    let _writer = gateway(&h.state);
    let (archive, summary) = export_mode(&h, "archive", compressed);
    let root = h._root.path().join("replica");
    let report = ok(&["hub", "replica", s(&archive), "--root", s(&root)]);
    assert_eq!(report["export_id"], summary["export_id"]);
    assert_eq!(report["offline"], true);
    assert_eq!(report["activated"], false);
    assert_eq!(report["traces_replayed"], 2); // trace store + receipt directory
    assert_eq!(
        report["replayed_records"].as_u64().unwrap() as usize,
        2 * h.trace["records"].as_array().unwrap().len()
    );
    assert!(root.join("OFFLINE-REPLICA").is_file());
    let config: Value =
        serde_json::from_slice(&fs::read(root.join("replica.json")).unwrap()).unwrap();
    assert_eq!(
        (config["mode"].as_str(), config["providers"].as_str()),
        (Some("offline"), Some("none"))
    );
    // `coglet inspect` over a trace read back out of the replica's own store.
    let store = coglet_runtime::trace::Store::open(
        root.join("sqlite/traces.sqlite3"),
        coglet_runtime::trace::Limits {
            archive_bytes: 64 * 1024 * 1024,
            ..coglet_runtime::trace::Limits::default()
        },
    )
    .unwrap();
    let entry = store
        .query(coglet_runtime::trace::Query {
            coglet: None,
            run: None,
            since: 0,
            until: i64::MAX,
            limit: 10,
        })
        .unwrap()
        .remove(0);
    let trace = root.join("replayed.trace.json");
    fs::write(&trace, store.fetch(&entry.id).unwrap()).unwrap();
    let inspected = ok(&["inspect", s(&trace)]);
    assert_eq!(inspected["final_hash"], h.trace["final_hash"]);
    assert_eq!(inspected["code_hash"], h.trace["code_hash"]);
    // The replica holds no credentials and reuses nothing from the hub root.
    for entry in walk(&root) {
        let rel = entry.strip_prefix(&root).unwrap();
        // Reopening a store recreates its own -shm/-wal; those are not hub state.
        let name = rel.to_string_lossy();
        if name.ends_with("-shm") || name.ends_with("-wal") {
            continue;
        }
        assert!(
            coglet_cli::hub_export::deny_reason(rel).is_none()
                || rel.ends_with("replayed.trace.json"),
            "{rel:?}"
        );
        assert!(!contains(&fs::read(&entry).unwrap(), b"SENTINEL"));
    }
    let copy = rusqlite::Connection::open(root.join("sqlite/gateway.sqlite3")).unwrap();
    let rows: i64 = copy
        .query_row("SELECT count(*) FROM b", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 20_000);
    fails(
        &["hub", "replica", s(&archive), "--root", s(&root)],
        "replica root must be new",
    );
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[test]
fn compressed_and_plain_exports_have_identical_logical_contents() {
    let h = hub();
    // Keep WAL sidecars stable across scans: opening a WAL DB read-only during
    // the first export may create them even when no writer was initially open.
    let _live = rusqlite::Connection::open(h.state.join("traces.sqlite3")).unwrap();
    _live
        .execute_batch("PRAGMA journal_mode=WAL; SELECT count(*) FROM sqlite_schema;")
        .unwrap();
    let (plain, plain_summary) = export(&h, "plain");
    let (compressed, compressed_summary) = export_mode(&h, "compressed", true);
    assert!(
        fs::read(&plain)
            .unwrap()
            .starts_with(b"COGLET-HUB-EXPORT/1\n")
    );
    assert!(
        fs::read(&compressed)
            .unwrap()
            .starts_with(&[0x28, 0xb5, 0x2f, 0xfd])
    );
    let mut a = manifest_of(&plain);
    let mut b = manifest_of(&compressed);
    for manifest in [&mut a, &mut b] {
        manifest.as_object_mut().unwrap().remove("export_id");
        manifest.as_object_mut().unwrap().remove("exported_at_ms");
    }
    assert_eq!(a, b);
    for (archive, summary, name) in [
        (&plain, plain_summary, "p"),
        (&compressed, compressed_summary, "z"),
    ] {
        let bytes = fs::read(archive).unwrap();
        assert_eq!(
            summary["archive_sha256"],
            hex::encode(Sha256::digest(&bytes))
        );
        assert_eq!(summary["archive_bytes"], bytes.len());
        let root = h._root.path().join(name);
        ok(&["hub", "replica", s(archive), "--root", s(&root)]);
        // Replica recheck opens SQLite in WAL mode, which can change physical
        // header bytes. Compare the inner payloads before that reopen instead.
        let bytes = archive_bytes(archive);
        let mut at = b"COGLET-HUB-EXPORT/1\n".len();
        loop {
            let len = u16::from_be_bytes(bytes[at..at + 2].try_into().unwrap()) as usize;
            at += 2;
            if len == 0 {
                break;
            }
            let name = std::str::from_utf8(&bytes[at..at + len]).unwrap();
            at += len;
            let len = u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
            at += 8;
            if name != "MANIFEST.json" {
                let file = a["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|file| file["file"] == name)
                    .unwrap();
                assert_eq!(
                    file["sha256"],
                    hex::encode(Sha256::digest(&bytes[at..at + len]))
                );
            }
            at += len;
        }
        assert_eq!(at, bytes.len());
    }
    let before = fs::read(&compressed).unwrap();
    fails(
        &[
            "hub",
            "export",
            "--config",
            s(&h.config),
            "--output",
            s(&compressed),
            "--zstd",
        ],
        "output already exists",
    );
    assert_eq!(before, fs::read(compressed).unwrap());
}

#[test]
fn compressed_replica_rejects_declared_size_overflow_and_cleans_root() {
    let h = hub();
    let (archive, _) = export(&h, "plain");
    let original = manifest_of(&archive);
    for sizes in [vec![8 * 1024 * 1024 * 1024u64 + 1], vec![u64::MAX, 1]] {
        let mut manifest = original.clone();
        for (entry, size) in manifest["files"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .zip(sizes)
        {
            entry["bytes"] = json!(size);
        }
        let data = serde_json::to_vec(&manifest).unwrap();
        let mut inner = b"COGLET-HUB-EXPORT/1\n".to_vec();
        inner.extend_from_slice(&13u16.to_be_bytes());
        inner.extend_from_slice(b"MANIFEST.json");
        inner.extend_from_slice(&(data.len() as u64).to_be_bytes());
        inner.extend_from_slice(&data);
        inner.extend_from_slice(&0u16.to_be_bytes());
        let bad = h._root.path().join("overflow.zst");
        fs::write(&bad, zstd::stream::encode_all(inner.as_slice(), 3).unwrap()).unwrap();
        let root = h._root.path().join("overflow-root");
        fails(
            &["hub", "replica", s(&bad), "--root", s(&root)],
            "output limit",
        );
        assert!(!root.exists());
    }
}

#[test]
fn truncated_compressed_replica_cleans_root() {
    let h = hub();
    let (archive, _) = export_mode(&h, "compressed", true);
    let bytes = fs::read(&archive).unwrap();
    let root = h._root.path().join("bad-root");
    let bad = h._root.path().join("bad.zst");
    // Include loss of just the checksum/end marker, after all inner data decoded.
    for len in [1, 4, bytes.len() / 2, bytes.len() - 1, bytes.len() - 4] {
        fs::write(&bad, &bytes[..len]).unwrap();
        let out = cli(&["hub", "replica", s(&bad), "--root", s(&root)]);
        assert!(!out.status.success(), "accepted truncation at {len}");
        assert!(!root.exists());
    }
    for tail in [
        vec![0],
        bytes.clone(),
        zstd::stream::encode_all(&b""[..], 3).unwrap(),
        vec![0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0],
    ] {
        let mut data = bytes.clone();
        data.extend(tail);
        fs::write(&bad, data).unwrap();
        fails(&["hub", "replica", s(&bad), "--root", s(&root)], "trailing");
        assert!(!root.exists());
    }
    let mut data = bytes;
    let last = data.len() - 1;
    data[last] ^= 1;
    fs::write(&bad, data).unwrap();
    assert!(
        !cli(&["hub", "replica", s(&bad), "--root", s(&root)])
            .status
            .success()
    );
    assert!(!root.exists());
}

#[test]
fn export_and_replica_refuse_unsafe_inputs() {
    let h = hub();
    let (archive, _) = export(&h, "archive");
    fails(
        &[
            "hub",
            "export",
            "--config",
            s(&h.config),
            "--output",
            s(&archive),
        ],
        "output already exists",
    );
    // Tampering with any archived byte is caught and leaves no replica behind.
    let mut bytes = fs::read(&archive).unwrap();
    let last = bytes.len() - 10;
    bytes[last] ^= 1;
    let bad = h._root.path().join("tampered");
    fs::write(&bad, &bytes).unwrap();
    let root = h._root.path().join("bad-replica");
    fails(
        &["hub", "replica", s(&bad), "--root", s(&root)],
        "differs from manifest",
    );
    assert!(!root.exists());
    let truncated = h._root.path().join("truncated");
    fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
    fails(
        &[
            "hub",
            "replica",
            s(&truncated),
            "--root",
            s(&h._root.path().join("t-replica")),
        ],
        "truncated",
    );
    fails(
        &[
            "hub",
            "replica",
            s(&h.config),
            "--root",
            s(&h._root.path().join("n-replica")),
        ],
        "not a coglet hub export",
    );
    fs::create_dir(h.state.join("nested")).unwrap();
    fs::copy(
        h.state.join("traces.sqlite3"),
        h.state.join("nested/traces.db"),
    )
    .unwrap();
    fails(
        &[
            "hub",
            "export",
            "--config",
            s(&h.config),
            "--output",
            s(&h._root.path().join("duplicate")),
        ],
        "duplicate database name",
    );
    fs::remove_file(h.state.join("nested/traces.db")).unwrap();
    // A database that is not in WAL mode would block its writers during a copy.
    let db = rusqlite::Connection::open(h.state.join("legacy.sqlite3")).unwrap();
    db.execute_batch("PRAGMA journal_mode=DELETE; CREATE TABLE t(x);")
        .unwrap();
    fails(
        &[
            "hub",
            "export",
            "--config",
            s(&h.config),
            "--output",
            s(&h._root.path().join("n")),
        ],
        "would block its writers",
    );
}
