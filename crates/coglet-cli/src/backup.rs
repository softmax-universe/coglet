//! Quiesced nightly backup and isolated restore verification for a cogletd host.
//!
//! Host-operator tooling, not a surface, hub RPC or guest capability. Backup takes
//! an exclusive advisory lock on every runtime WAL (a live daemon owns that lock,
//! so a running daemon makes the backup refuse instead of copying a moving file),
//! uses SQLite's online backup API for every database (never a raw file copy), and
//! writes a manifest whose SHA-256 the caller keeps in trusted storage outside the
//! archive. Verification restores into a NEW private root that is marked isolated,
//! re-checks every digest, SQLite integrity/foreign keys, WAL chain reopen, the
//! archive blob closure of every retained trace and an independent native replay of
//! the newest traces with no provider, vault or router reachable. It never
//! activates the copy, replaces live data or reverses external effects.
use super::{private_file, read};
use anyhow::{Context, Result, anyhow, bail, ensure};
use coglet_runtime::{DurableStore, NativeEngine, Runtime, Snapshot, digest};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const FORMAT: u64 = 1;
pub(crate) const MAX_STATE_FILE: u64 = 8 * 1024 * 1024 * 1024;
pub(crate) const MAX_MANIFEST: usize = 16 * 1024 * 1024;
const MARKER: &str = "ISOLATED-RESTORE";

/// Trusted operator configuration (a file owned by the service account).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// SQLite databases to back up, by stable name (gateway, authority, traces...).
    #[serde(default)]
    pub sqlite: BTreeMap<String, PathBuf>,
    /// Runtime WAL files to back up while their owner is stopped.
    #[serde(default)]
    pub wal: BTreeMap<String, PathBuf>,
    /// The `sqlite` entry that is a coglet-trace archive store; its traces are
    /// replayed. Omit only when the host has no trace receipts yet.
    #[serde(default)]
    pub trace_store: Option<String>,
    /// Directories of content-addressed `<sha256>.trace.json` receipts published
    /// by cogletd (`trace_archive`), by stable name. Each file is copied and replayed.
    #[serde(default)]
    pub trace_dirs: BTreeMap<String, PathBuf>,
    pub replay: Replay,
}
/// Explicit bounds; no hidden defaults. Pinned into the manifest digest.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Replay {
    pub runtime_bytes: u32,
    pub stack_bytes: u32,
    /// Must equal the trace store's retained archive-byte policy.
    pub archive_bytes: usize,
    /// Newest traces independently replayed per source (bounds nightly time).
    pub max_traces: usize,
    /// Verification fails unless at least this many were replayed in total.
    pub min_traces: usize,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u64,
    files: Vec<Entry>,
    trace_store: Option<String>,
    replay: Replay,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) file: String,
    pub(crate) sha256: String,
    pub(crate) bytes: u64,
    /// Last WAL journal record hash (null for an empty journal) and record count.
    pub(crate) journal_head: Option<String>,
    pub(crate) records: Option<u64>,
    /// Receipt file modification time (Unix ms) at backup, for newest-first replay.
    pub(crate) observed_ms: Option<u64>,
}

pub(crate) fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}
pub(crate) fn lower_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn valid_receipt_name(name: &str) -> bool {
    name.strip_suffix(".trace.json").is_some_and(lower_hex64)
}
pub(crate) fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .with_context(|| format!("create private directory {}", path.display()))
}
pub(crate) fn open_regular(path: &Path) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "not a regular file: {}",
        path.display()
    );
    Ok(file)
}
pub(crate) fn checks(db: &Connection) -> Result<()> {
    let rows = db
        .prepare("PRAGMA integrity_check")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(rows == ["ok"], "SQLite integrity check failed");
    ensure!(
        db.prepare("PRAGMA foreign_key_check")?
            .query([])?
            .next()?
            .is_none(),
        "SQLite foreign key check failed"
    );
    Ok(())
}
pub(crate) fn wal_summary(path: &Path) -> Result<(Option<String>, u64)> {
    let before = fs::metadata(path)?.len();
    let store = DurableStore::open(path).map_err(|e| anyhow!("WAL does not validate: {e}"))?;
    // Opening recovers by truncating a torn tail; a backup must never silently
    // describe a different (shorter) journal than the one it copied.
    ensure!(
        fs::metadata(path)?.len() == before,
        "WAL has an unrecovered partial tail; start and stop cogletd once, then retry"
    );
    let head = store
        .records()
        .last()
        .map(|r| {
            r["record_hash"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("journal record without hash"))
        })
        .transpose()?;
    Ok((head, store.records().len() as u64))
}

