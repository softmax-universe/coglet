//! Non-blocking export of live hub state and an isolated offline replica.
//!
//! Sibling of `backup`: that tool quiesces a stopped daemon, this one runs against
//! a LIVE hub. Every SQLite database is copied with the online-backup API in one
//! step under a single WAL read snapshot (readers never block WAL writers, and one
//! step cannot be restarted by concurrent commits); a database that is not in WAL
//! mode is refused because the copy would block its writers. Nothing is ever
//! copied raw, and nothing is exported unless it is explicitly allowlisted: the
//! state root is scanned, a central deny-list (`deny_reason`) removes secret
//! material and SQLite sidecars first, and every excluded path is recorded with
//! its rule in `MANIFEST.json`. The archive is a framed stream, optionally zstd-wrapped
//! (manifest first, then files); `replica` unpacks it into a NEW private root,
//! re-checks every digest, reopens each database and natively replays the newest
//! traces. Recognized raw Hub Store/Authority databases are refused by schema.
//! Unknown databases are not certified public; operators must assess their content.
//! Nothing here activates a replica.
use crate::backup::{
    Entry, MAX_MANIFEST, Replay, canonical_file, lower_hex64, online_copy, open_regular,
    private_dir, recheck, sha, valid_name, valid_receipt_name,
};
use crate::private_file;
mod compression;
mod eligibility;
use anyhow::{Context, Result, anyhow, ensure};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const FORMAT: u64 = 1;
const KIND: &str = "coglet-hub-export";
const MAGIC: &[u8] = b"COGLET-HUB-EXPORT/1\n";
const MANIFEST: &str = "MANIFEST.json";
const MARKER: &str = "OFFLINE-REPLICA";
const MAX_DEPTH: usize = 6;

/// Every rule that can keep a path out of an export, with its manifest reason.
/// The deny-list is checked BEFORE the allowlist, so a denied path can never be
/// included whatever it looks like.
pub const DENY_RULES: &[(&str, &str)] = &[
    (
        "secret-name",
        "device keys, tokens, bootstrap credentials, provider auth files, keystores",
    ),
    ("secret-extension", "private key / certificate containers"),
    (
        "secret-dir",
        "credential directories such as .softmax, .ssh, .gnupg",
    ),
    (
        "sqlite-sidecar",
        "WAL/SHM/journal sidecars (the snapshot is self-contained)",
    ),
];
const NAME_EXACT: &[&str] = &[
    "auth.json",
    "mcp-auth.json",
    "agent-token",
    ".env",
    ".netrc",
    "authorized_keys",
    "known_hosts",
];
const NAME_PARTS: &[&str] = &[
    "token",
    "secret",
    "credential",
    "bootstrap",
    "password",
    "passwd",
    "private",
    "identity",
    "keystore",
    "devicekey",
    "device-key",
    "device_key",
    "apikey",
    "api-key",
    "api_key",
];
const SECRET_EXT: &[&str] = &[
    "key", "pem", "p8", "p12", "pfx", "der", "jks", "secret", "token", "cred",
];
const SECRET_DIRS: &[&str] = &[".softmax", ".ssh", ".gnupg", ".aws", ".config"];
const SIDECARS: &[&str] = &["-wal", "-shm", "-journal"];

/// The single deny-list. Returns the rule id when `rel` (state-root relative) must
/// never be exported, matching case-insensitively on every path component.
pub fn deny_reason(rel: &Path) -> Option<&'static str> {
    for part in rel.components() {
        let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
        if SECRET_DIRS.contains(&name.as_str()) {
            return Some("secret-dir");
        }
        if SIDECARS.iter().any(|s| name.ends_with(s)) {
            return Some("sqlite-sidecar");
        }
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
        if NAME_EXACT.contains(&name.as_str())
            || NAME_PARTS.iter().any(|p| name.contains(p))
            || stem == "auth"
            || stem.ends_with("-auth")
            || stem.ends_with("_auth")
            || name.starts_with("id_")
        {
            return Some("secret-name");
        }
        if name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| SECRET_EXT.contains(&ext))
        {
            return Some("secret-extension");
        }
    }
    None
}

