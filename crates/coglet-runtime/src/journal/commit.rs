//! Journal commits with explicit log custody.
use super::*;
use crate::ContractProfileExt;
use std::borrow::Cow;

impl DurableStore {
    /// Commit with an explicit, already ordered stream delta (explicit custody:
    /// nothing ambient). The delta is proven to be EXACTLY the `/logs` change
    /// between the prior committed state and `state` before any write.
    pub(crate) fn commit_with_logs(
        &mut self,
        state: &Value,
        record: Option<&Value>,
        delta: &crate::log_stream::Delta,
    ) -> Result<()> {
        self.commit_with_logs_inner(Cow::Borrowed(state), record, delta, true)
    }

    /// [`Self::commit`] for a state built only to be committed: it becomes the
    /// cached durable state without a second copy of everything retained.
    pub(crate) fn commit_owned(&mut self, state: Value, record: Option<&Value>) -> Result<()> {
        let delta = crate::log_stream::Delta::default();
        self.commit_with_logs_inner(Cow::Owned(state), record, &delta, true)
    }

    /// Commit a step whose record was already fully validated by the runtime
    /// step builder. Keeping this narrow fast path internal avoids validating
    /// the same large record twice while retaining validation for every other
    /// journal caller.
    pub(crate) fn commit_with_logs_validated(
        &mut self,
        state: Cow<'_, Value>,
        record: Option<&Value>,
        delta: &crate::log_stream::Delta,
    ) -> Result<()> {
        self.commit_with_logs_inner(state, record, delta, false)
    }

    fn commit_with_logs_inner(
        &mut self,
        state: Cow<'_, Value>,
        record: Option<&Value>,
        delta: &crate::log_stream::Delta,
        validate: bool,
    ) -> Result<()> {
        self.require_writer()?;
        #[cfg(test)]
        if let Some(hook) = &mut self.before_commit {
            hook();
        }
        if validate && let Some(record) = record {
            validate_record(record, crate::ContractProfile::from_setup(&state)?)?;
        }
        if !delta.is_empty() && record.is_none() {
            return Err("log stream delta requires a journal record".into());
        }
        let (raw, hash) = self.encode_commit(&state, record, delta)?;
        self.append(&raw, hash, state)?;
        Arc::make_mut(&mut self.logs).adopt(delta, true);
        // Encoding is now shared with native metadata-only release. Track
        // private log provenance only AFTER this actual append and before its
        // journal index advances; preparing a release is never publication.
        #[cfg(feature = "private-ownership-foundation")]
        if !delta.is_empty() {
            Arc::make_mut(&mut self.private_log_records)
                .push((self.logs.highwater(), self.journal.len()));
        }
        if let Some(record) = record {
            self.journal.push(record.clone());
            self.raw.push(None);
            Arc::make_mut(&mut self.db_artifacts_hashes).push(None);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_owned_state_commits_the_same_bytes_as_a_borrowed_one() {
        let dir = tempfile::tempdir().unwrap();
        let [borrowed, owned] = ["borrowed", "owned"].map(|name| dir.path().join(name));
        let mut a = DurableStore::open(&borrowed).unwrap();
        let mut b = DurableStore::open(&owned).unwrap();
        // Cover both full and delta frames.
        a.min_delta = 1;
        b.min_delta = 1;
        for state in [json!({"kept":"ab".repeat(64),"n":1}), json!({"n":2})] {
            a.commit(&state, None).unwrap();
            b.commit_owned(state.clone(), None).unwrap();
            assert_eq!(b.state(), Some(&state));
        }
        drop((a, b));
        assert_eq!(
            std::fs::read(&borrowed).unwrap(),
            std::fs::read(&owned).unwrap()
        );
    }
}
