//! Immutable journal payloads shared across speculative runtime candidates.
//! Rows hold a record's head and its shared file snapshots (see
//! `journal_records.rs`), so a step retains the files it changed, not the tree.
//! A durable service's older rows leave memory (see `journal_rows.rs`).
//! The public contiguous Value slice is materialized only on explicit access.
use crate::journal::records::rows::{Rows, Spill};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Default)]
pub(super) struct RecordHistory {
    rows: Rows,
    contiguous: Arc<OnceLock<Vec<Value>>>,
}

impl From<Vec<Value>> for RecordHistory {
    fn from(records: Vec<Value>) -> Self {
        let mut history = Self::default();
        for record in records {
            history.push(record);
        }
        history
    }
}

impl RecordHistory {
    /// Adopt rows of the durable store, sharing its file snapshots.
    pub(super) fn adopt(rows: Rows) -> Self {
        Self {
            rows,
            contiguous: Default::default(),
        }
    }

    /// Keep older rows where the durable store keeps its own.
    pub(super) fn spill_to(&mut self, spill: Option<&Arc<Spill>>) {
        self.rows.spill_to(spill);
    }

    pub(super) fn push(&mut self, record: Value) {
        // Cloning a candidate copies handles, never retained snapshot payloads.
        self.rows.push(record);
        self.contiguous = Default::default();
    }

    /// Every record without its `input_files` and `output_files`.
    pub(super) fn heads(&self) -> impl DoubleEndedIterator<Item = Value> + '_ {
        self.rows.heads()
    }

    /// Every whole record, rebuilt one at a time and not retained.
    pub(super) fn whole(&self) -> impl DoubleEndedIterator<Item = Value> + '_ {
        (0..self.rows.len()).map(|index| self.rows.record(index).expect("index is in range"))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows.len() == 0
    }

    #[cfg(all(test, feature = "native-engine"))]
    pub(super) fn resident_rows(&self) -> usize {
        self.rows.resident_rows()
    }

    #[cfg(test)]
    pub(super) fn unshared_bytes(&self, seen: &mut Vec<*const Value>) -> usize {
        self.rows.unshared_bytes(seen)
    }

    pub(super) fn as_slice(&self) -> &[Value] {
        self.contiguous.get_or_init(|| {
            #[cfg(test)]
            crate::journal::records::REBUILDS.with(|count| count.set(count.get() + 1));
            self.whole().collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn append_shares_payloads_and_isolates_candidates_and_public_slices() {
        let original = RecordHistory::from(vec![json!({"snapshot": "ab".repeat(1024 * 1024)})]);
        let mut candidate = original.clone();
        let original_slice = original.as_slice();
        candidate.push(json!({"step": 1}));
        assert!(original.rows.shares(0, &candidate.rows));
        assert_eq!(original.heads().count(), 1);
        assert_eq!(candidate.heads().count(), 2);
        assert_eq!(original_slice.len(), 1);
        assert_eq!(candidate.as_slice()[0], original_slice[0]);
        assert_eq!(candidate.as_slice()[1], json!({"step": 1}));
        let mut discarded = candidate.clone();
        discarded.push(json!({"step": 2}));
        assert_eq!(candidate.as_slice().len(), 2);
        assert_eq!(discarded.as_slice().len(), 3);
        assert!(candidate.rows.shares(0, &discarded.rows));
    }
}
