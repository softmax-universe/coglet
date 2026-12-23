//! Retained journal records without a copy of the file tree in each one.
//!
//! A step record carries the coglet's whole file tree twice (`input_files`
//! and `output_files`). Held as plain JSON values, N records hold 2N trees,
//! although consecutive snapshots differ only in the files a step wrote. Here
//! a snapshot is a map of shared file values: an unchanged file is a single
//! allocation however many records name it, and an unchanged tree a single map.
//!
//! This is an in-memory form only. `Snapshots::restore` rebuilds the exact
//! record value, and WAL frames, exported bytes and record hashes are always
//! computed from that value, never from the split form.
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

// Times this thread rebuilt a contiguous slice of whole records.
#[cfg(test)]
thread_local! {
    pub(crate) static REBUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const FIELDS: [&str; 2] = ["input_files", "output_files"];
type Tree = Arc<BTreeMap<String, Arc<Value>>>;

/// The file snapshots taken out of one record; the remainder is its head.
#[derive(Clone, Default)]
pub(crate) struct Snapshots([Option<Tree>; 2]);

impl Snapshots {
    /// Move the snapshot objects out of `record`. A file (or whole tree) equal
    /// to one in this record's own input or in `basis`, the preceding record,
    /// is shared instead of stored again. Only objects are taken, so a record
    /// of any other shape is kept verbatim in its head.
    pub(crate) fn take(record: &mut Value, basis: Option<&Self>) -> Self {
        let mut taken = Self::default();
        let Some(fields) = record.as_object_mut() else {
            return taken;
        };
        for (slot, key) in FIELDS.iter().enumerate() {
            if !fields.get(*key).is_some_and(Value::is_object) {
                continue;
            }
            let Some(Value::Object(files)) = fields.remove(*key) else {
                continue;
            };
            let tree = {
                let own = taken.0.iter().flatten();
                let prior = basis.into_iter().flat_map(|b| b.0.iter().rev().flatten());
                share(files, &own.chain(prior).collect::<Vec<_>>())
            };
            taken.0[slot] = Some(tree);
        }
        taken
    }

    /// The exact record `take` was given, rebuilt from its head.
    pub(crate) fn restore(&self, head: &Value) -> Value {
        let mut record = head.clone();
        if let Some(fields) = record.as_object_mut() {
            for (key, tree) in FIELDS.iter().zip(&self.0) {
                if let Some(tree) = tree {
                    let files: Map<String, Value> = tree
                        .iter()
                        .map(|(path, file)| (path.clone(), Value::clone(file)))
                        .collect();
                    fields.insert((*key).into(), Value::Object(files));
                }
            }
        }
        record
    }

    /// The files of snapshot `field`, as `record[field].as_object()` gave them.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn files(&self, field: &str) -> Option<impl Iterator<Item = (&String, &Value)>> {
        let slot = FIELDS.iter().position(|key| *key == field)?;
        let tree = self.0[slot].as_ref()?;
        Some(tree.iter().map(|(path, file)| (path, file.as_ref())))
    }

    /// One file of snapshot `field`, as `record[field].get(path)` gave it.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn file(&self, field: &str, path: &str) -> Option<&Value> {
        let slot = FIELDS.iter().position(|key| *key == field)?;
        self.0[slot].as_ref()?.get(path).map(Arc::as_ref)
    }

    /// Bytes of file content first retained by this record, and not by `seen`.
    #[cfg(test)]
    pub(crate) fn unshared_bytes(&self, seen: &mut Vec<*const Value>) -> usize {
        let mut bytes = 0;
        for file in self.0.iter().flatten().flat_map(|tree| tree.values()) {
            if !seen.contains(&Arc::as_ptr(file)) {
                seen.push(Arc::as_ptr(file));
                bytes += file.as_str().map_or(0, str::len);
            }
        }
        bytes
    }
}

// Only strings (the hex of a file) are shared: equal strings are the same
// bytes, whereas equal JSON numbers need not be, so nothing else is deduplicated.
fn share(files: Map<String, Value>, known: &[&Tree]) -> Tree {
    let tree: BTreeMap<String, Arc<Value>> = files
        .into_iter()
        .map(|(path, file)| {
            let shared = known
                .iter()
                .filter(|_| file.is_string())
                .find_map(|tree| tree.get(&path).filter(|old| ***old == file))
                .cloned();
            (path, shared.unwrap_or_else(|| Arc::new(file)))
        })
        .collect();
    let same = |old: &&&Tree| {
        old.len() == tree.len()
            && old
                .iter()
                .zip(&tree)
                .all(|((a, x), (b, y))| a == b && Arc::ptr_eq(x, y))
    };
    match known.iter().find(same) {
        Some(old) => Arc::clone(old),
        None => Arc::new(tree),
    }
}

