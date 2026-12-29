use crate::ContractProfileExt;
use crate::phase_evidence::{Phase, mark};
use crate::{Result, cbor, digest, profile_value};
use coglet_types::Value as V;
use serde_json::{Value, json};
use std::borrow::Cow;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Arc;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

const MAX_TRANSACTION: usize = 64 * 1024 * 1024;
mod commit;
mod disposable;
#[cfg(test)]
mod disposable_tests;
mod open;
#[cfg(test)]
#[path = "phase_wal_tests.rs"]
mod phase_tests;
#[path = "journal_records.rs"]
pub(crate) mod records;
#[path = "journal_snapshot.rs"]
mod snapshot;
#[cfg(test)]
#[path = "journal_staged_tests.rs"]
mod staged_tests;
#[path = "journal_delta.rs"]
pub(crate) mod state_delta;
use state_delta::Basis;

/// Internal WAL, NOT the exported ABI journal. Defaults are file-backed;
/// `disposable` / `adopt_disposable` explicitly select volatile host custody
/// (see `docs/disposable-working-store.md`). One fsynced file frame atomically
/// holds all runtime host state and an optional ABI record. The ABI stream is
/// exported separately. Large unchanged state uses checksum-covered deltas (see
/// `durable-state-deltas.md`); the bootstrap trust basis stays full-state.
/// An exclusive file lock prevents concurrent writers.
/// The supervisor must provide a private persistent parent directory.
///
/// Two frame kinds exist. The 0.1 frame (`state`, `journal`, `previous`,
/// `hash`) is unchanged and its record is JSON. A 0.2 database frame adds a
/// field `db_record`: the lowercase hex of the EXACT deterministic-CBOR
/// `db-step-record` bytes (the profile forbids CBOR byte strings, hex is the
/// repository's byte convention). Those bytes are authoritative and are never
/// re-encoded, so the ABI hash chain and the export are byte-exact whatever a
/// JSON view would do. On disk the frame's `journal` field is null; the derived
/// JSON projection (`database_projection`, lossless for every profile value
/// incl. uint64) exists only in memory. It is recomputed from the raw bytes on
/// every open, is used by the shared chain/segment/host-state checks, and must
/// never be exported or re-hashed.
/// Committed collaborator publications also carry `db_artifacts_hash`, the
/// SHA-256 receipt of exact prepared artifact bytes (not the derived state).
/// It participates in the WAL checksum/chain, never the ABI record or export.
/// Older frames and direct/aborted database writes may omit this receipt.
pub struct DurableStore {
    phase: Option<crate::phase_evidence::Sink>,
    #[cfg(test)]
    pub(crate) before_commit: Option<Box<dyn FnMut() + Send>>,
    #[cfg(test)]
    pub(crate) before_repair: Option<Box<dyn FnMut() + Send>>,
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) during_encode: Option<Box<dyn Fn() + Send>>,
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) during_sync: Option<Box<dyn Fn() + Send>>,
    file: Option<LockedFile>,
    // Only explicitly selected hosted stores have memory frame custody.
    disposable: Option<Vec<Arc<[u8]>>>,
    state: Option<Arc<Value>>,
    // Admission retains the original file description and does not repair until
    // the service has validated its trusted configuration against the prefix.
    initial_state: Option<Value>,
    pending_repair: Option<u64>,
    journal: records::Journal,
    raw: records::rows::Exact,
    db_artifacts_hashes: Arc<Vec<Option<String>>>,
    previous: Value,
    poisoned: bool,
    /// Frames store states and records of at least this size as deltas.
    pub(crate) min_delta: usize,
    /// Whether such deltas may be v3, which older runtimes cannot read.
    pub(crate) chain: bool,
    logs: Arc<crate::log_stream::LogStream>,
    /// Derived from the SAME WAL frame as each append. `(end, record index)`;
    /// never reconstructed from current files or sorted journal snapshots.
    #[cfg(feature = "private-ownership-foundation")]
    private_log_records: Arc<Vec<(u64, usize)>>,
}

#[cfg(any(unix, feature = "native-engine"))]
pub(crate) struct PreparedRelease {
    raw: Vec<u8>,
    hash: String,
    state: Value,
    previous: Value,
}

