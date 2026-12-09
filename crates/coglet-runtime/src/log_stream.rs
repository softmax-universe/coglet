//! Per-coglet durable, ordered logical `/logs` append stream (hub protocol
//! `manage.tail_log`, ABI "Logs feed the durable ordered stream").
//!
//! Every committed log-file append is one canonical JSONL entry
//! `{file_offset, hex, path}` (compact, sorted keys, unescaped Unicode, one LF).
//! Entries are recorded by the host in true append-invocation order (never
//! derived from directory enumeration), travel inside the same fsynced WAL
//! frame as the step/boundary record that committed them, and are only ever
//! appended: a restart rebuilds the stream byte for byte from the WAL.
use crate::Result;
use std::collections::{BTreeMap, BTreeSet};

/// Maximum raw bytes represented by one stream entry; larger appends split.
pub const MAX_ENTRY_BYTES: usize = 32768;
/// Durable activation marker (`log_stream_version` WAL field) carried by every
/// frame written since the stream existed. Frames older than the first marked
/// frame are legacy custody (their `/logs` bytes were never ordered); every
/// frame at or after activation must carry the marker and exactly explain its
/// `/logs` change.
pub(crate) const VERSION: &str = "1";
/// Default retained-stream capacity. Appends beyond it are refused BEFORE commit.
pub(crate) const DEFAULT_CAPACITY: u64 = 256 * 1024 * 1024;
/// Largest stream delta one WAL frame may carry. The 64 MiB frame limit also
/// holds the FULL service state (every file as hex, router, fences), so the
/// real per-frame bound is delta text + all-files hex + `FRAME_SLACK`; see
/// `DurableStore::log_headroom_check`. Overflow is refused before the engine
/// result is committed rather than as an ambiguous WAL write failure.
pub(crate) const MAX_FRAME_DELTA: usize = 16 * 1024 * 1024;
/// Reserved room in a frame for non-file service state (router, fences, ...).
pub(crate) const FRAME_SLACK: usize = 4 * 1024 * 1024;

/// One committed-or-pending append to a `/logs/...` file, as invoked by the
/// guest or host. `file_offset` is the file's byte length immediately before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogAppend {
    pub path: String,
    pub file_offset: u64,
    pub bytes: Vec<u8>,
}

/// Parsed identity of one entry (what consistency checks need).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub path: String,
    pub file_offset: u64,
    pub len: u64,
    /// Lowercase hex of the appended bytes (as stored in the entry).
    pub hex: String,
}

/// One WAL frame's worth of stream: canonical JSONL plus its parsed entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Delta {
    pub bytes: Vec<u8>,
    pub entries: Vec<Entry>,
}