/// The durable store's records. `heads` and single records are served without
/// rebuilding anything else; the contiguous slice of whole records is rebuilt
/// only when asked for, and dropped again by the store's next commit.
#[derive(Default)]
pub(crate) struct Journal {
    heads: Arc<Vec<Value>>,
    snapshots: Arc<Vec<Snapshots>>,
    whole: OnceLock<Vec<Value>>,
}

impl Clone for Journal {
    fn clone(&self) -> Self {
        Self {
            heads: self.heads.clone(),
            snapshots: self.snapshots.clone(),
            whole: OnceLock::new(),
        }
    }
}

impl Journal {
    pub(crate) fn push(&mut self, mut record: Value) {
        let snapshots = Snapshots::take(&mut record, self.snapshots.last());
        Arc::make_mut(&mut self.heads).push(record);
        Arc::make_mut(&mut self.snapshots).push(snapshots);
        self.release();
    }

    pub(crate) fn len(&self) -> usize {
        self.heads.len()
    }

    /// Every record without its `input_files` and `output_files`.
    pub(crate) fn heads(&self) -> &[Value] {
        &self.heads
    }

    pub(crate) fn record(&self, index: usize) -> Option<Value> {
        Some(self.snapshots.get(index)?.restore(self.heads.get(index)?))
    }

    /// Head and shared snapshots of each record from `offset` on.
    pub(crate) fn rows(&self, offset: usize) -> impl Iterator<Item = (Value, Snapshots)> + '_ {
        let heads = self.heads.iter().skip(offset).cloned();
        heads.zip(self.snapshots.iter().skip(offset).cloned())
    }

    pub(crate) fn whole(&self) -> &[Value] {
        self.whole.get_or_init(|| {
            #[cfg(test)]
            REBUILDS.with(|count| count.set(count.get() + 1));
            (0..self.len())
                .map(|index| self.record(index).expect("index is in range"))
                .collect()
        })
    }

    #[cfg(test)]
    pub(crate) fn is_whole(&self) -> bool {
        self.whole.get().is_some()
    }

    pub(crate) fn release(&mut self) {
        self.whole = OnceLock::new();
    }
}

impl super::DurableStore {
    /// Every whole record, as committed. Rebuilt from the shared form on first
    /// use and kept until the next commit: a long-lived process should prefer
    /// `record_heads`, `record` or `records_from` on its step paths.
    pub fn records(&self) -> &[Value] {
        self.journal.whole()
    }
    /// Every record without its `input_files` and `output_files`, at no cost.
    pub(crate) fn record_heads(&self) -> &[Value] {
        self.journal.heads()
    }
    pub(crate) fn record_count(&self) -> usize {
        self.journal.len()
    }
    /// Entry `index` of `records()`, rebuilt alone.
    #[cfg(any(test, feature = "device"))]
    pub(crate) fn record(&self, index: usize) -> Option<Value> {
        self.journal.record(index)
    }
    /// Entries `range` of `records()`, each rebuilt when it is asked for. A record
    /// holds the whole file tree twice, code included, so a long journal must not
    /// be held in this form.
    pub(crate) fn each_record(
        &self,
        range: std::ops::Range<usize>,
    ) -> impl Iterator<Item = Value> + '_ {
        range.map(|index| self.journal.record(index).expect("index is in range"))
    }
    /// Entries `offset..` of `records()`, rebuilt alone and not retained.
    pub(crate) fn records_from(&self, offset: usize) -> Vec<Value> {
        let rows = self.journal.rows(offset);
        rows.map(|(head, snapshots)| snapshots.restore(&head))
            .collect()
    }
    /// The file snapshots of the last record.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn last_snapshots(&self) -> Option<&Snapshots> {
        self.journal.snapshots.last()
    }
    pub(crate) fn record_rows(
        &self,
        offset: usize,
    ) -> impl Iterator<Item = (Value, Snapshots)> + '_ {
        self.journal.rows(offset)
    }
    /// Drop the slice `records()` rebuilt, e.g. after validating a reopened WAL.
    pub(crate) fn release_records(&mut self) {
        self.journal.release();
    }
    #[cfg(test)]
    pub(crate) fn records_rebuilt(&self) -> bool {
        self.journal.is_whole()
    }
    /// File content bytes these records retain beyond those already in `seen`.
    #[cfg(test)]
    pub(crate) fn unshared_bytes(&self, seen: &mut Vec<*const Value>) -> usize {
        let snapshots = self.journal.snapshots.iter();
        snapshots.map(|s| s.unshared_bytes(seen)).sum()
    }
}

#[cfg(test)]
#[path = "journal_records_tests.rs"]
mod tests;
