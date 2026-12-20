//! Backup/restore-verification through the real `coglet` CLI. Synthetic guest and
//! data only; no provider, vault, router, device or private content.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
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
fn file_hash(p: &Path) -> String {
    hex::encode(Sha256::digest(fs::read(p).unwrap()))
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

struct Host {
    _root: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
    trace: Value,
}
const RUNTIME_WAL: &str = "runtime";

fn host(min_traces: usize) -> Host {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    fs::create_dir(&state).unwrap();
    let trace = real_trace(root.path());
    // Real trace store, ingested through the production coglet-trace API.
    let traces = state.join("traces.sqlite3");
    {
        let mut store = coglet_runtime::trace::Store::open(
            &traces,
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
    // A second database with a real foreign key, in WAL mode like production.
    {
        let db = rusqlite::Connection::open(state.join("gateway.sqlite3")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;
             CREATE TABLE parent(id INTEGER PRIMARY KEY, label TEXT NOT NULL);
             CREATE TABLE child(id INTEGER PRIMARY KEY, parent INTEGER NOT NULL REFERENCES parent(id));
             INSERT INTO parent VALUES(1,'synthetic'); INSERT INTO child VALUES(1,1);",
        )
        .unwrap();
        // Keep one committed row only in the WAL: the backup must still contain it.
        db.execute_batch("PRAGMA wal_autocheckpoint=0; INSERT INTO parent VALUES(2,'wal-only');")
            .unwrap();
        std::mem::forget(db); // keep the connection (and WAL content) alive for the backup
    }
    // A real runtime WAL carrying the archived trace's journal records.
    {
        let mut wal = coglet_runtime::DurableStore::open(&state.join("runtime.wal")).unwrap();
        for record in trace["records"].as_array().unwrap() {
            wal.commit(&json!({"managed": {"code_pending": false}}), Some(record))
                .unwrap();
        }
    }
    // A cogletd-style content-addressed receipt directory (what `trace_archive`
    // publishes), holding the same real trace plus an atomic-write temporary.
    {
        let receipts = state.join("receipts");
        fs::create_dir(&receipts).unwrap();
        let bytes = serde_json::to_vec(&trace).unwrap();
        let id = hex::encode(Sha256::digest(&bytes));
        fs::write(receipts.join(format!("{id}.trace.json")), &bytes).unwrap();
        fs::write(receipts.join(format!(".{id}.tmp")), b"partial").unwrap();
    }
    let config = root.path().join("backup.json");
    fs::write(
        &config,
        serde_json::to_vec(&json!({
            "sqlite": {"gateway": state.join("gateway.sqlite3"), "traces": traces},
            "wal": {RUNTIME_WAL: state.join("runtime.wal")},
            "trace_store": "traces",
            "trace_dirs": {"receipts": state.join("receipts")},
            "replay": {"runtime_bytes": 16*1024*1024, "stack_bytes": 64*1024,
                "archive_bytes": 64*1024*1024, "max_traces": 8, "min_traces": min_traces}
        }))
        .unwrap(),
    )
    .unwrap();
    Host {
        _root: root,
        state,
        config,
        trace,
    }
}

fn run_backup(h: &Host, name: &str) -> (PathBuf, PathBuf) {
    let archive = h._root.path().join(name);
    let digest = h._root.path().join(format!("{name}.sha256"));
    let out = ok(&[
        "backup",
        "--config",
        s(&h.config),
        "--output",
        s(&archive),
        "--digest-out",
        s(&digest),
    ]);
    assert_eq!(
        out["manifest_sha256"].as_str().unwrap(),
        fs::read_to_string(&digest).unwrap().trim()
    );
    (archive, digest)
}

#[test]
fn backup_restore_replays_real_trace_and_stays_isolated() {
    let h = host(1);
    let before: Vec<_> = ["traces.sqlite3", "runtime.wal"]
        .iter()
        .map(|n| file_hash(&h.state.join(n)))
        .collect();
    let (archive, digest) = run_backup(&h, "archive");
    // Source files unchanged by the backup; archive is private and sidecar-free.
    let after: Vec<_> = ["traces.sqlite3", "runtime.wal"]
        .iter()
        .map(|n| file_hash(&h.state.join(n)))
        .collect();
    assert_eq!(before, after);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [
            archive.clone(),
            archive.join("manifest.json"),
            digest.clone(),
        ] {
            assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o077, 0);
        }
    }
    let restored = h._root.path().join("restored");
    let report = ok(&[
        "verify-backup",
        "--archive",
        s(&archive),
        "--digest-file",
        s(&digest),
        "--restore-root",
        s(&restored),
    ]);
    assert_eq!(report["traces_replayed"], 2); // trace store + receipt directory
    assert_eq!(
        report["replayed_records"].as_u64().unwrap() as usize,
        2 * h.trace["records"].as_array().unwrap().len()
    );
    assert_eq!(report["activated"], false);
    assert!(restored.join("ISOLATED-RESTORE").is_file());
    // The WAL-only row survived: the live WAL-mode file was not copied raw.
    let copy = rusqlite::Connection::open(restored.join("sqlite/gateway.sqlite3")).unwrap();
    let rows: i64 = copy
        .query_row("SELECT count(*) FROM parent", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 2);
    // Journal head recorded in the manifest equals the last archived record hash.
    let manifest: Value =
        serde_json::from_slice(&fs::read(archive.join("manifest.json")).unwrap()).unwrap();
    let wal = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "wal")
        .unwrap();
    assert_eq!(
        wal["journal_head"],
        h.trace["records"].as_array().unwrap().last().unwrap()["record_hash"]
    );
    // A second restore root is independent; an existing root is never reused.
    fails(
        &[
            "verify-backup",
            "--archive",
            s(&archive),
            "--digest-file",
            s(&digest),
            "--restore-root",
            s(&restored),
        ],
        "restore root must be new",
    );
}