/// Trusted operator configuration for `coglet hub export`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportConfig {
    /// Stable identifier of the hub workspace, recorded in the manifest.
    pub workspace_id: String,
    /// Hub state directory scanned for allowlisted state.
    pub state_root: PathBuf,
    /// Exported database (by file stem) that is a coglet-trace store, replayed by `replica`.
    #[serde(default)]
    pub trace_store: Option<String>,
    pub replay: Replay,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Excluded {
    path: String,
    rule: String,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ExportManifest {
    format: u64,
    kind: String,
    workspace_id: String,
    export_id: String,
    exported_at_ms: u64,
    files: Vec<Entry>,
    trace_store: Option<String>,
    replay: Replay,
    excluded: Vec<Excluded>,
    deny_rules: Vec<String>,
}

pub fn load_config(path: &Path) -> Result<ExportConfig> {
    serde_json::from_slice(&crate::read(path, 1024 * 1024)?).context("hub export configuration")
}

#[derive(Default)]
struct Plan {
    sqlite: BTreeMap<String, PathBuf>,
    /// (receipt directory name, file name, source)
    receipts: Vec<(String, String, PathBuf)>,
    excluded: Vec<Excluded>,
}
impl Plan {
    fn exclude(&mut self, rel: &Path, rule: &str) {
        self.excluded.push(Excluded {
            path: rel.to_string_lossy().into_owned(),
            rule: rule.into(),
        });
    }
}

/// Deny-by-default scan: only `*.sqlite3|*.sqlite|*.db` databases and
/// content-addressed `<sha256>.trace.json` receipts survive; everything else is
/// listed as excluded without being opened.
fn scan(root: &Path, dir: &Path, depth: usize, plan: &mut Plan) -> Result<()> {
    let mut items = fs::read_dir(dir)
        .with_context(|| format!("read {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()?;
    items.sort_by_key(|i| i.file_name());
    for item in items {
        let path = item.path();
        let rel = path.strip_prefix(root)?.to_owned();
        if let Some(rule) = deny_reason(&rel) {
            plan.exclude(&rel, rule);
            continue;
        }
        let kind = fs::symlink_metadata(&path)?.file_type();
        if kind.is_dir() {
            if depth >= MAX_DEPTH {
                plan.exclude(&rel, "too-deep");
            } else {
                scan(root, &path, depth + 1, plan)?;
            }
            continue;
        }
        let name = item.file_name().to_string_lossy().into_owned();
        if !kind.is_file() {
            plan.exclude(&rel, "non-regular");
        } else if let Some((stem, ext)) = name.rsplit_once('.')
            && ["sqlite3", "sqlite", "db"].contains(&ext)
        {
            if !valid_name(stem) {
                plan.exclude(&rel, "invalid-name");
            } else if plan.sqlite.contains_key(stem) {
                anyhow::bail!("duplicate database name: {stem}; use distinct file stems");
            } else {
                plan.sqlite.insert(stem.to_owned(), path);
            }
        } else if valid_receipt_name(&name) {
            let parent = path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if valid_name(&parent) {
                plan.receipts.push((parent, name, path));
            } else {
                plan.exclude(&rel, "invalid-name");
            }
        } else {
            plan.exclude(&rel, "not-allowlisted");
        }
    }
    Ok(())
}

fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut file = open_regular(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok((hex::encode(hasher.finalize()), total));
        }
        hasher.update(&buffer[..n]);
        total += n as u64;
    }
}

fn frame(out: &mut impl Write, path: &str, len: u64, src: &mut impl Read) -> Result<()> {
    out.write_all(&u16::try_from(path.len())?.to_be_bytes())?;
    out.write_all(path.as_bytes())?;
    out.write_all(&len.to_be_bytes())?;
    ensure!(
        std::io::copy(&mut src.take(len), out)? == len,
        "{path} changed while streaming"
    );
    Ok(())
}

fn now_ms() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as u64)
}

/// Snapshot the live hub into a NEW archive file. Writers are never blocked.
/// Returns a summary including the archive and manifest SHA-256 (keep the
/// manifest digest outside the archive; checksums are integrity, not authority).
pub fn export(config: &ExportConfig, output: &Path) -> Result<Value> {
    export_with_compression(config, output, false)
}

