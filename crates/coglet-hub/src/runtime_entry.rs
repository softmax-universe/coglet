//! Exact-target current Authority for a local runtime sharing this Store.
//! No new connection, receiver, wire method, or private-data policy.
use crate::{Store, memory_boundary::Witness};
use coglet_proto::authority::Authority;
use coglet_runtime::{Result, RuntimeEntryAuthority};
use rusqlite::TransactionBehavior;
use std::sync::{Arc, Mutex};

impl Store {
    /// Invoke a synchronous WAL boundary under this Store's existing SQL writer.
    /// The witness selects exact current grant/scope/delegation generations; it
    /// is not authentication by itself. `target` must be the runtime's own ID.
    ///
    /// Required invariant: SQL before WAL, fresh SQL-free time recheck immediately
    /// before each effect, no guest/await/RPC or Store/Authority reentry in apply.
    /// The writer is dropped before return, including every refusal/error path.
    pub fn with_runtime_entry_authority<T>(
        &mut self,
        target: &str,
        witness: &Witness,
        clock: &dyn Fn() -> Option<u64>,
        apply: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<T>,
    ) -> Result<T> {
        if witness.target != target || witness.grant.target.as_deref() != Some(target) {
            return Err("permission_denied".into());
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "authority storage unavailable")?;
        let window = Authority::authorize_runtime_window_in(
            &tx,
            witness.hub,
            witness.device,
            target,
            &witness.scope,
            &witness.grant,
            witness.delegation_generation,
            clock(),
        )
        .map_err(|_| "permission_denied")?;
        // Read-only authorization: dropping the transaction releases the writer.
        // No post-WAL SQL commit can turn a known entry into an admission refusal.
        apply(&|| {
            window
                .check_at(clock())
                .map_err(|_| "permission_denied".into())
        })
    }
}

/// Reusable adapter for the EXISTING shared Store, not another database handle.
/// Bind once with `RuntimeService::bind_entry_authority` before enable_native.
/// The clock returns trusted Authority Unix seconds (not runtime microseconds).
/// Keep any product-specific privacy/ownership policy in the embedding adapter.
pub struct StoreEntryAuthority {
    store: Arc<Mutex<Store>>,
    witness: Witness,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
}
impl StoreEntryAuthority {
    pub fn new(
        store: Arc<Mutex<Store>>,
        witness: Witness,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Self {
        Self {
            store,
            witness,
            clock,
        }
    }
}
impl RuntimeEntryAuthority for StoreEntryAuthority {
    fn with_work_current(
        &self,
        target: &str,
        assignment: &serde_json::Value,
        local_deadline: u64,
        apply: &mut coglet_runtime::RuntimeEntryApply<'_>,
    ) -> Result<()> {
        self.store
            .lock()
            .map_err(|_| "authority store poisoned")?
            .with_runtime_work_authority(
                target,
                &self.witness,
                assignment,
                local_deadline,
                self.clock.as_ref(),
                apply,
            )
    }

    fn with_current(
        &self,
        target: &str,
        apply: &mut coglet_runtime::RuntimeEntryApply<'_>,
    ) -> Result<()> {
        self.store
            .lock()
            .map_err(|_| "authority store poisoned")?
            .with_runtime_entry_authority(target, &self.witness, self.clock.as_ref(), |recheck| {
                apply(recheck)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_execution_custody_rejects_replace_and_rowid_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custody.db");
        let store = Store::open(&path).unwrap();
        store
            .db
            .execute(
                "INSERT INTO work_execution_custody(request,pin) VALUES('original','{}')",
                [],
            )
            .unwrap();
        for sql in [
            "UPDATE work_execution_custody SET pin='changed'",
            "DELETE FROM work_execution_custody",
            "INSERT OR REPLACE INTO work_execution_custody(request,pin) VALUES('original','changed')",
            "REPLACE INTO work_execution_custody(rowid,request,pin) SELECT rowid,'foreign','changed' FROM work_execution_custody",
            "UPDATE work_execution_custody SET rowid=42",
        ] {
            assert!(store.db.execute(sql, []).is_err(), "{sql}");
        }
        drop(store);
        let store = Store::open(path).unwrap();
        let rows: Vec<(String, String)> = store
            .db
            .prepare("SELECT request,pin FROM work_execution_custody")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(rows, [("original".into(), "{}".into())]);
    }
}
