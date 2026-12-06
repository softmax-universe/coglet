//! Transaction-local memory portion of an actual publication fence.
//!
//! These checks confer neither Work/Session/runtime custody nor transport drain.
//! In particular they MUST NOT enable installed private ingress on their own.
//! A composing owner must call `authorize_in` in its SAME IMMEDIATE writer as its
//! other current gates, original-ID accounting and actual syscall/retention.
use super::*;

/// Whether this invocation reached the actual-operation callback. Never use an
/// uncertain outcome as proof of no bytes/no billing or as resend permission.
#[derive(Debug, thiserror::Error)]
pub enum PollError {
    /// THIS callback did not run. Earlier invocation/attempt uncertainty is not
    /// cleared, and this is not authority to allocate a new ID or retry a claim.
    #[error("memory publication refused before callback")]
    NotPolled(#[source] Error),
    #[error("memory publication outcome uncertain after callback")]
    Uncertain(#[source] Error),
}

#[cfg(test)]
mod tests;

/// Fresh full-union authorization AND exact original admission in a caller-owned
/// writer. No nested transaction/commit and no cached observation is accepted.
/// The caller must acquire IMMEDIATE before sampling `now`, retain it through the
/// actual bounded operation, and commit the clock/audit before acknowledging it.
/// An Observation returned here is only metadata inside that transaction.
pub(crate) fn authorize_in(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    now: Option<u64>,
) -> Result<Observation> {
    let observation = observe(tx, w, &i.purpose, now, &[])?;
    if now.is_none_or(|n| n >= i.deadline_unix_s) {
        return Err(Error::Denied);
    }
    let original: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
            params![w.target, i.id],
            |r| r.get(0),
        )
        .optional()?;
    if original.as_deref() != Some(&intent_body(w, i, &observation)?) {
        return Err(Error::Denied);
    }
    Ok(observation)
}

impl Store {
    /// Enclose ONE synchronous nonblocking publication operation in the memory
    /// writer fence, checking current full-union authority, original admission
    /// and fresh time before AND after the callback. Invoke anew after EVERY
    /// Pending/readiness wake; do not pre-check and poll later. Call on bounded
    /// blocking execution, never on a reactor. Pending still
    /// commits the clock high-water. The callback must not wait, await, acquire
    /// State/Authority/Store, or return a future that performs the operation later.
    ///
    /// This is ONLY the memory portion of a trusted-local owner: installed
    /// private Work, provider and return adapters remain disabled until their
    /// original runtime/Session/Work/nested-clock and drain gates compose in the
    /// same writer. Those owners should use the internal transaction-local core,
    /// never nest this Store wrapper inside another writer.
    ///
    /// An error AFTER callback invocation may follow an effective syscall. Keep
    /// original uncertainty and retire transport/buffers; no retry, rollback of
    /// already-written bytes, or definitive zero-billing inference is authorized.
    /// Returning bytes here does NOT grant later disclosure authority.
    pub fn memory_poll_publication<T>(
        &mut self,
        w: &Witness,
        i: &Intent,
        clock: impl Fn() -> Option<u64>,
        poll: impl FnOnce() -> T,
    ) -> std::result::Result<T, PollError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| PollError::NotPolled(Error::Storage(error)))?;
        authorize_in(&tx, w, i, clock()).map_err(PollError::NotPolled)?;
        let result = poll();
        authorize_in(&tx, w, i, clock()).map_err(PollError::Uncertain)?;
        audit(
            &tx,
            json!({"method":"memory.publication.poll","target":w.target,"operation_id":i.id,"outcome":"authorized"}),
        )
        .map_err(PollError::Uncertain)?;
        tx.commit()
            .map_err(|error| PollError::Uncertain(Error::Storage(error)))?;
        Ok(result)
    }
}