#[test]
fn backup_refuses_running_wal_owner_and_existing_output() {
    let h = host(1);
    let _owner = coglet_runtime::DurableStore::open(&h.state.join("runtime.wal")).unwrap();
    let archive = h._root.path().join("archive");
    let digest = h._root.path().join("archive.sha256");
    fails(
        &[
            "backup",
            "--config",
            s(&h.config),
            "--output",
            s(&archive),
            "--digest-out",
            s(&digest),
        ],
        "quiesce cogletd",
    );
    drop(_owner);
    let (archive, digest) = run_backup(&h, "ok");
    fails(
        &[
            "backup",
            "--config",
            s(&h.config),
            "--output",
            s(&archive),
            "--digest-out",
            s(&digest),
        ],
        "File exists",
    );
}

#[test]
fn verify_refuses_tampering_wrong_digest_and_incomplete_closure() {
    let h = host(1);
    let (archive, digest) = run_backup(&h, "archive");
    let verify = |archive: &Path, digest: &Path, root: &str, needle: &str| {
        fails(
            &[
                "verify-backup",
                "--archive",
                s(archive),
                "--digest-file",
                s(digest),
                "--restore-root",
                s(&h._root.path().join(root)),
            ],
            needle,
        )
    };
    // Wrong trusted digest (a rewritten manifest would present as exactly this).
    let wrong = h._root.path().join("wrong.sha256");
    fs::write(&wrong, format!("{}\n", "0".repeat(64))).unwrap();
    verify(&archive, &wrong, "r1", "does not match the trusted value");
    // Flipped database byte.
    let victim = archive.join("sqlite/gateway.sqlite3");
    let mut bytes = fs::read(&victim).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&victim, &bytes).unwrap();
    verify(&archive, &digest, "r2", "differs from manifest");
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&victim, &bytes).unwrap();
    // Truncated WAL.
    let wal = archive.join("wal/runtime.wal");
    let mut raw = fs::read(&wal).unwrap();
    raw.truncate(raw.len() - 3);
    fs::write(&wal, &raw).unwrap();
    verify(&archive, &digest, "r3", "differs from manifest");
    // Extra file outside the manifest closure.
    let (archive2, digest2) = run_backup(&h, "archive2");
    fs::write(archive2.join("sqlite/extra.sqlite3"), b"x").unwrap();
    verify(&archive2, &digest2, "r4", "file set differs");
    // Zero replayed traces cannot satisfy a required minimum.
    let empty = host(1);
    fs::write(
        &empty.config,
        serde_json::to_vec(&json!({
            "sqlite": {"gateway": empty.state.join("gateway.sqlite3")},
            "wal": {}, "replay": {"runtime_bytes": 16*1024*1024, "stack_bytes": 64*1024,
                "archive_bytes": 1024, "max_traces": 1, "min_traces": 1}
        }))
        .unwrap(),
    )
    .unwrap();
    let out = cli(&[
        "backup",
        "--config",
        s(&empty.config),
        "--output",
        s(&empty._root.path().join("a")),
        "--digest-out",
        s(&empty._root.path().join("a.sha256")),
    ]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("needs a trace_store"));
}

