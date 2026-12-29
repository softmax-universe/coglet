//! Retained journal records without a copy of the file tree in each one.
//!
//! A step record carries the coglet's whole file tree twice (`input_files`
//! and `output_files`). Held as plain JSON values, N records hold 2N trees,
//! although consecutive snapshots differ only in the files a step wrote. Here
//! a snapshot is a map of shared file values: an unchanged file is a single
//! allocation however many records name it, and an unchanged tree a single map.
//!
//! This is an in-process form only (see `journal_rows.rs` for where it is
//! held). `Snapshots::restore` rebuilds the exact record value, and WAL frames,
//! exported bytes and record hashes are always computed from that value, never
//! from the split form.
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
#[path = "journal_rows.rs"]
pub(crate) mod rows;
use rows::{Rows, Spill};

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

/// The head fields that say where a record came from.
const ORIGIN: [&str; 4] = ["trace_id", "coglet", "code_hash", "manifest_hash"];

/// What step paths ask of every record, so they never read one back for it.
#[derive(Clone, Copy)]
struct Meta {
    step: Option<u64>,
    aborted: bool,
    /// Whether it has actions to look through.
    acted: bool,
    /// A committed step of a database coglet.
    #[cfg(feature = "native-engine")]
    db_committed: bool,
}

/// The durable store's records. Single records are served without rebuilding
/// anything else; the contiguous slices of heads and of whole records are
/// built only when asked for, and dropped again by the store's next commit.
#[derive(Default)]
pub(crate) struct Journal {
    rows: Rows,
    meta: Arc<Vec<Meta>>,
    /// The distinct identities of all records: one per trace and code.
    origins: Arc<Vec<Value>>,
    /// Records only append, so this never turns false again.
    #[cfg(feature = "private-ownership-foundation")]
    private: bool,
    heads: OnceLock<Vec<Value>>,
    whole: OnceLock<Vec<Value>>,
}

impl Clone for Journal {
    fn clone(&self) -> Self {
        Self {
            rows: self.rows.clone(),
            meta: self.meta.clone(),
            origins: self.origins.clone(),
            #[cfg(feature = "private-ownership-foundation")]
            private: self.private,
            heads: OnceLock::new(),
            whole: OnceLock::new(),
        }
    }
}

impl Journal {
    /// A journal whose older records spill beside the WAL at `path`.
    pub(crate) fn beside(path: &std::path::Path) -> Self {
        Self {
            rows: Rows::beside(path),
            ..Self::default()
        }
    }

    pub(crate) fn push(&mut self, record: Value) {
        Arc::make_mut(&mut self.meta).push(Meta {
            step: record.get("step").and_then(Value::as_u64),
            aborted: record["status"] == "aborted",
            acted: record["actions"].as_array().is_some_and(|a| !a.is_empty()),
            #[cfg(feature = "native-engine")]
            db_committed: record["status"] == "committed" && record.get("db_after").is_some(),
        });
        let identity = ORIGIN
            .iter()
            .filter_map(|key| Some(((*key).to_owned(), record.get(*key)?.clone())));
        let identity = Value::Object(identity.collect());
        if !self.origins.contains(&identity) {
            Arc::make_mut(&mut self.origins).push(identity);
        }
        #[cfg(feature = "private-ownership-foundation")]
        {
            self.private |= crate::RuntimeService::record_has_private_content(&record);
        }
        self.rows.push(record);
        self.release();
    }