/// SQLite online-backup API copy of a live (possibly WAL-mode) database into the
/// existing empty `target`; the live file is never copied raw. `pages_per_step`
/// of `i32::MAX` copies in one step under a single read snapshot, which cannot be
/// restarted by concurrent writers (WAL readers never block them).
pub(crate) fn online_copy(
    source: &Path,
    target: &Path,
    name: &str,
    pages_per_step: i32,
) -> Result<()> {
    let live = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .with_context(|| format!("open {name} read-only"))?;
    crate::sqlite::busy_timeout(&live, std::time::Duration::from_secs(10))?;
    let mut copy = Connection::open_with_flags(
        target,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    rusqlite::backup::Backup::new(&live, &mut copy)?.run_to_completion(
        pages_per_step,
        std::time::Duration::from_millis(1),
        None,
    )?;
    checks(&copy).with_context(|| format!("backup of {name}"))?;
    // One self-contained file: no sidecar WAL/SHM belongs to the archive.
    copy.pragma_update(None, "journal_mode", "DELETE")?;
    Ok(())
}

/// Create a new archive directory. Returns the manifest bytes' SHA-256, which the
/// caller must store outside the archive (checksums are integrity, not authority).
pub fn backup(config: &Config, out: &Path) -> Result<String> {
    for name in config
        .sqlite
        .keys()
        .chain(config.wal.keys())
        .chain(config.trace_dirs.keys())
    {
        ensure!(valid_name(name), "invalid state name");
    }
    ensure!(
        config
            .sqlite
            .keys()
            .all(|name| !config.wal.contains_key(name)),
        "state names must be unique"
    );
    ensure!(
        !config.sqlite.is_empty() || !config.wal.is_empty() || !config.trace_dirs.is_empty(),
        "nothing to back up"
    );
    if let Some(store) = &config.trace_store {
        ensure!(
            config.sqlite.contains_key(store),
            "trace_store must name a sqlite entry"
        );
    }
    ensure!(
        config.replay.min_traces <= config.replay.max_traces,
        "replay.min_traces exceeds max_traces"
    );
    ensure!(
        config.replay.min_traces == 0
            || config.trace_store.is_some()
            || !config.trace_dirs.is_empty(),
        "replay.min_traces needs a trace_store or trace_dirs"
    );
    ensure!(
        !config.wal.is_empty(),
        "at least one WAL is required: its exclusive lock is the proof the daemon is stopped"
    );
    private_dir(out)?;
    private_dir(&out.join("wal"))?;
    private_dir(&out.join("sqlite"))?;
    private_dir(&out.join("traces"))?;
    let mut files = Vec::new();
    // Every WAL lock is taken before anything is copied and held until the manifest
    // is written, so a daemon that starts mid-backup is refused by its own lock.
    let mut held = Vec::new();
    for (name, source) in &config.wal {
        let original = open_regular(source)?;
        original.try_lock().map_err(|_| {
            anyhow!(
                "WAL {name} cannot be locked (running daemon or no lock support); quiesce cogletd before backup"
            )
        })?;
        held.push((name.clone(), original));
    }
    for (name, dir) in &config.trace_dirs {
        private_dir(&out.join("traces").join(name))?;
        let mut names = Vec::new();
        for item in fs::read_dir(dir).with_context(|| format!("read trace dir {name}"))? {
            let item = item?;
            let file_name = item
                .file_name()
                .into_string()
                .map_err(|_| anyhow!("non-UTF-8 receipt name"))?;
            // Atomic publication leaves only dot-prefixed temporaries behind.
            if file_name.starts_with('.') && file_name.ends_with(".tmp") {
                continue;
            }
            ensure!(
                valid_receipt_name(&file_name),
                "unexpected file in trace dir"
            );
            names.push(file_name);
        }
        names.sort();
        for file_name in names {
            let source = dir.join(&file_name);
            let mut handle = open_regular(&source)?;
            let observed_ms = handle
                .metadata()?
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as u64;
            let mut bytes = Vec::new();
            (&mut handle)
                .take(MAX_STATE_FILE + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= config.replay.archive_bytes as u64,
                "receipt exceeds replay.archive_bytes"
            );
            let digest = sha(&bytes);
            ensure!(
                file_name == format!("{digest}.trace.json"),
                "receipt name is not its content digest"
            );
            let relative = format!("traces/{name}/{file_name}");
            private_file(&out.join(&relative), &bytes)?;
            files.push(Entry {
                name: name.clone(),
                kind: "trace".into(),
                file: relative,
                sha256: digest,
                bytes: bytes.len() as u64,
                journal_head: None,
                records: None,
                observed_ms: Some(observed_ms),
            });
        }
    }
    for (name, original) in &mut held {
        let mut bytes = Vec::new();
        original.take(MAX_STATE_FILE + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_STATE_FILE, "WAL too large");
        let name = name.clone();
        let relative = format!("wal/{name}.wal");
        let copy = out.join(&relative);
        private_file(&copy, &bytes)?;
        let (journal_head, records) = wal_summary(&copy)?;
        files.push(Entry {
            name: name.clone(),
            kind: "wal".into(),
            file: relative,
            sha256: sha(&bytes),
            bytes: bytes.len() as u64,
            journal_head,
            records: Some(records),
            observed_ms: None,
        });
    }
    for (name, source) in &config.sqlite {
        let relative = format!("sqlite/{name}.sqlite3");
        let target = out.join(&relative);
        private_file(&target, &[])?;
        online_copy(source, &target, name, 64)?;
        for sidecar in ["-wal", "-shm", "-journal"] {
            ensure!(
                !out.join(format!("{relative}{sidecar}")).exists(),
                "backup left a SQLite sidecar file"
            );
        }
        let bytes = read(&target, MAX_STATE_FILE)?;
        files.push(Entry {
            name: name.clone(),
            kind: "sqlite".into(),
            file: relative,
            sha256: sha(&bytes),
            bytes: bytes.len() as u64,
            journal_head: None,
            records: None,
            observed_ms: None,
        });
    }
    let manifest = serde_json::to_vec(&Manifest {
        format: FORMAT,
        files,
        trace_store: config.trace_store.clone(),
        replay: config.replay.clone(),
    })?;
    ensure!(
        manifest.len() <= MAX_MANIFEST,
        "manifest exceeds {MAX_MANIFEST} bytes; too many archived files to verify later"
    );
    private_file(&out.join("manifest.json"), &manifest)?;
    fs::File::open(out)?.sync_all()?;
    drop(held); // WAL locks are released only after the archive is complete
    Ok(sha(&manifest))
}

fn walk(root: &Path, dir: &Path, found: &mut BTreeSet<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let kind = fs::symlink_metadata(&path)?.file_type();
        if kind.is_dir() {
            walk(root, &path, found)?;
        } else {
            ensure!(kind.is_file(), "archive contains a non-regular entry");
            found.insert(
                path.strip_prefix(root)?
                    .to_str()
                    .ok_or_else(|| anyhow!("non-UTF-8 archive path"))?
                    .to_owned(),
            );
        }
    }
    Ok(())
}

