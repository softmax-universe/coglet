//! Immutable journal payloads shared across speculative runtime candidates.
//! The public contiguous Value slice is materialized only on explicit access.
use serde_json::Value;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Default)]
pub(super) struct RecordHistory {
    rows: Arc<Vec<Arc<Value>>>,
    contiguous: Arc<OnceLock<Vec<Value>>>,
}

impl From<Vec<Value>> for RecordHistory {
    fn from(rows: Vec<Value>) -> Self {
        Self {
            rows: Arc::new(rows.into_iter().map(Arc::new).collect()),
            contiguous: Default::default(),
        }
    }
}

impl RecordHistory {
    pub(super) fn push(&mut self, record: Value) {
        // Cloning a candidate copies pointers, never retained snapshot payloads.
        Arc::make_mut(&mut self.rows).push(Arc::new(record));
        self.contiguous = Default::default();
    }

    pub(super) fn iter(&self) -> impl DoubleEndedIterator<Item = &Value> {
        self.rows.iter().map(Arc::as_ref)
    }

    pub(super) fn last(&self) -> Option<&Value> {
        self.rows.last().map(Arc::as_ref)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(super) fn as_slice(&self) -> &[Value] {
        self.contiguous
            .get_or_init(|| self.iter().cloned().collect())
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
        assert!(Arc::ptr_eq(&original.rows[0], &candidate.rows[0]));
        assert_eq!(original.iter().count(), 1);
        assert_eq!(candidate.iter().count(), 2);
        assert_eq!(original_slice.len(), 1);
        assert_eq!(candidate.as_slice()[0], original_slice[0]);
        assert_eq!(candidate.as_slice()[1], json!({"step": 1}));
        let mut discarded = candidate.clone();
        discarded.push(json!({"step": 2}));
        assert_eq!(candidate.as_slice().len(), 2);
        assert_eq!(discarded.as_slice().len(), 3);
        assert!(Arc::ptr_eq(&candidate.rows[0], &discarded.rows[0]));
    }
}