    #[cfg(test)]
    pub(crate) fn has_spill(&self) -> bool {
        self.rows.spill().is_some()
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// Empty exact-byte entries that spill where these records do.
    pub(crate) fn exact(&self) -> rows::Exact {
        rows::Exact::new(self.rows.spill())
    }

    /// Every record without its `input_files` and `output_files`.
    pub(crate) fn heads(&self) -> &[Value] {
        self.heads.get_or_init(|| self.rows.heads().collect())
    }

    pub(crate) fn record(&self, index: usize) -> Option<Value> {
        self.rows.record(index)
    }

    pub(crate) fn whole(&self) -> &[Value] {
        self.whole.get_or_init(|| {
            #[cfg(test)]
            REBUILDS.with(|count| count.set(count.get() + 1));
            self.rows.records(0..self.len()).collect()
        })
    }

    #[cfg(test)]
    pub(crate) fn is_whole(&self) -> bool {
        self.whole.get().is_some()
    }

    pub(crate) fn release(&mut self) {
        self.heads = OnceLock::new();
        self.whole = OnceLock::new();
    }
}

impl super::DurableStore {
    /// Every whole record, as committed. Rebuilt from the shared form on first
    /// use and kept until the next commit: a long-lived process should prefer
    /// `last_head`, `record` or `records_from` on its step paths.
    pub fn records(&self) -> &[Value] {
        self.journal.whole()
    }
    /// Every record without its `input_files` and `output_files`. Like
    /// `records()`, holds the whole history until the next commit.
    pub(crate) fn record_heads(&self) -> &[Value] {
        self.journal.heads()
    }
    pub(crate) fn record_count(&self) -> usize {
        self.journal.len()
    }
    /// The heads of `record_heads()`, each read when asked for and not retained.
    pub(crate) fn each_head(&self) -> impl DoubleEndedIterator<Item = Value> + '_ {
        self.journal.rows.heads()
    }
    /// The actions of every record, oldest first, read the same way.
    pub(crate) fn each_action(&self) -> impl Iterator<Item = Value> + '_ {
        let meta = self.journal.meta.iter().enumerate();
        meta.filter(|(_, m)| m.acted)
            .filter_map(|(index, _)| self.journal.rows.head(index))
            .flat_map(|mut head| match head.get_mut("actions").map(Value::take) {
                Some(Value::Array(actions)) => actions,
                _ => Vec::new(),
            })
    }
    /// Each distinct identity among the records, holding only those fields.
    pub(crate) fn origins(&self) -> impl Iterator<Item = Value> + '_ {
        self.journal.origins.iter().cloned()
    }
    /// Whether any record carries private content.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn has_private_records(&self) -> bool {
        self.journal.private
    }
    /// The step numbers of the step records, oldest first.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn steps(&self) -> impl Iterator<Item = u64> + '_ {
        self.journal.meta.iter().filter_map(|m| m.step)
    }
    /// Indices of committed database step records.
    #[cfg(feature = "native-engine")]
    pub(crate) fn db_committed_indices(&self) -> impl Iterator<Item = usize> + '_ {
        let meta = self.journal.meta.iter().enumerate();
        meta.filter_map(|(index, m)| m.db_committed.then_some(index))
    }
    /// The head of the newest record, which is always in memory.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn last_head(&self) -> Option<Value> {
        self.journal.rows.head(self.journal.len().checked_sub(1)?)
    }
    /// Indices of the records of step `step`; steps repeat after code cuts.
    pub(crate) fn step_indices(&self, step: u64) -> impl Iterator<Item = usize> + '_ {
        let meta = self.journal.meta.iter().enumerate();
        meta.filter_map(move |(index, m)| (m.step == Some(step)).then_some(index))
    }
    /// How many records are step records, and aborted ones.
    pub(crate) fn step_count(&self) -> usize {
        self.journal
            .meta
            .iter()
            .filter(|m| m.step.is_some())
            .count()
    }
    pub(crate) fn aborted_count(&self) -> usize {
        self.journal.meta.iter().filter(|m| m.aborted).count()
    }
    /// The head of the newest step record.
    pub(crate) fn last_step_head(&self) -> Option<Value> {
        let index = self.journal.meta.iter().rposition(|m| m.step.is_some())?;
        self.journal.rows.head(index)
    }
    pub(crate) fn head(&self, index: usize) -> Option<Value> {
        self.journal.rows.head(index)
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
        self.journal.rows.records(range)
    }
    /// Entries `offset..` of `records()`, rebuilt alone and not retained.
    pub(crate) fn records_from(&self, offset: usize) -> Vec<Value> {
        self.each_record(offset..self.record_count()).collect()
    }
    /// The file snapshots of the last record.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn last_snapshots(&self) -> Option<&Snapshots> {
        self.journal.rows.last_snapshots()
    }
    /// Entries `offset..` as rows that share this store's payloads and spill.
    pub(crate) fn history(&self, offset: usize) -> Rows {
        self.journal.rows.tail(offset)
    }
    /// Where histories that follow this store keep their older records.
    pub(crate) fn spill(&self) -> Option<&Arc<Spill>> {
        self.journal.rows.spill()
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
        self.journal.rows.unshared_bytes(seen)
    }
}

#[cfg(test)]
#[path = "journal_records_tests.rs"]
mod tests;