/// Replay one archived trace with its own pinned code. Nothing here can reach a
/// provider, vault, router or device: the engine only receives recorded inputs.
pub(crate) fn replay_trace(trace: &Value, replay: &Replay) -> Result<usize> {
    Runtime::import_trace(trace).map_err(|e| anyhow!("trace archive closure: {e}"))?;
    let raw = hex::decode(
        trace["blobs"][trace["manifest_hash"].as_str().context("manifest pin")?]
            .as_str()
            .context("manifest blob")?,
    )?;
    let manifest: Value = coglet_types::decode("manifest", &raw)
        .map_err(|e| anyhow!("manifest: {e}"))?
        .deserialized()?;
    let mut setup = json!({"manifest": manifest});
    for key in [
        "initial_files",
        "initial_effect_ids",
        "initial_actions",
        "initial_inbox_wakes",
        "initial_timers",
        "initial_llm_requests",
    ] {
        setup[key] = trace[key].clone();
    }
    let code = hex::decode(
        setup["initial_files"]["/code/bin/step.wasm"]
            .as_str()
            .context("archived guest code")?,
    )?;
    ensure!(
        trace["code_hash"] == digest(&code),
        "archived code differs from its pin"
    );
    let mut records = trace["records"].as_array().context("records")?.clone();
    ensure!(
        !records.is_empty(),
        "archived trace has no records; it proves nothing about replay"
    );
    if !trace["trailing_boundary"].is_null() {
        records.push(trace["trailing_boundary"].clone());
    }
    let mut engine = NativeEngine::new(
        code,
        &setup["manifest"]["budgets"],
        replay.runtime_bytes,
        replay.stack_bytes,
    )
    .map_err(|e| anyhow!("native engine: {e}"))?;
    let hashes = Runtime::from_fixture(&setup)
        .map_err(|e| anyhow!("fixture: {e}"))?
        .replay(&records, &mut engine)
        .map_err(|e| anyhow!("replay: {e}"))?;
    ensure!(hashes.len() == records.len(), "replay count mismatch");
    for (record, hash) in records.iter().zip(&hashes) {
        if record.get("output_files").is_some_and(Value::is_object) {
            let files = serde_json::from_value(record["output_files"].clone())?;
            let tree = Snapshot::new(files)
                .and_then(|s| s.tree_hash())
                .map_err(|e| anyhow!("{e}"))?;
            ensure!(
                &tree == hash,
                "replayed state hash differs from archived coglet-fs hash"
            );
        }
    }
    match hashes.last() {
        Some(hash) => ensure!(
            trace["final_hash"] == *hash,
            "replayed final hash differs from archive"
        ),
        None => ensure!(
            trace["initial_hash"] == trace["final_hash"],
            "empty replay changed state"
        ),
    }
    Ok(records.len())
}