/// Optionally wrap the unchanged inner archive in one streaming zstd frame.
pub fn export_with_compression(config: &ExportConfig, output: &Path, zstd: bool) -> Result<Value> {
    ensure!(
        !config.workspace_id.is_empty()
            && config.workspace_id.len() <= 128
            && config
                .workspace_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
        "invalid workspace_id"
    );
    ensure!(
        config.replay.min_traces <= config.replay.max_traces,
        "replay.min_traces exceeds max_traces"
    );
    ensure!(!output.exists(), "output already exists");
    let root = fs::canonicalize(&config.state_root).context("state_root")?;
    let mut plan = Plan::default();
    scan(&root, &root, 0, &mut plan)?;
    if let Some(store) = &config.trace_store {
        ensure!(
            plan.sqlite.contains_key(store),
            "trace_store must name an exported database"
        );
    }
    ensure!(
        !plan.sqlite.is_empty() || !plan.receipts.is_empty(),
        "nothing to export"
    );
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::Builder::new()
        .prefix(".coglet-hub-export-")
        .tempdir_in(parent)?;
    private_dir(&stage.path().join("sqlite"))?;
    private_dir(&stage.path().join("traces"))?;
    let mut files = Vec::new();
    for (name, source) in &plan.sqlite {
        let live = Connection::open_with_flags(
            source,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .with_context(|| format!("open {name} read-only"))?;
        let mode: String = live.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        ensure!(
            mode.eq_ignore_ascii_case("wal"),
            "database {name} is in {mode} mode; a non-WAL copy would block its writers"
        );
        drop(live);
        let entry = Entry {
            name: name.clone(),
            kind: "sqlite".into(),
            file: String::new(),
            sha256: String::new(),
            bytes: 0,
            journal_head: None,
            records: None,
            observed_ms: None,
        };
        let relative = canonical_file(&entry)?;
        let target = stage.path().join(&relative);
        private_file(&target, &[])?;
        online_copy(source, &target, name, i32::MAX)?;
        eligibility::refuse_protected_database(&target)?;
        // Compact only the isolated copy: online backup preserves freelist pages,
        // which may retain deleted credentials. Never VACUUM the live database.
        Connection::open(&target)?.execute_batch("VACUUM;")?;
        let (sha256, bytes) = hash_file(&target)?;
        files.push(Entry {
            file: relative,
            sha256,
            bytes,
            ..entry
        });
    }
    for (dir, file_name, source) in &plan.receipts {
        let mut handle = open_regular(source)?;
        let observed_ms = handle
            .metadata()?
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as u64;
        let mut bytes = Vec::new();
        (&mut handle)
            .take(config.replay.archive_bytes as u64 + 1)
            .read_to_end(&mut bytes)?;
        let digest = sha(&bytes);
        if bytes.len() > config.replay.archive_bytes || *file_name != format!("{digest}.trace.json")
        {
            plan.excluded.push(Excluded {
                path: format!("{dir}/{file_name}"),
                rule: "receipt-invalid".into(),
            });
            continue;
        }
        let relative = format!("traces/{dir}/{file_name}");
        if !stage.path().join("traces").join(dir).exists() {
            private_dir(&stage.path().join("traces").join(dir))?;
        }
        private_file(&stage.path().join(&relative), &bytes)?;
        eligibility::refuse_disguised_database(&stage.path().join(&relative))?;
        files.push(Entry {
            name: dir.clone(),
            kind: "trace".into(),
            file: relative,
            sha256: digest,
            bytes: bytes.len() as u64,
            journal_head: None,
            records: None,
            observed_ms: Some(observed_ms),
        });
    }
    // Defense in depth: the deny-list also gates what the archive will contain.
    for entry in &files {
        ensure!(
            deny_reason(Path::new(&entry.file)).is_none(),
            "denied path reached the archive: {}",
            entry.file
        );
    }
    let manifest = serde_json::to_vec_pretty(&ExportManifest {
        format: FORMAT,
        kind: KIND.into(),
        workspace_id: config.workspace_id.clone(),
        export_id: hex::encode(&iroh::SecretKey::generate().to_bytes()[..16]),
        exported_at_ms: now_ms()?,
        files: std::mem::take(&mut files),
        trace_store: config.trace_store.clone(),
        replay: config.replay.clone(),
        excluded: std::mem::take(&mut plan.excluded),
        deny_rules: DENY_RULES
            .iter()
            .map(|(id, why)| format!("{id}: {why}"))
            .collect(),
    })?;
    ensure!(manifest.len() <= MAX_MANIFEST, "manifest too large");
    let parsed: ExportManifest = serde_json::from_slice(&manifest)?;
    if zstd {
        let overhead =
            MAGIC.len() as u64 + 2 + MANIFEST.len() as u64 + 8 + manifest.len() as u64 + 2;
        let total = parsed.files.iter().try_fold(overhead, |sum, entry| {
            sum.checked_add(2 + entry.file.len() as u64 + 8)?
                .checked_add(entry.bytes)
        });
        ensure!(
            total.is_some_and(|n| n <= compression::MAX_BYTES),
            "compressed archive output limit exceeded"
        );
    }
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut out = std::io::BufWriter::new(tmp.as_file_mut());
        if zstd {
            let mut encoder = zstd::stream::write::Encoder::new(&mut out, 3)?;
            encoder.include_checksum(true)?;
            write_archive(&mut encoder, &manifest, &parsed, stage.path())?;
            encoder.finish()?;
        } else {
            write_archive(&mut out, &manifest, &parsed, stage.path())?;
        }
        out.flush()?;
    }
    if zstd {
        ensure!(
            tmp.as_file().metadata()?.len() <= compression::MAX_BYTES,
            "compressed archive input limit exceeded"
        );
    }
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(output)
        .with_context(|| format!("publish {} (will not overwrite)", output.display()))?;
    fs::File::open(parent)?.sync_all()?;
    let (archive_sha256, archive_bytes) = hash_file(output)?;
    Ok(
        json!({"archive": output, "archive_sha256": archive_sha256, "archive_bytes": archive_bytes,
        "manifest_sha256": sha(&manifest), "export_id": parsed.export_id,
        "files": parsed.files.len(), "excluded": parsed.excluded.len()}),
    )
}

