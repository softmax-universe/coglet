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
    let archive = h._root.path().join(name);
    let out = ok(&[
        "hub",
        "export",
        "--config",
        s(&h.config),
        "--output",
        s(&archive),
    ]);
    (archive, out)
}

fn manifest_of(archive: &Path) -> Value {
    let bytes = fs::read(archive).unwrap();
    let magic = b"COGLET-HUB-EXPORT/1\n".len();
    let name = u16::from_be_bytes(bytes[magic..magic + 2].try_into().unwrap()) as usize;
    let at = magic + 2 + name;
    let len = u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    serde_json::from_slice(&bytes[at + 8..at + 8 + len]).unwrap()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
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
        let (archive, out) = export(&h, &format!("load-{round}"));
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
    let (archive, _) = export(&h, "archive");
    let bytes = fs::read(&archive).unwrap();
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
    let (archive, _) = export(&h, "second");
    assert!(!contains(&fs::read(archive).unwrap(), b"SENTINEL"));
}

#[test]
fn replica_boots_offline_and_passes_inspect_and_replay_checks() {
    let h = hub();
    let _writer = gateway(&h.state);
    let (archive, summary) = export(&h, "archive");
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