/// The exclusively locked WAL file. The lock is released explicitly on drop
/// instead of relying on `close`: it belongs to the open file description,
/// which a concurrently spawned child process shares until its `exec` closes
/// the inherited descriptor. Closing alone would leave the WAL "already owned"
/// for that window, so the next open in this process could be refused. Every
/// path that drops the file, including a failed recovery in `open`, unlocks.
struct LockedFile(File);

impl Drop for LockedFile {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl std::ops::Deref for LockedFile {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}

impl std::ops::DerefMut for LockedFile {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.0
    }
}

impl DurableStore {
    /// Transfer the sole writer, retaining immutable committed observations in
    /// the coordinator. No descriptor is reopened, duplicated or unlocked.
    #[cfg(feature = "native-engine")]
    pub(crate) fn detach_writer(&mut self) -> Result<Self> {
        if !self.is_healthy() || self.pending_repair.is_some() {
            return Err("WAL requires recovery".into());
        }
        self.require_writer()?;
        let file = self.file.take();
        let disposable = self.disposable.take();
        Ok(Self {
            file,
            disposable,
            phase: self.phase.clone(),
            state: self.state.clone(),
            initial_state: None,
            pending_repair: None,
            journal: self.journal.clone(),
            raw: self.raw.clone(),
            db_artifacts_hashes: self.db_artifacts_hashes.clone(),
            previous: self.previous.clone(),
            poisoned: false,
            min_delta: self.min_delta,
            chain: self.chain,
            logs: self.logs.clone(),
            #[cfg(feature = "private-ownership-foundation")]
            private_log_records: self.private_log_records.clone(),
            #[cfg(test)]
            before_commit: self.before_commit.take(),
            #[cfg(test)]
            before_repair: None,
            #[cfg(test)]
            during_encode: self.during_encode.take(),
            #[cfg(test)]
            during_sync: self.during_sync.take(),
        })
    }

    pub(crate) fn commit_in_progress(&self) -> bool {
        self.file.is_none() && self.disposable.is_none()
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn poison(&mut self) {
        self.poisoned = true;
    }

    fn require_writer(&self) -> Result<()> {
        if self.commit_in_progress() {
            return Err("WAL commit in progress".into());
        }
        Ok(())
    }

    pub(crate) fn phase_sink(&self) -> Option<crate::phase_evidence::Sink> {
        self.phase.clone()
    }
    pub(crate) fn enable_phase_sink(&mut self) {
        self.phase
            .get_or_insert_with(crate::phase_evidence::Recorder::new);
    }
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_mode(path, false, false, true, false)
    }
    /// Existing-only, read-only historical inspection. Refuses empty or torn WALs
    /// instead of repairing/truncating them. Parent namespace must be protected.
    pub fn open_completed(path: &Path) -> Result<Self> {
        Self::open_mode(path, true, false, false, false)
    }
    /// Nonmutating admission under the original WAL lock. Only a newly created
    /// file may bootstrap; an interrupted empty/first-frame WAL is not adopted.
    pub(crate) fn open_pending(path: &Path, create: bool) -> Result<Self> {
        Self::open_mode(path, false, true, create, false)
    }

    /// Existing, complete, writable original custody. Unlike normal startup,
    /// administrative Work retirement never truncates even an incomplete tail.
    #[cfg(feature = "device")]
    pub(crate) fn open_work_retirement(path: &Path) -> Result<Self> {
        let mut store = Self::open_pending(path, false)?;
        if store.state.is_none()
            || store.pending_repair
                != Some(
                    store
                        .file
                        .as_ref()
                        .ok_or("WAL commit in progress")?
                        .metadata()
                        .map_err(|e| e.to_string())?
                        .len(),
                )
        {
            return Err("incomplete original Work WAL".into());
        }
        store.pending_repair = None;
        Ok(store)
    }

    /// Compatibility for the ordinary unmanaged/unpinned constructor, whose
    /// callers may reserve an empty file with create_new under their own
    /// application custody. Never used for managed install or expected pins.
    pub(crate) fn open_unpinned_pending(path: &Path) -> Result<Self> {
        Self::open_mode(path, false, true, true, true)
    }

    pub(crate) fn initial_state(&self) -> Option<&Value> {
        self.initial_state.as_ref()
    }