#[test]
fn verify_refuses_archive_whose_replay_minimum_is_unmet() {
    let h = host(1);
    // Same state, but the archive pins a minimum above what the store holds.
    let mut config: Value = serde_json::from_slice(&fs::read(&h.config).unwrap()).unwrap();
    config["replay"]["min_traces"] = json!(3);
    config["replay"]["max_traces"] = json!(3);
    fs::write(&h.config, serde_json::to_vec(&config).unwrap()).unwrap();
    let (archive, digest) = run_backup(&h, "archive");
    fails(
        &[
            "verify-backup",
            "--archive",
            s(&archive),
            "--digest-file",
            s(&digest),
            "--restore-root",
            s(&h._root.path().join("restored")),
        ],
        "fewer than the required 3",
    );
}

#[test]
fn verify_refuses_a_receipt_whose_archive_validation_fails() {
    let h = host(1);
    // Corrupt the receipt BEFORE backup (self-consistent digest, so only the
    // independent replay can notice): rename it to its new content digest.
    let receipts = h.state.join("receipts");
    let (name, _) = fs::read_dir(&receipts)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| (e.path(), ()))
        .next()
        .unwrap();
    let mut trace: Value = serde_json::from_slice(&fs::read(&name).unwrap()).unwrap();
    let real = trace["final_hash"].as_str().unwrap().to_owned();
    let flipped = if real.ends_with('0') { '1' } else { '0' };
    trace["final_hash"] = json!(format!("{}{flipped}", &real[..real.len() - 1]));
    let bytes = serde_json::to_vec(&trace).unwrap();
    fs::remove_file(&name).unwrap();
    fs::write(
        receipts.join(format!(
            "{}.trace.json",
            hex::encode(Sha256::digest(&bytes))
        )),
        &bytes,
    )
    .unwrap();
    let (archive, digest) = run_backup(&h, "archive");
    let out = cli(&[
        "verify-backup",
        "--archive",
        s(&archive),
        "--digest-file",
        s(&digest),
        "--restore-root",
        s(&h._root.path().join("restored")),
    ]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("final hash"), "{stderr}");
    // No restore root was left claiming success.
    assert!(!String::from_utf8_lossy(&out.stdout).contains("traces_replayed"));
}

#[test]
fn backup_requires_a_wal_lock_as_proof_of_quiescence() {
    let h = host(0);
    let mut config: Value = serde_json::from_slice(&fs::read(&h.config).unwrap()).unwrap();
    config["wal"] = json!({});
    fs::write(&h.config, serde_json::to_vec(&config).unwrap()).unwrap();
    fails(
        &[
            "backup",
            "--config",
            s(&h.config),
            "--output",
            s(&h._root.path().join("archive")),
            "--digest-out",
            s(&h._root.path().join("archive.sha256")),
        ],
        "at least one WAL is required",
    );
}

#[test]
fn backup_refuses_a_misnamed_receipt() {
    let h = host(1);
    fs::write(
        h.state
            .join("receipts")
            .join(format!("{}.trace.json", "a".repeat(64))),
        b"{}",
    )
    .unwrap();
    fails(
        &[
            "backup",
            "--config",
            s(&h.config),
            "--output",
            s(&h._root.path().join("archive")),
            "--digest-out",
            s(&h._root.path().join("archive.sha256")),
        ],
        "not its content digest",
    );
}
