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
/// Default retained-stream capacity. Appends beyond it are refused BEFORE commit.
pub(crate) const DEFAULT_CAPACITY: u64 = 256 * 1024 * 1024;
/// Largest stream delta one WAL frame may carry (the frame limit is 64 MiB and
/// also holds the full state), so overflow is refused before the engine result
/// is committed rather than as an ambiguous WAL write failure.
pub(crate) const MAX_FRAME_DELTA: usize = 16 * 1024 * 1024;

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
        });
    }
    Ok(entries)
}

/// Current byte length of every `/logs/` file in a serialized service state.
/// `None` when the state has no runtime file map (not a service state).
pub(crate) fn lengths(state: &serde_json::Value) -> Option<BTreeMap<String, u64>> {
    let files = state.get("runtime")?.get("files")?.as_object()?;
    Some(
        files
            .iter()
            .filter(|(path, _)| path.starts_with("/logs/"))
            .map(|(path, hex)| (path.clone(), hex.as_str().map_or(0, |h| h.len() as u64 / 2)))
            .collect(),
    )
}

/// The retained stream. Owned by the WAL; mutated only after a durable append.
pub(crate) struct LogStream {
    bytes: Vec<u8>,
    paths: BTreeSet<String>,
    lengths: BTreeMap<String, u64>,
    pub(crate) capacity: u64,
    staged: Option<(String, Vec<LogAppend>)>,
}

impl LogStream {
    pub(crate) fn new() -> Self {
        Self {
            bytes: Vec::new(),
            paths: BTreeSet::new(),
            lengths: BTreeMap::new(),
            capacity: DEFAULT_CAPACITY,
            staged: None,
        }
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
    pub(crate) fn stage(&mut self, record_hash: String, appends: Vec<LogAppend>) {
        self.staged = Some((record_hash, appends));
    }
    /// A staged delta is valid only for the very next record commit.
    pub(crate) fn take_staged(&mut self, record_hash: Option<&str>) -> Vec<LogAppend> {
        match (self.staged.take(), record_hash) {
            (Some((staged, appends)), Some(hash)) if staged == hash => appends,
            _ => Vec::new(),
        }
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
    /// Verify that `entries` exactly explain `/logs` growth between the prior
    /// committed state and `state`; return the adopted lengths. `strict`
    /// commits require this even for no entries; open() applies it only to
    /// frames that carry a delta so legacy frames retain their custody.
    pub(crate) fn verify(
        &self,
        first_state: bool,
        state: &serde_json::Value,
        entries: &[Entry],
        strict: bool,
    ) -> Result<Option<BTreeMap<String, u64>>> {
        let Some(new) = lengths(state) else {
            if entries.is_empty() {
                return Ok(None);
            }
            return Err("log stream entries require a service state".into());
        };
        if first_state && entries.is_empty() || !strict && entries.is_empty() {
            return Ok(Some(new));
        }
        let mut current = self.lengths.clone();
        for entry in entries {
            let at = current.entry(entry.path.clone()).or_insert(0);
            if *at != entry.file_offset {
                return Err(format!(
                    "log stream offset mismatch for {}: file is {at}, entry says {}",
                    entry.path, entry.file_offset
                ));
            }
            *at = at.checked_add(entry.len).ok_or("log offset overflow")?;
        }
        if current != new {
            return Err("log stream does not account for /logs growth".into());
        }
        Ok(Some(new))
    }
    pub(crate) fn adopt(
        &mut self,
        delta: &[u8],
        entries: &[Entry],
        lengths: Option<BTreeMap<String, u64>>,
    ) {
        self.bytes.extend_from_slice(delta);
        for entry in entries {
            if !self.paths.contains(&entry.path) {
                self.paths.insert(entry.path.clone());
            }
        }
        if let Some(lengths) = lengths {
            self.lengths = lengths;
        }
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