    pub(crate) fn finish_recovery(&mut self) -> Result<()> {
        if let Some(complete) = self.pending_repair {
            #[cfg(test)]
            if let Some(hook) = &mut self.before_repair {
                hook();
            }
            let file = self.file.as_mut().ok_or("WAL commit in progress")?;
            file.set_len(complete)
                .and_then(|_| file.sync_all())
                .map_err(|e| e.to_string())?;
            file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
            self.pending_repair = None;
        }
        // The bootstrap trust basis is only needed during admission, including
        // fileless adoption. Do not retain another full Wasm/file encoding.
        self.initial_state = None;
        Ok(())
    }

    /// Dispatch is allowed only after this returns Ok. Any ambiguous I/O failure
    /// poisons this handle; reopen and recover identity rather than re-executing.
    pub fn commit(&mut self, state: &Value, record: Option<&Value>) -> Result<()> {
        // No stream entries: the state must carry no /logs change. Steps that
        // append logs use `commit_with_logs` with explicit custody.
        self.commit_with_logs(state, record, &crate::log_stream::Delta::default())
    }

    /// Encode a metadata-only release before the coordinator checks authority.
    /// The exclusive writer must append immediately or discard the candidate.
    #[cfg(any(unix, feature = "native-engine"))]
    pub(crate) fn prepare_release(&mut self, state: Value) -> Result<PreparedRelease> {
        self.require_writer()?;
        #[cfg(test)]
        if let Some(hook) = &mut self.before_commit {
            hook();
        }
        let (raw, hash) = self.encode_commit(&state, None, &Default::default())?;
        if raw.len() > MAX_TRANSACTION {
            return Err("resource_exhausted: transaction too large".into());
        }
        Ok(PreparedRelease {
            raw,
            hash,
            state,
            previous: self.previous.clone(),
        })
    }

    #[cfg(any(unix, feature = "native-engine"))]
    pub(crate) fn append_release(&mut self, prepared: PreparedRelease) -> Result<()> {
        if self.previous != prepared.previous {
            return Err("stale prepared WAL release".into());
        }
        self.append(&prepared.raw, prepared.hash, Cow::Owned(prepared.state))?;
        Arc::make_mut(&mut self.logs).adopt(&Default::default(), true);
        Ok(())
    }

    fn encode_commit(
        &self,
        state: &Value,
        record: Option<&Value>,
        delta: &crate::log_stream::Delta,
    ) -> Result<(Vec<u8>, String)> {
        mark(&self.phase, Phase::EncodeEnter);
        self.prepare_logs(state, delta)?;
        let encoded = (|| -> Result<_> {
            // Every frame carries the activation marker; a non-empty delta
            // rides in the same atomic frame, all covered by the checksum.
            let (state_key, encoded_state) =
                state_delta::encode(self.state.as_deref(), state, self.min_delta, self.chain)?;
            let mut map = vec![
                (V::Text(state_key.into()), encoded_state),
                (V::Text("journal".into()), V::Null),
                (
                    V::Text("previous".into()),
                    profile_value(&self.previous, 0)?,
                ),
            ];
            if let Some(record) = record {
                // Keep the historical layout for small records (including
                // lightweight native trap diagnostics); factor large snapshots.
                let size = crate::cbor_size(record)?;
                let factored = (size >= self.min_delta)
                    .then(|| snapshot::record_delta(state, record, self.chain));
                match factored {
                    Some(Ok((key, delta))) => map.push((V::Text(key.into()), delta)),
                    // The delta's wrappers can exceed the profile depth where
                    // the record itself does not.
                    None | Some(Err(_)) if size <= MAX_TRANSACTION => {
                        map[1].1 = profile_value(record, 0)?;
                    }
                    None | Some(Err(_)) => {
                        return Err("resource_exhausted: materialized WAL record too large".into());
                    }
                }
            }
            Self::push_log_fields(&mut map, delta)?;
            // Hash the frame without copying the state it carries.
            let body = V::Map(map);
            let hash = digest(&coglet_types::encode_profile(&body)?);
            let V::Map(mut map) = body else {
                return Err("WAL frame is not a map".into());
            };
            #[cfg(all(test, feature = "native-engine"))]
            if let Some(hook) = &self.during_encode {
                hook();
            }
            map.push((V::Text("hash".into()), V::Text(hash.clone())));
            Ok((coglet_types::encode_profile(&V::Map(map))?, hash))
        })();
        crate::phase_evidence::returned(&self.phase, Phase::EncodeReturn, encoded)
    }