/// Restore into a NEW isolated root and verify it. `expected_digest` is the value
/// `backup` returned, read from trusted storage. The restored copy carries an
/// `ISOLATED-RESTORE` marker; no code here activates it.
pub fn verify(archive: &Path, expected_digest: &str, restore_root: &Path) -> Result<Value> {
    ensure!(lower_hex64(expected_digest), "invalid manifest digest");
    let manifest_bytes = read(&archive.join("manifest.json"), MAX_MANIFEST as u64)?;
    ensure!(
        sha(&manifest_bytes) == expected_digest,
        "manifest digest does not match the trusted value"
    );
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)?;
    ensure!(manifest.format == FORMAT, "unsupported archive format");
    let mut found = BTreeSet::new();
    walk(archive, archive, &mut found)?;
    let mut expected: BTreeSet<String> = manifest.files.iter().map(|f| f.file.clone()).collect();
    ensure!(
        expected.len() == manifest.files.len(),
        "duplicate manifest file"
    );
    expected.insert("manifest.json".into());
    ensure!(found == expected, "archive file set differs from manifest");
    ensure!(!restore_root.exists(), "restore root must be new");
    private_dir(restore_root)?;
    private_dir(&restore_root.join("wal"))?;
    private_dir(&restore_root.join("sqlite"))?;
    private_dir(&restore_root.join("traces"))?;
    private_file(
        &restore_root.join(MARKER),
        b"Verification copy. Never start a daemon on it or overwrite live state; external effects are not reversible.\n",
    )?;
    let mut names = BTreeSet::new();
    for entry in &manifest.files {
        ensure!(valid_name(&entry.name), "invalid name in manifest");
        ensure!(
            entry.file == canonical_file(entry)?,
            "manifest file path is not canonical"
        );
        ensure!(lower_hex64(&entry.sha256), "invalid file digest");
        let bytes = read(&archive.join(&entry.file), MAX_STATE_FILE)?;
        ensure!(
            bytes.len() as u64 == entry.bytes && sha(&bytes) == entry.sha256,
            "archived file differs from manifest: {}",
            entry.name
        );
        let target = restore_root.join(&entry.file);
        if entry.kind == "trace" {
            let dir = target.parent().context("trace parent")?;
            if !dir.exists() {
                private_dir(dir)?;
            }
        }
        private_file(&target, &bytes)?;
        if entry.kind != "trace" {
            ensure!(
                names.insert(entry.name.clone()),
                "duplicate state name in manifest"
            );
        }
    }
    let (replayed, steps) = recheck(
        &manifest.files,
        &manifest.trace_store,
        &manifest.replay,
        restore_root,
    )?;
    Ok(json!({
        "restored_root": restore_root,
        "isolated_marker": MARKER,
        "files": manifest.files.len(),
        "wal_heads": manifest.files.iter().filter(|f| f.kind == "wal")
            .map(|f| (f.name.clone(), f.journal_head.clone())).collect::<BTreeMap<_, _>>(),
        "traces_replayed": replayed,
        "replayed_records": steps,
        "activated": false
    }))
}

