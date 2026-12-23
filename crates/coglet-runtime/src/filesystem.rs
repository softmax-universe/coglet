use crate::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// A filesystem seam independent of the eventual coglet-fs storage backend.
/// Snapshots use the ABI's exact path -> lowercase hex representation.
#[derive(Clone, Debug)]
pub struct Snapshot(
    std::sync::Arc<BTreeMap<String, String>>,
    std::sync::OnceLock<String>,
    // Private in-memory historical hash mode; never persisted or caller-set.
    bool,
    pub(crate) std::sync::Arc<crate::boundary::InboxCaches>,
    #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
    std::sync::OnceLock<coglet_fs::Snapshot>,
);

impl Serialize for Snapshot {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Snapshot {}

impl<'de> Deserialize<'de> for Snapshot {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Self::new(BTreeMap::<String, String>::deserialize(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}

pub fn valid_path(path: &str) -> bool {
    coglet_fs::validate_path(path).is_ok()
        || (crate::hash_upgrade::historical() && legacy_path(path))
}

// Historical ABI allowed .git components; retain every original constraint.
fn legacy_path(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some("") && matches!(parts.next(), Some("code" | "data" | "logs")) && {
        let rest: Vec<_> = parts.collect();
        !rest.is_empty()
            && rest.iter().all(|p| {
                !p.is_empty()
                    && *p != "."
                    && *p != ".."
                    && !p
                        .chars()
                        .any(|c| c <= '\u{1f}' || c == '\u{7f}' || c == '\\')
            })
    }
}

pub fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

// Single-pass, strict lowercase hex conversion. No intermediate
// string parsing or redundant validation pass over immutable snapshot content.
pub(crate) fn decode_hex(encoded: &str) -> Result<Vec<u8>> {
    const fn table() -> [u8; 256] {
        let mut table = [255; 256];
        let mut i = 0;
        while i < 10 {
            table[b'0' as usize + i] = i as u8;
            i += 1;
        }
        i = 0;
        while i < 6 {
            table[b'a' as usize + i] = i as u8 + 10;
            i += 1;
        }
        table
    }
    const NIBBLE: [u8; 256] = table();
    let (pairs, remainder) = encoded.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return Err("snapshot requires lowercase even-length hex".into());
    }
    let mut out = Vec::with_capacity(pairs.len());
    for &[hi, lo] in pairs {
        let hi = NIBBLE[hi as usize];
        let lo = NIBBLE[lo as usize];
        if hi == 255 || lo == 255 {
            return Err("snapshot requires lowercase even-length hex".into());
        }
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

pub(crate) use coglet_fs::reserved_collision;

fn valid_hex(text: &str) -> bool {
    const HIGH: u64 = 0x8080_8080_8080_8080;
    const fn all(byte: u8) -> u64 {
        u64::from_ne_bytes([byte; 8])
    }
    // Eight bytes at a time. A snapshot's code is megabytes of hex, checked in
    // every step, also where the target has no vector instructions. With every
    // byte below 0x80, adding `0x80 - n` sets its high bit if it is `n` or more,
    // and never carries into the next byte.
    fn valid(word: u64) -> bool {
        let from = |n: u8| word.wrapping_add(all(0x80 - n));
        let digit = from(b'0') & !from(b'9' + 1);
        let letter = from(b'a') & !from(b'f' + 1);
        word & HIGH == 0 && (digit | letter) & HIGH == HIGH
    }
    let (words, rest) = text.as_bytes().as_chunks::<8>();
    text.len().is_multiple_of(2)
        && words.iter().all(|word| valid(u64::from_ne_bytes(*word)))
        && rest.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Snapshot {
    pub fn new(files: BTreeMap<String, String>) -> Result<Self> {
        for (path, bytes) in &files {
            if !valid_path(path) {
                return Err(format!("invalid path: {path:?}"));
            }
            if reserved_collision(path)
                && !matches!(
                    path.as_str(),
                    "/data/inbox.jsonl"
                        | "/data/runtime/heard.cbor"
                        | "/logs/events.jsonl"
                        | coglet_types::work_clock::PROJECTION_PATH
                )
            {
                return Err("file/directory collision with reserved host file".into());
            }
            if !valid_hex(bytes) {
                return Err("snapshot requires lowercase even-length hex".into());
            }
            // Regular files cannot be ancestors of other files.
            let mut prefix = path.as_str();
            while let Some((parent, _)) = prefix.rsplit_once('/') {
                if files.contains_key(parent) {
                    return Err("file/directory collision".into());
                }
                prefix = parent;
            }
        }
        crate::heard::decode(files.get(crate::heard::PATH).map(String::as_str))?;
        if let Some(encoded) = files.get(coglet_types::work_clock::PROJECTION_PATH)
            && (encoded.len() > coglet_types::work_clock::MAX_PROJECTION_BYTES * 2
                || coglet_types::work_clock::RequestClocks::decode(&decode_hex(encoded)?).is_none())
        {
            return Err("invalid initial Work projection".into());
        }
        Ok(Self(
            std::sync::Arc::new(files),
            std::sync::OnceLock::new(),
            crate::hash_upgrade::historical(),
            Default::default(),
            #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
            std::sync::OnceLock::new(),
        ))
    }

    /// Change one host-owned path without revalidating immutable file contents.
    /// This is validation, not authorization; callers must authorize the mutation.
    pub(crate) fn with_path(&self, path: &str, after: Option<&str>) -> Result<Self> {
        if !valid_path(path) {
            return Err(format!("invalid path: {path:?}"));
        }
        if reserved_collision(path)
            && !matches!(
                path,
                "/data/inbox.jsonl"
                    | "/data/runtime/heard.cbor"
                    | "/logs/events.jsonl"
                    | coglet_types::work_clock::PROJECTION_PATH
            )
        {
            return Err("file/directory collision with reserved host file".into());
        }
        if let Some(bytes) = after {
            if !valid_hex(bytes) {
                return Err("snapshot requires lowercase even-length hex".into());
            }
            let mut prefix = path;
            while let Some((parent, _)) = prefix.rsplit_once('/') {
                if self.0.contains_key(parent) {
                    return Err("file/directory collision".into());
                }
                prefix = parent;
            }
            let prefix = format!("{path}/");
            if self
                .0
                .range(prefix.clone()..)
                .next()
                .is_some_and(|(p, _)| p.starts_with(&prefix))
            {
                return Err("file/directory collision".into());
            }
        }
        if path == crate::heard::PATH {
            crate::heard::decode(after)?;
        }
        if path == coglet_types::work_clock::PROJECTION_PATH
            && let Some(encoded) = after
            && (encoded.len() > coglet_types::work_clock::MAX_PROJECTION_BYTES * 2
                || coglet_types::work_clock::RequestClocks::decode(&decode_hex(encoded)?).is_none())
        {
            return Err("invalid initial Work projection".into());
        }
        let mut next = Self(
            self.0.clone(),
            std::sync::OnceLock::new(),
            self.2,
            self.3.clone(),
            #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
            std::sync::OnceLock::new(),
        );
        let files = std::sync::Arc::make_mut(&mut next.0);
        if let Some(bytes) = after {
            files.insert(path.into(), bytes.into());
        } else {
            files.remove(path);
        }
        if path == "/data/inbox.jsonl" {
            next.3 = Default::default();
        }
        #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
        if let Some(mut decoded) = self.4.get().cloned()
            && decoded
                .host_replace(path, after.map(decode_hex).transpose()?.as_deref())
                .is_ok()
        {
            let _ = next.4.set(decoded);
        }
        Ok(next)
    }

    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn from_fs(decoded: coglet_fs::Snapshot) -> Result<Self> {
        let snapshot = Self::new(decoded.export())?;
        let _ = snapshot.4.set(decoded);
        Ok(snapshot)
    }

    // Incremental projection: reuse encoded bytes only after exact
    // decoded-byte equality, then run the ordinary complete snapshot validator.
    #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
    pub(crate) fn project_fs(&self, decoded: coglet_fs::Snapshot) -> Result<Self> {
        let prior = self.decoded_fs()?;
        let mut files = BTreeMap::new();
        for (path, bytes) in decoded.files() {
            let encoded = if prior.read(path).is_ok_and(|old| old == bytes) {
                self.files()
                    .get(path)
                    .ok_or("missing original projection")?
                    .clone()
            } else {
                hex::encode(bytes)
            };
            files.insert(path.to_owned(), encoded);
        }
        let mut snapshot = Self::new(files)?;
        if prior.read("/data/inbox.jsonl").ok() == decoded.read("/data/inbox.jsonl").ok() {
            snapshot.3 = self.3.clone();
        }
        let _ = snapshot.4.set(decoded);
        Ok(snapshot)
    }

    /// Files and descriptors for one step; nothing changes until `commit_step`.
    #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
    pub(crate) fn begin_step(&self) -> Result<coglet_wasi::Wasi> {
        Ok(coglet_wasi::Wasi::new(self.decoded_fs()?))
    }

    #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
    pub(crate) fn commit_step(&mut self, wasi: coglet_wasi::Wasi) -> Result<()> {
        *self = self.project_fs(wasi.commit())?;
        Ok(())
    }

    /// Show the guest the structured log lines the host has staged this step.
    #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
    pub(crate) fn sync_events_log(&self, wasi: &mut coglet_wasi::Wasi) -> Result<()> {
        match self.files().get(coglet_fs::EVENTS) {
            Some(encoded) => wasi.sync_events_log(&decode_hex(encoded)?),
            None => Ok(()),
        }
    }

    #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
    pub(crate) fn decoded_fs(&self) -> Result<&coglet_fs::Snapshot> {
        if let Some(decoded) = self.4.get() {
            return Ok(decoded);
        }
        let map = self
            .files()
            .iter()
            .map(|(path, encoded)| Ok((path.clone(), decode_hex(encoded)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let decoded = coglet_fs::Snapshot::from_files(map).map_err(|e| e.to_string())?;
        let _ = self.4.set(decoded);
        Ok(self.4.get().expect("immutable decoded cache initialized"))
    }

    pub(crate) fn validate_work_executor(&self, executor: &serde_json::Value) -> Result<()> {
        if let Some(encoded) = self.files().get(coglet_types::work_clock::PROJECTION_PATH) {
            let table = coglet_types::work_clock::RequestClocks::decode(&decode_hex(encoded)?)
                .ok_or("invalid retained Work projection")?;
            if table
                .requests
                .values()
                .any(|row| executor.as_str() != Some(&row.mapping.executor))
            {
                return Err("Work projection executor mismatch".into());
            }
        }
        Ok(())
    }

    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.0
    }
    /// Byte length of an existing file (0 when absent).
    pub(crate) fn file_len(&self, path: &str) -> u64 {
        self.0.get(path).map_or(0, |hex| hex.len() as u64 / 2)
    }
    pub(crate) fn append_host_log(&mut self, line: &[u8]) {
        self.1.take();
        #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
        if let Some(mut decoded) = self.4.take() {
            let mut log = decoded
                .read(coglet_fs::EVENTS)
                .map_or(vec![], <[u8]>::to_vec);
            log.extend_from_slice(line);
            if decoded.host_replace(coglet_fs::EVENTS, Some(&log)).is_ok() {
                let _ = self.4.set(decoded);
            }
        }
        std::sync::Arc::make_mut(&mut self.0)
            .entry("/logs/events.jsonl".into())
            .or_default()
            .push_str(&hex::encode(line));
    }
    pub fn tree_hash(&self) -> Result<String> {
        if let Some(hash) = self.1.get() {
            return Ok(hash.clone());
        }
        let hash = if self.2 {
            digest(&crate::cbor(&serde_json::json!(self.files()))?)
        } else {
            #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
            {
                self.decoded_fs()?.tree_hash()
            }
            #[cfg(not(any(feature = "native-engine", feature = "portable-engine")))]
            coglet_fs::snapshot_tree_hash(&self.0).map_err(|e| e.to_string())?
        };
        // Another reader can only compute the same hash from immutable bytes.
        let _ = self.1.set(hash.clone());
        Ok(hash)
    }

    /// Replace a file from the guest's copy-on-write view. Append-only mounts
    /// require the old bytes as an exact prefix; descriptors cannot bypass this.
    pub fn guest_write(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        if !valid_path(path) {
            return Err("invalid filesystem path".into());
        }
        if path.starts_with("/code/") || reserved_collision(path) {
            return Err("permission_denied: host-owned file".into());
        }
        let encoded = hex::encode(bytes);
        if path.starts_with("/logs/")
            && self
                .0
                .get(path)
                .is_some_and(|old| !encoded.starts_with(old))
        {
            return Err("permission_denied: append-only logs".into());
        }
        let mut next = self.0.as_ref().clone();
        next.insert(path.into(), encoded);
        let cache = self.3.clone();
        *self = Self::new(next)?;
        self.3 = cache;
        Ok(())
    }
}

#[cfg(test)]
#[path = "filesystem_incremental_tests.rs"]
mod incremental_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_clock_runtime_snapshot_reserves_exact_path_and_aliases() {
        use coglet_types::work_clock::PROJECTION_PATH as CLOCK_PATH;
        for present in [false, true] {
            let files = if present {
                BTreeMap::from([(CLOCK_PATH.into(), hex::encode(b"{\"requests\":{}}"))])
            } else {
                BTreeMap::new()
            };
            let mut snapshot = Snapshot::new(files).unwrap();
            let hash = snapshot.tree_hash().unwrap();
            for path in [
                CLOCK_PATH,
                "/data/runtime",
                "/data/runtime/work-clock.json/child",
            ] {
                assert!(snapshot.guest_write(path, b"bad").is_err());
            }
            assert_eq!(snapshot.tree_hash().unwrap(), hash);
        }
        for alias in ["/data/runtime", "/data/runtime/work-clock.json/child"] {
            assert!(Snapshot::new(BTreeMap::from([(alias.into(), String::new())])).is_err());
        }
    }

    #[test]
    fn chunked_hex_validation_matches_scalar_at_every_boundary_and_byte() {
        for len in 0..130 {
            assert_eq!(valid_hex(&"a".repeat(len)), len % 2 == 0);
            for pos in 0..len {
                for byte in 0..=255u8 {
                    let mut bytes = vec![b'a'; len];
                    bytes[pos] = byte;
                    if let Ok(text) = std::str::from_utf8(&bytes) {
                        let expected = len % 2 == 0
                            && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
                        assert_eq!(valid_hex(text), expected, "{len}/{pos}/{byte}");
                    }
                }
            }
        }
        assert!(!valid_hex("é"));
        assert!(!valid_hex("🦀"));
    }

    #[test]
    fn strict_hex_matches_reference_and_rejects_every_non_lowercase_byte() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(decode_hex(&hex::encode(&bytes)).unwrap(), bytes);
        assert_eq!(decode_hex("").unwrap(), Vec::<u8>::new());
        for hi in 0..=255u8 {
            for lo in 0..=255u8 {
                let pair = [hi, lo];
                let Ok(encoded) = std::str::from_utf8(&pair) else {
                    continue;
                };
                let allowed = pair
                    .iter()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b));
                let actual = decode_hex(encoded);
                assert_eq!(actual.is_ok(), allowed);
                if allowed {
                    assert_eq!(actual.unwrap(), hex::decode(encoded).unwrap());
                }
            }
        }
        assert!(decode_hex("a").is_err());
        assert!(decode_hex("é").is_err());
    }

    #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
    #[test]
    fn incremental_fs_projection_matches_full_export_on_changed_code_and_data() {
        let initial = Snapshot::new(BTreeMap::from([
            ("/code/bin/step.wasm".into(), "0061736d".into()),
            ("/data/state".into(), "01".into()),
        ]))
        .unwrap();
        for files in [
            BTreeMap::from([
                ("/code/bin/step.wasm".into(), vec![0, 97, 115, 109]),
                ("/data/state".into(), vec![2]),
                ("/data/new".into(), vec![3]),
            ]),
            BTreeMap::from([("/code/bin/step.wasm".into(), vec![0, 97, 115, 110])]),
            BTreeMap::new(),
        ] {
            let decoded = coglet_fs::Snapshot::from_files(files).unwrap();
            let expected = Snapshot::from_fs(decoded.clone()).unwrap();
            let projected = initial.project_fs(decoded).unwrap();
            assert_eq!(projected, expected);
            assert_eq!(
                projected.tree_hash().unwrap(),
                expected.tree_hash().unwrap()
            );
            assert_eq!(projected.decoded_fs().unwrap().export(), *projected.files());
        }
    }

    #[test]
    fn snapshot_hash_cache_preserves_wire_equality_and_invalidates_mutations() {
        let mut original = Snapshot::new(BTreeMap::from([
            ("/code/bin/step.wasm".into(), "0061736d".into()),
            ("/data/state".into(), "01".into()),
        ]))
        .unwrap();
        let expected = coglet_fs::snapshot_tree_hash(original.files()).unwrap();
        let mut copy = original.clone();
        #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
        assert_eq!(original.decoded_fs().unwrap().export(), *original.files());
        assert_eq!(original.tree_hash().unwrap(), expected);
        assert_eq!(original, copy); // cache state is not semantic equality
        assert!(std::sync::Arc::ptr_eq(&original.0, &copy.0));
        assert_eq!(copy.tree_hash().unwrap(), expected);
        let wire = serde_json::to_value(&copy).unwrap();
        assert_eq!(wire, serde_json::to_value(copy.files()).unwrap());
        assert_eq!(serde_json::from_value::<Snapshot>(wire).unwrap(), original);
        copy.guest_write("/data/state", &[2]).unwrap();
        assert_ne!(copy.tree_hash().unwrap(), expected);
        assert_eq!(original.tree_hash().unwrap(), expected);
        let before_log = copy.tree_hash().unwrap();
        copy.append_host_log(b"event\n");
        assert_ne!(copy.tree_hash().unwrap(), before_log);
        assert_eq!(
            copy.tree_hash().unwrap(),
            coglet_fs::snapshot_tree_hash(copy.files()).unwrap()
        );
        original.append_host_log(b"another\n");
        assert_ne!(original.tree_hash().unwrap(), expected);
        assert_ne!(original, copy);
        #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
        {
            assert_eq!(original.decoded_fs().unwrap().export(), *original.files());
            assert_eq!(copy.decoded_fs().unwrap().export(), *copy.files());
            let roundtrip = Snapshot::from_fs(copy.decoded_fs().unwrap().clone()).unwrap();
            assert_eq!(roundtrip, copy);
        }
    }

    #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
    #[test]
    fn host_changes_carry_decoded_files_that_match_a_fresh_decode() {
        let mut snapshot = Snapshot::new(BTreeMap::from([
            ("/code/bin/step.wasm".into(), "0061736d".into()),
            ("/data/inbox.jsonl".into(), "01".into()),
        ]))
        .unwrap();
        snapshot.tree_hash().unwrap();
        let mut check = |next: Snapshot| {
            let decoded = next.4.get().expect("carried").clone();
            assert_eq!(decoded.export(), *next.files());
            let fresh = Snapshot::new(next.files().clone()).unwrap();
            assert_eq!(next.tree_hash().unwrap(), fresh.tree_hash().unwrap());
            snapshot = next;
            snapshot.clone()
        };
        let next = check(
            snapshot
                .with_path("/data/inbox.jsonl", Some("0102"))
                .unwrap(),
        );
        let next = check(next.with_path("/data/new", Some("")).unwrap());
        let mut next = check(next.with_path("/data/inbox.jsonl", None).unwrap());
        next.append_host_log(b"one\n");
        let mut next = check(next);
        next.append_host_log(b"two\n");
        check(next);
    }
}