    fn push_log_fields(map: &mut Vec<(V, V)>, delta: &crate::log_stream::Delta) -> Result<()> {
        map.push((
            V::Text("log_stream_version".into()),
            V::Text(crate::log_stream::VERSION.into()),
        ));
        if !delta.is_empty() {
            map.push((
                V::Text("log_stream".into()),
                V::Text(String::from_utf8(delta.bytes.clone()).map_err(|e| e.to_string())?),
            ));
        }
        Ok(())
    }

    /// Atomically persist host state with one exact ABI 0.2 `db-step-record`.
    /// The bytes must be canonical, schema-valid and carry a correct hash; they
    /// are stored verbatim (see the type documentation).
    pub fn commit_database(&mut self, state: &Value, record: &[u8]) -> Result<()> {
        self.commit_database_receipt(state, record, None, &crate::log_stream::Delta::default())
    }

    /// Publish a committed decision with an atomic receipt of its exact artifacts.
    /// `delta` is the ordered log stream serialized inside those artifacts.
    #[cfg(feature = "native-engine")]
    pub(crate) fn commit_database_artifacts(
        &mut self,
        state: &Value,
        record: &[u8],
        artifacts: &[u8],
        delta: &crate::log_stream::Delta,
    ) -> Result<()> {
        self.commit_database_receipt(state, record, Some(digest(artifacts)), delta)
    }

    fn commit_database_receipt(
        &mut self,
        state: &Value,
        record: &[u8],
        artifacts_hash: Option<String>,
        delta: &crate::log_stream::Delta,
    ) -> Result<()> {
        self.require_writer()?;
        let projection =
            database_projection_with_profile(record, crate::ContractProfile::from_setup(state)?)?;
        if artifacts_hash.is_some() && projection["status"] != "committed" {
            return Err("artifacts receipt requires committed record".into());
        }
        self.prepare_logs(state, delta)?;
        let (state_key, encoded_state) =
            state_delta::encode(self.state.as_deref(), state, self.min_delta, self.chain)?;
        let mut map = vec![
            (V::Text(state_key.into()), encoded_state),
            (V::Text("journal".into()), V::Null),
            (
                V::Text("previous".into()),
                profile_value(&self.previous, 0)?,
            ),
            (V::Text("db_record".into()), V::Text(hex::encode(record))),
        ];
        if let Some(hash) = &artifacts_hash {
            map.push((V::Text("db_artifacts_hash".into()), V::Text(hash.clone())));
        }
        Self::push_log_fields(&mut map, delta)?;
        let hash = digest(&coglet_types::encode_profile(&V::Map(map.clone()))?);
        map.push((V::Text("hash".into()), V::Text(hash.clone())));
        let raw = coglet_types::encode_profile(&V::Map(map))?;
        self.append(&raw, hash, Cow::Borrowed(state))?;
        Arc::make_mut(&mut self.logs).adopt(delta, true);
        #[cfg(feature = "private-ownership-foundation")]
        if !delta.is_empty() {
            Arc::make_mut(&mut self.private_log_records)
                .push((self.logs.highwater(), self.journal.len()));
        }
        self.journal.push(projection);
        self.raw.push(Some(record));
        Arc::make_mut(&mut self.db_artifacts_hashes).push(artifacts_hash);
        Ok(())
    }

    /// Prove, BEFORE any write, that `delta` fits and is exactly the `/logs`
    /// change (old prefix + appended bytes) from the committed state to `state`.
    fn prepare_logs(&self, state: &Value, delta: &crate::log_stream::Delta) -> Result<()> {
        self.logs.check_capacity(delta.bytes.len())?;
        crate::log_stream::verify_growth(self.state.as_deref(), state, &delta.entries)
    }

