//! The durable-state seam of `RuntimeService`.
//!
//! `DurableStore` is the file-backed WAL. `StateStore` is the small surface the
//! coordinator needs to *read* a committed history and to append to one, so a
//! store that is not a locked file (an in-memory one, for example) can be
//! adopted by `RuntimeService::open_with_store` without the service knowing.
//!
//! This is a behavior-preserving extraction: every method here delegates to the
//! inherent `DurableStore` method of the same name. No WAL format, locking or
//! commit ordering changes, and `DurableStore`-only operations (writer handoff,
//! phase evidence, repair) stay inherent because they are file custody, not
//! storage semantics.
use crate::Result;
use crate::journal::DurableStore;
use serde_json::Value;
use std::io::Write;

/// Committed state plus the ABI journal that explains it.
///
/// `commit` must be atomic: either `state` and the optional `record` are both
/// retained or neither is, and a failed commit leaves `is_healthy` reporting
/// whether the store may still be appended to.
pub trait StateStore {
    /// `false` once an ambiguous failure requires reopening the store.
    fn is_healthy(&self) -> bool;
    /// The last committed service state, or `None` for a store never written.
    fn state(&self) -> Option<&Value>;
    /// Atomically retain `state` and, when given, one journal `record`.
    fn commit(&mut self, state: &Value, record: Option<&Value>) -> Result<()>;
    /// Number of committed journal records.
    fn record_count(&self) -> usize;
    /// Every committed journal record, oldest first.
    fn records(&self) -> &[Value];
    /// The standard u32be + deterministic CBOR ABI journal framing.
    fn export_journal(&self, output: &mut dyn Write) -> Result<()>;
}

impl StateStore for DurableStore {
    fn is_healthy(&self) -> bool {
        DurableStore::is_healthy(self)
    }
    fn state(&self) -> Option<&Value> {
        DurableStore::state(self)
    }
    fn commit(&mut self, state: &Value, record: Option<&Value>) -> Result<()> {
        DurableStore::commit(self, state, record)
    }
    fn record_count(&self) -> usize {
        DurableStore::record_count(self)
    }
    fn records(&self) -> &[Value] {
        DurableStore::records(self)
    }
    fn export_journal(&self, output: &mut dyn Write) -> Result<()> {
        DurableStore::export_journal(self, output)
    }
}

#[cfg(test)]
#[path = "state_store_tests.rs"]
mod tests;