impl Delta {
    pub(crate) fn from_appends(appends: &[LogAppend]) -> Result<Self> {
        let (bytes, entries) = encode(appends)?;
        Ok(Self { bytes, entries })
    }
    /// Strictly parse stored canonical JSONL (empty text is the empty delta).
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        Ok(Self {
            entries: parse(bytes)?,
            bytes: bytes.to_vec(),
        })
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

pub(crate) fn valid_log_path(path: &str) -> bool {
    path.starts_with("/logs/") && coglet_fs::validate_path(path).is_ok()
}

/// Canonical JSONL for a sequence of appends, preserving order and splitting
/// every append into entries of at most [`MAX_ENTRY_BYTES`] raw bytes.
pub(crate) fn encode(appends: &[LogAppend]) -> Result<(Vec<u8>, Vec<Entry>)> {
    let mut out = Vec::new();
    let mut entries = Vec::new();
    for append in appends {
        if !valid_log_path(&append.path) {
            return Err(format!("invalid log stream path: {:?}", append.path));
        }
        let mut offset = append.file_offset;
        for chunk in append.bytes.chunks(MAX_ENTRY_BYTES) {
            line(&mut out, &append.path, offset, chunk)?;
            entries.push(Entry {
                path: append.path.clone(),
                file_offset: offset,
                len: chunk.len() as u64,
                hex: hex::encode(chunk),
            });
            offset = offset
                .checked_add(chunk.len() as u64)
                .ok_or("log file offset overflow")?;
        }
    }
    Ok((out, entries))
}

fn line(out: &mut Vec<u8>, path: &str, offset: u64, bytes: &[u8]) -> Result<()> {
    // Keys are emitted in sorted order: file_offset, hex, path.
    out.extend_from_slice(b"{\"file_offset\":");
    out.extend_from_slice(offset.to_string().as_bytes());
    out.extend_from_slice(b",\"hex\":\"");
    out.extend_from_slice(hex::encode(bytes).as_bytes());
    out.extend_from_slice(b"\",\"path\":");
    serde_json::to_writer(&mut *out, path).map_err(|e| e.to_string())?;
    out.extend_from_slice(b"}\n");
    Ok(())
}

/// Strictly parse a stored delta: every line must be exactly the canonical
/// encoding of a valid entry. Returns the entry identities in order.
pub(crate) fn parse(delta: &[u8]) -> Result<Vec<Entry>> {
    if delta.is_empty() || delta.last() != Some(&b'\n') {
        return Err("log stream delta is empty or missing LF".into());
    }
    let mut entries = Vec::new();
    for terminated in delta.split_inclusive(|b| *b == b'\n') {
        let body = &terminated[..terminated.len() - 1];
        let value: serde_json::Value = serde_json::from_slice(body).map_err(|e| e.to_string())?;
        let object = value.as_object().ok_or("log entry is not an object")?;
        let path = object
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or("log entry path")?;
        let file_offset = object
            .get("file_offset")
            .and_then(|v| v.as_u64())
            .ok_or("log entry file_offset")?;
        let hex_text = object
            .get("hex")
            .and_then(|v| v.as_str())
            .ok_or("log entry hex")?;
        let bytes = crate::filesystem::decode_hex(hex_text)?;
        if object.len() != 3 || bytes.is_empty() || bytes.len() > MAX_ENTRY_BYTES {
            return Err("invalid log entry shape or size".into());
        }
        if !valid_log_path(path) {
            return Err("invalid log entry path".into());
        }
        let mut canonical = Vec::new();
        line(&mut canonical, path, file_offset, &bytes)?;
        if canonical != terminated {
            return Err("noncanonical log entry".into());
        }
        entries.push(Entry {
            path: path.to_owned(),
            file_offset,
            len: bytes.len() as u64,
            hex: hex_text.to_owned(),
        });
    }
    Ok(entries)
}

/// Hex content of every `/logs/` file in a serialized service state. `None`
/// when the state has no runtime file map (not a service state).
fn log_files(state: &serde_json::Value) -> Option<BTreeMap<&str, &str>> {
    let files = state.get("runtime")?.get("files")?.as_object()?;
    Some(
        files
            .iter()
            .filter(|(path, _)| path.starts_with("/logs/"))
            .map(|(path, hex)| (path.as_str(), hex.as_str().unwrap_or("")))
            .collect(),
    )
}

/// Prove that `entries` are EXACTLY the byte-level difference between the
/// `/logs` files of the prior committed state and of `new`: per path the new
/// content is the old content (an exact prefix) followed by that path's entry
/// bytes in order, entries start at the file's current length, no file is
/// removed, and nothing grows without an entry. An empty file may be created
/// without an entry (nothing was appended). Applies even to commits with no
/// entries, so a modern frame can never carry unexplained growth or rewrite.
/// `prior == None` is genesis: provisioning bytes are adopted as the legacy
/// prefix and no entry is possible yet.
pub(crate) fn verify_growth(
    prior: Option<&serde_json::Value>,
    new: &serde_json::Value,
    entries: &[Entry],
) -> Result<()> {
    let Some(new_files) = log_files(new) else {
        if entries.is_empty() {
            return Ok(());
        }
        return Err("log stream entries require a service state".into());
    };
    let Some(old_files) = prior.and_then(log_files) else {
        // Genesis (or a non-service predecessor): adopt the prefix as-is.
        if entries.is_empty() {
            return Ok(());
        }
        return Err("log stream entries require a prior service state".into());
    };
    let mut appended: BTreeMap<&str, String> = BTreeMap::new();
    for entry in entries {
        let old_len = old_files
            .get(entry.path.as_str())
            .map_or(0, |hex| hex.len() as u64 / 2);
        let app = appended.entry(entry.path.as_str()).or_default();
        let at = old_len
            .checked_add(app.len() as u64 / 2)
            .ok_or("log offset overflow")?;
        if at != entry.file_offset {
            return Err(format!(
                "log stream offset mismatch for {}: file is {at}, entry says {}",
                entry.path, entry.file_offset
            ));
        }
        app.push_str(&entry.hex);
    }
    if let Some(path) = old_files.keys().find(|p| !new_files.contains_key(*p)) {
        return Err(format!("log stream does not account for removal of {path}"));
    }
    for path in appended.keys() {
        if !new_files.contains_key(path) {
            return Err(format!("log stream entry for absent file {path}"));
        }
    }
    for (path, new_hex) in &new_files {
        let old = old_files.get(path).copied().unwrap_or("");
        let app = appended.get(path).map_or("", String::as_str);
        let exact = new_hex.len() == old.len() + app.len()
            && new_hex.starts_with(old)
            && new_hex.ends_with(app);
        if !exact {
            return Err(format!(
                "log stream does not account for /logs growth or rewrite of {path}"
            ));
        }
    }
    Ok(())
}

/// The retained stream. Owned by the WAL; mutated only after a durable append.
#[derive(Clone)]
pub(crate) struct LogStream {
    bytes: Vec<u8>,
    paths: BTreeSet<String>,
    pub(crate) capacity: u64,
    /// Durable activation: set once a frame carrying the stream version marker
    /// was adopted. From then on EVERY frame must carry it and be verified;
    /// only frames before activation are genuine legacy custody.
    active: bool,
}

impl LogStream {
    pub(crate) fn new() -> Self {
        Self {
            bytes: Vec::new(),
            paths: BTreeSet::new(),
            capacity: DEFAULT_CAPACITY,
            active: false,
        }
    }
    pub(crate) fn active(&self) -> bool {
        self.active
    }
    pub(crate) fn highwater(&self) -> u64 {
        self.bytes.len() as u64
    }
    pub(crate) fn paths(&self) -> &BTreeSet<String> {
        &self.paths
    }
    pub(crate) fn read(&self, from: u64, max: usize) -> Result<&[u8]> {
        if from > self.highwater() {
            return Err("invalid_argument: log offset beyond highwater".into());
        }
        let start = from as usize;
        let end = start.saturating_add(max).min(self.bytes.len());
        Ok(&self.bytes[start..end])
    }
    /// Refuse before commit when the retained stream could not hold `delta`.
    pub(crate) fn check_capacity(&self, delta: usize) -> Result<()> {
        if delta > MAX_FRAME_DELTA
            || (self.bytes.len() as u64)
                .checked_add(delta as u64)
                .is_none_or(|total| total > self.capacity)
        {
            return Err("resource_exhausted: log stream capacity".into());
        }
        Ok(())
    }
    /// Adopt a durably written (or durably read) frame. `modern` frames carry
    /// the version marker and activate the stream for all later frames.
    pub(crate) fn adopt(&mut self, delta: &Delta, modern: bool) {
        self.bytes.extend_from_slice(&delta.bytes);
        for entry in &delta.entries {
            if !self.paths.contains(&entry.path) {
                self.paths.insert(entry.path.clone());
            }
        }
        self.active |= modern;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_sorted_unicode_split_entries_round_trip() {
        let path = "/logs/日本 語/é.log".to_owned();
        let big = vec![b'a'; MAX_ENTRY_BYTES + 5];
        let (bytes, entries) = encode(&[LogAppend {
            path: path.clone(),
            file_offset: 7,
            bytes: big,
        }])
        .unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].file_offset, 7 + MAX_ENTRY_BYTES as u64);
        assert!(bytes.starts_with("{\"file_offset\":7,\"hex\":\"6161".as_bytes()));
        assert!(
            std::str::from_utf8(&bytes)
                .unwrap()
                .contains("\",\"path\":\"/logs/日本 語/é.log\"}\n")
        );
        assert_eq!(parse(&bytes).unwrap(), entries);
        let mut bad = bytes.clone();
        bad.truncate(bad.len() - 1);
        assert!(parse(&bad).is_err());
        assert!(parse(b"{\"hex\":\"00\",\"file_offset\":0,\"path\":\"/logs/x\"}\n").is_err());
        assert!(parse(b"{\"file_offset\":0,\"hex\":\"\",\"path\":\"/logs/x\"}\n").is_err());
        assert!(
            encode(&[LogAppend {
                path: "/logs/a/../b".into(),
                file_offset: 0,
                bytes: vec![1]
            }])
            .is_err()
        );
    }
}