    pub(crate) fn log_headroom_check(
        &self,
        appends: &[crate::log_stream::LogAppend],
        state_files_hex_bytes: usize,
    ) -> Result<()> {
        let (delta, _) = crate::log_stream::encode(appends)?;
        self.logs.check_capacity(delta.len())?;
        // The WAL frame embeds the FULL file state (hex) next to the delta text
        // and must fit one transaction; refuse before the engine result commits.
        if !delta.is_empty()
            && delta
                .len()
                .saturating_add(state_files_hex_bytes)
                .saturating_add(crate::log_stream::FRAME_SLACK)
                > MAX_TRANSACTION
        {
            return Err("resource_exhausted: WAL frame capacity".into());
        }
        Ok(())
    }
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_log_records(&self) -> &[(u64, usize)] {
        &self.private_log_records
    }
    pub(crate) fn log_highwater(&self) -> u64 {
        self.logs.highwater()
    }
    pub(crate) fn log_paths(&self) -> &std::collections::BTreeSet<String> {
        self.logs.paths()
    }
    pub(crate) fn log_read(&self, from: u64, max: usize) -> Result<&[u8]> {
        self.logs.read(from, max)
    }
    #[cfg(test)]
    pub(crate) fn set_log_capacity(&mut self, capacity: u64) {
        Arc::make_mut(&mut self.logs).capacity = capacity;
    }

    fn append(&mut self, raw: &[u8], hash: String, state: Cow<'_, Value>) -> Result<()> {
        self.require_writer()?;
        if self.pending_repair.is_some() {
            return Err("WAL admission has not completed".into());
        }
        if self.poisoned {
            return Err("WAL requires recovery".into());
        }
        if raw.len() > MAX_TRANSACTION {
            return Err("resource_exhausted: transaction too large".into());
        }
        self.poisoned = true;
        if let Some(frames) = &mut self.disposable {
            // No filesystem or spill backend exists in this mode. Preserve the
            // exact encoded frame once; export never re-encodes committed state.
            let mut frame = Vec::with_capacity(4 + raw.len());
            frame.extend_from_slice(&(raw.len() as u32).to_be_bytes());
            frame.extend_from_slice(raw);
            frames.push(frame.into());
        } else {
            mark(&self.phase, Phase::WalWriteEnter);
            let file = self.file.as_mut().ok_or("WAL commit in progress")?;
            file.write_all(&(raw.len() as u32).to_be_bytes())
                .and_then(|_| file.write_all(raw))
                .and_then(|_| {
                    mark(&self.phase, Phase::WalWriteDone);
                    mark(&self.phase, Phase::WalSyncEnter);
                    #[cfg(all(test, feature = "native-engine"))]
                    if let Some(hook) = &self.during_sync {
                        hook();
                    }
                    file.sync_all()
                })
                .map_err(|e| e.to_string())?;
            mark(&self.phase, Phase::WalSyncDone);
        }
        mark(&self.phase, Phase::CacheEnter);
        self.state = Some(Arc::new(state.into_owned()));
        mark(&self.phase, Phase::CacheReturn);
        self.previous = Value::String(hash);
        self.journal.release(); // whole records rebuilt for a reader end here
        self.poisoned = false;
        Ok(())
    }

    pub fn state(&self) -> Option<&Value> {
        self.state.as_deref()
    }