fn write_archive(
    out: &mut impl Write,
    manifest: &[u8],
    parsed: &ExportManifest,
    stage: &Path,
) -> Result<()> {
    out.write_all(MAGIC)?;
    frame(out, MANIFEST, manifest.len() as u64, &mut &manifest[..])?;
    for entry in &parsed.files {
        let mut src = open_regular(&stage.join(&entry.file))?;
        frame(out, &entry.file, entry.bytes, &mut src)?;
    }
    out.write_all(&0u16.to_be_bytes())?;
    Ok(())
}

fn read_exact_vec(input: &mut impl Read, len: usize) -> Result<Vec<u8>> {
    let mut buffer = vec![0u8; len];
    input.read_exact(&mut buffer).context("truncated archive")?;
    Ok(buffer)
}
fn next_frame(input: &mut impl Read) -> Result<Option<(String, u64)>> {
    let len = u16::from_be_bytes(read_exact_vec(input, 2)?.try_into().unwrap()) as usize;
    if len == 0 {
        return Ok(None);
    }
    let path = String::from_utf8(read_exact_vec(input, len)?).context("non-UTF-8 path")?;
    let size = u64::from_be_bytes(read_exact_vec(input, 8)?.try_into().unwrap());
    Ok(Some((path, size)))
}

/// Unpack `archive` into the NEW private `root` and prove it: digests, database
/// integrity (reopened twice) and native replay of the newest traces. The root is
/// removed again if anything fails. No provider, vault, router or device is
/// reachable. Known raw Hub databases are refused, but unknown database content
/// is not certified credential-free.
pub fn replica(archive: &Path, root: &Path) -> Result<Value> {
    ensure!(!root.exists(), "replica root must be new");
    private_dir(root)?;
    unpack(archive, root).inspect_err(|_| {
        let _ = fs::remove_dir_all(root);
    })
}