/// Canonical archive-relative path of a manifest entry; rejects unknown kinds.
pub(crate) fn canonical_file(entry: &Entry) -> Result<String> {
    Ok(match entry.kind.as_str() {
        "wal" => format!("wal/{}.wal", entry.name),
        "sqlite" => format!("sqlite/{}.sqlite3", entry.name),
        "trace" => {
            ensure!(lower_hex64(&entry.sha256), "invalid file digest");
            format!("traces/{}/{}.trace.json", entry.name, entry.sha256)
        }
        _ => bail!("unknown state kind"),
    })
}

/// Reopen every restored database/WAL twice from disk and natively replay the
/// newest traces. Shared by backup verification and the hub replica. Returns
/// (traces replayed, records replayed).
pub(crate) fn recheck(
    files: &[Entry],
    trace_store: &Option<String>,
    replay: &Replay,
    root: &Path,
) -> Result<(usize, usize)> {
    let mut paths = BTreeMap::new();
    for entry in files.iter().filter(|f| f.kind != "trace") {
        paths.insert(
            entry.name.clone(),
            (entry.kind.clone(), root.join(&entry.file)),
        );
    }
    // Close and reopen: every restored state must open twice from disk.
    for round in 0..2 {
        for entry in files.iter().filter(|f| f.kind != "trace") {
            let (kind, path) = &paths[&entry.name];
            if kind == "sqlite" {
                let db = Connection::open_with_flags(
                    path,
                    OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
                )?;
                checks(&db).with_context(|| format!("restored {} (open {round})", entry.name))?;
            } else {
                let (head, records) = wal_summary(path)?;
                ensure!(
                    head == entry.journal_head && Some(records) == entry.records,
                    "restored WAL journal head differs from manifest: {}",
                    entry.name
                );
            }
        }
    }
    let mut replayed = 0usize;
    let mut steps = 0usize;
    if let Some(store_name) = trace_store {
        let (_, path) = paths
            .get(store_name)
            .filter(|(kind, _)| kind == "sqlite")
            .ok_or_else(|| anyhow!("manifest trace_store is not an archived database"))?;
        let store = coglet_runtime::trace::Store::open(
            path,
            coglet_runtime::trace::Limits {
                archive_bytes: replay.archive_bytes,
                ..coglet_runtime::trace::Limits::default()
            },
        )
        .map_err(|e| anyhow!("trace store: {e}"))?;
        let ids = {
            let db = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            let mut statement = db.prepare(
                "SELECT id FROM entries GROUP BY id ORDER BY max(observed_at) DESC, id LIMIT ?1",
            )?;
            statement
                .query_map([replay.max_traces as i64], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        for id in ids {
            // fetch() rechecks the content digest and the full archive closure.
            let bytes = store
                .fetch(&id)
                .map_err(|e| anyhow!("archived trace {id}: {e}"))?;
            steps += replay_trace(&serde_json::from_slice(&bytes)?, replay)?;
            replayed += 1;
        }
    }
    // Receipt directories published by cogletd: each file is content-addressed,
    // so the digest check above already proved the bytes; replay the newest.
    let mut by_dir: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for entry in files.iter().filter(|f| f.kind == "trace") {
        by_dir.entry(&entry.name).or_default().push(entry);
    }
    for (_, mut entries) in by_dir {
        entries.sort_by(|a, b| {
            b.observed_ms
                .cmp(&a.observed_ms)
                .then_with(|| a.sha256.cmp(&b.sha256))
        });
        for entry in entries.into_iter().take(replay.max_traces) {
            let bytes = read(&root.join(&entry.file), MAX_STATE_FILE)?;
            steps += replay_trace(&serde_json::from_slice(&bytes)?, replay)
                .with_context(|| format!("receipt {}", entry.sha256))?;
            replayed += 1;
        }
    }
    ensure!(
        replayed >= replay.min_traces,
        "replayed {replayed} traces, fewer than the required {}",
        replay.min_traces
    );
    Ok((replayed, steps))
}

/// Parse a trusted backup configuration file.
pub fn load_config(path: &Path) -> Result<Config> {
    serde_json::from_slice(&read(path, 1024 * 1024)?).context("backup configuration")
}