    /// Retain the exact durable prefix cheaply across a fallible publication.
    pub(crate) fn saved_state(&self) -> Option<Arc<Value>> {
        self.state.clone()
    }
    pub(crate) fn is_healthy(&self) -> bool {
        !self.poisoned
    }
    /// Exact ABI 0.2 bytes for entry `index` of `records()`, if it is one.
    /// Borrowed for the newest entry, read back from the scratch file otherwise.
    pub fn database_record_bytes(&self, index: usize) -> Option<Cow<'_, [u8]>> {
        self.raw.get(index)
    }

    /// Exact committed-publication artifact digest, absent on legacy/abort entries.
    pub fn database_artifacts_hash(&self, index: usize) -> Option<&str> {
        self.db_artifacts_hashes
            .get(index)
            .and_then(|hash| hash.as_deref())
    }

    /// Standard u32be + deterministic CBOR ABI journal framing.
    pub fn export_journal(&self, mut output: impl Write) -> Result<()> {
        for index in 0..self.raw.len() {
            let raw = match self.raw.get(index) {
                Some(exact) => exact,
                None => cbor(&self.journal.record(index).ok_or("missing journal record")?)?.into(),
            };
            let n = u32::try_from(raw.len()).map_err(|_| "journal frame too large")?;
            output
                .write_all(&n.to_be_bytes())
                .and_then(|_| output.write_all(&raw))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn validate_record(record: &Value, profile: crate::ContractProfile) -> Result<()> {
    crate::guest_read::record(
        profile,
        if record.get("step").is_some() {
            "step-record"
        } else if crate::hash_upgrade::database_version(&record["version"]) {
            "database::db-boundary-record"
        } else {
            "boundary-record"
        },
        record,
    )?;
    let mut unhashed = record.clone();
    let claimed = unhashed
        .as_object_mut()
        .ok_or("invalid record")?
        .remove("record_hash")
        .ok_or("missing record hash")?;
    if claimed != Value::String(digest(&cbor(&unhashed)?)) {
        return Err("record hash mismatch".into());
    }
    Ok(())
}

/// Strictly validate exact ABI 0.2 record bytes (profile, closed schema,
/// canonical encoding, correct hash) and derive their JSON projection.
pub(crate) fn database_projection_with_profile(
    raw: &[u8],
    profile: crate::ContractProfile,
) -> Result<Value> {
    let record = if profile == crate::ContractProfile::Surface01 {
        // ADR-0035: only the private historical reader may decode the frozen
        // 0.x pins; public admission requires the current hash identity.
        let parsed = coglet_types::decode_profile(raw)?;
        let version = project(&parsed, 0)?["version"].clone();
        if crate::hash_upgrade::historical() && crate::hash_upgrade::legacy_version(&version) {
            crate::profile_codec::decode("database::db-step-record", raw)?
        } else {
            crate::hash_upgrade::decode_current("database::db-step-record", raw)?
        }
    } else {
        crate::profile_codec::decode(profile.rule("database::db-step-record"), raw)?
    };
    let V::Map(entries) = &record else {
        return Err("database record is not a map".into());
    };
    let claimed = entries
        .iter()
        .find_map(|(k, v)| matches!(k, V::Text(t) if t == "record_hash").then_some(v))
        .ok_or("missing record hash")?;
    let unhashed: Vec<_> = entries
        .iter()
        .filter(|(k, _)| !matches!(k, V::Text(t) if t == "record_hash"))
        .cloned()
        .collect();
    if claimed != &V::Text(digest(&coglet_types::encode_profile(&V::Map(unhashed))?)) {
        return Err("record hash mismatch".into());
    }
    project(&record, 0)
}

/// Derived JSON view of a profile value (no byte strings exist in the profile).
pub(crate) fn project(value: &V, depth: usize) -> Result<Value> {
    if depth > coglet_types::MAX_DEPTH {
        return Err("profile nesting too deep".into());
    }
    Ok(match value {
        V::Null => Value::Null,
        V::Bool(b) => json!(b),
        V::Text(t) => json!(t),

        V::Integer(i) => {
            let i = i128::from(*i);
            if let Ok(n) = u64::try_from(i) {
                json!(n)
            } else {
                json!(i64::try_from(i).map_err(|_| "integer outside profile range")?)
            }
        }
        V::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| project(v, depth + 1))
                .collect::<Result<_>>()?,
        ),
        V::Map(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| match k {
                    V::Text(k) => Ok((k.clone(), project(v, depth + 1)?)),
                    _ => Err("non-text map key".to_string()),
                })
                .collect::<Result<_>>()?,
        ),
        _ => return Err("non-profile value".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A duplicated descriptor shares the open file description, exactly as
    /// the copy inherited by a child process does between `fork` and `exec`.
    /// Releasing the lock by `close` alone would keep the WAL owned for as
    /// long as that copy lives.
    #[test]
    fn dropping_the_store_releases_the_lock_while_a_shared_descriptor_lives() {
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("state.wal");
        let owner = DurableStore::open(&wal).unwrap();
        let inherited = owner.file.as_ref().unwrap().try_clone().unwrap();
        let refused = DurableStore::open(&wal).err().expect("one owner");
        assert!(refused.starts_with("WAL already owned:"), "{refused}");
        drop(owner);
        let reopened = DurableStore::open(&wal);
        assert!(reopened.is_ok(), "{:?}", reopened.err());
        drop(inherited);
    }
}