fn unpack(archive: &Path, root: &Path) -> Result<Value> {
    let mut input = compression::Input::open(archive)?;
    ensure!(
        read_exact_vec(&mut input, MAGIC.len())? == MAGIC,
        "not a coglet hub export"
    );
    let (first, size) = next_frame(&mut input)?.context("empty archive")?;
    ensure!(first == MANIFEST, "manifest must be the first entry");
    ensure!(size <= MAX_MANIFEST as u64, "manifest too large");
    let manifest: ExportManifest =
        serde_json::from_slice(&read_exact_vec(&mut input, size as usize)?).context("manifest")?;
    ensure!(
        manifest.format == FORMAT && manifest.kind == KIND,
        "unsupported archive"
    );
    input.check_declared_bytes(manifest.files.iter().map(|entry| entry.bytes))?;
    let mut expected = BTreeMap::new();
    let mut names = BTreeSet::new();
    for entry in &manifest.files {
        ensure!(valid_name(&entry.name), "invalid name in manifest");
        ensure!(lower_hex64(&entry.sha256), "invalid file digest");
        ensure!(
            matches!(entry.kind.as_str(), "sqlite" | "trace")
                && entry.file == canonical_file(entry)?
                && deny_reason(Path::new(&entry.file)).is_none(),
            "manifest entry not allowed: {}",
            entry.file
        );
        ensure!(
            entry.kind == "trace" || names.insert(&entry.name),
            "duplicate state name in manifest"
        );
        ensure!(
            expected.insert(entry.file.clone(), entry).is_none(),
            "duplicate manifest file"
        );
    }
    for dir in ["sqlite", "traces"] {
        private_dir(&root.join(dir))?;
    }
    while let Some((path, size)) = next_frame(&mut input)? {
        let entry = expected
            .remove(&path)
            .ok_or_else(|| anyhow!("archive entry not in manifest: {path}"))?;
        ensure!(
            size == entry.bytes,
            "archived file differs from manifest: {path}"
        );
        let target = root.join(&path);
        let dir = target.parent().context("parent")?;
        if !dir.exists() {
            private_dir(dir)?;
        }
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let mut hasher = Sha256::new();
        let mut remaining = size;
        let mut buffer = vec![0u8; 1 << 20];
        while remaining > 0 {
            let n = (buffer.len() as u64).min(remaining) as usize;
            input
                .read_exact(&mut buffer[..n])
                .context("truncated archive")?;
            hasher.update(&buffer[..n]);
            file.write_all(&buffer[..n])?;
            remaining -= n as u64;
        }
        ensure!(
            hex::encode(hasher.finalize()) == entry.sha256,
            "archived file differs from manifest: {path}"
        );
        file.as_file().sync_all()?;
        file.persist_noclobber(&target)
            .with_context(|| format!("publish {path}"))?;
    }
    ensure!(expected.is_empty(), "archive is missing manifest files");
    ensure!(
        input.read(&mut [0u8; 1])? == 0,
        "trailing bytes after archive"
    );
    // Hashes prove integrity, not permission to disclose the logical rows.
    // Gate reconstructed databases before recheck can open/replay any store.
    for entry in &manifest.files {
        if entry.kind == "sqlite" {
            eligibility::refuse_protected_database(&root.join(&entry.file))?;
        } else {
            eligibility::refuse_disguised_database(&root.join(&entry.file))?;
        }
    }
    private_file(
        &root.join(MARKER),
        b"Offline replica. Content is not certified public or credential-free; never start a daemon on it, point it at a provider or overwrite live state.\n",
    )?;
    private_file(
        &root.join("replica.json"),
        &serde_json::to_vec(
            &json!({"mode":"offline","providers":"none","workspace_id":manifest.workspace_id,
            "export_id":manifest.export_id,"exported_at_ms":manifest.exported_at_ms}),
        )?,
    )?;
    let (replayed, steps) = recheck(
        &manifest.files,
        &manifest.trace_store,
        &manifest.replay,
        root,
    )?;
    Ok(
        json!({"replica_root": root, "marker": MARKER, "workspace_id": manifest.workspace_id,
        "export_id": manifest.export_id, "files": manifest.files.len(),
        "excluded": manifest.excluded.len(), "traces_replayed": replayed,
        "replayed_records": steps, "offline": true, "activated": false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_list_blocks_every_secret_shape_and_sidecar() {
        for denied in [
            "auth.json",
            "mcp-auth.json",
            "agent-token",
            "AUTH.JSON",
            "provider-auth.json",
            ".softmax/state.sqlite3",
            "keys/device.key",
            "device-key",
            "identity",
            "hub/identity.pem",
            "bootstrap-credentials.json",
            "api_token.txt",
            ".env",
            "id_ed25519",
            "traces.sqlite3-wal",
            "traces.sqlite3-shm",
            "gateway.db-journal",
            "nested/deep/secrets.sqlite3",
        ] {
            assert!(deny_reason(Path::new(denied)).is_some(), "{denied}");
        }
        for allowed in [
            "gateway.sqlite3",
            "authority.sqlite3",
            "traces/receipts/aa.trace.json",
            "runtime.wal",
        ] {
            assert!(deny_reason(Path::new(allowed)).is_none(), "{allowed}");
        }
        for (id, _) in DENY_RULES {
            assert!(
                [".softmax", "auth.json", "a.key", "x.db-wal"]
                    .iter()
                    .any(|p| deny_reason(Path::new(p)) == Some(id)),
                "rule {id} is untested"
            );
        }
    }
    #[test]
    fn framing_rejects_oversized_path_and_truncation() {
        let mut out = Vec::new();
        assert!(frame(&mut out, &"a".repeat(70_000), 0, &mut &b""[..]).is_err());
        assert!(frame(&mut out, "x", 5, &mut &b"abc"[..]).is_err());
        assert!(next_frame(&mut &[0u8][..]).is_err());
        assert_eq!(next_frame(&mut &[0u8, 0][..]).unwrap(), None);
    }
}
