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
    work_witnesses: Vec<Witness>,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ask: Option<Arc<crate::work_router::work_admission::ask::AskPolicy>>,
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
            work_witnesses: Vec::new(),
            clock,
            ask: None,
        }
    }
    pub fn with_work_witnesses(mut self, witnesses: Vec<Witness>) -> Self {
        self.work_witnesses = witnesses;
        self
    }
    pub fn with_ask_policy(
        mut self,
        policy: Arc<crate::work_router::work_admission::ask::AskPolicy>,
    ) -> Self {
        self.ask = Some(policy);
        self
    }
}
impl RuntimeEntryAuthority for StoreEntryAuthority {
    fn work_llm_enabled(&self) -> bool {
        self.ask.is_some()
    }
    fn with_work_cleanup(
        &self,
        target: &str,
        event: &serde_json::Value,
        deadline: u64,
        apply: &mut coglet_runtime::RuntimeEntryApply<'_>,
    ) -> Result<()> {
        // The runtime admits only the authentic due timer with zero effects.
        // Retain every original Store assignment/custody and current-policy gate;
        // this does not renew the expired request's effect deadline.
        if event["payload"]["kind"] != "ask" {
            return Err("permission_denied".into());
        }
        self.with_work_current(target, event, deadline, apply)
    }
    fn with_work_current(
        &self,
        target: &str,
        event: &serde_json::Value,
        deadline: u64,
        apply: &mut coglet_runtime::RuntimeEntryApply<'_>,
    ) -> Result<()> {
        let mut store = self.store.lock().map_err(|_| "authority store poisoned")?;
        let clock = self.clock.as_ref();
        let witness = if self.work_witnesses.is_empty() {
            &self.witness
        } else {
            let request = event["payload"]["request"]
                .as_str()
                .ok_or("permission_denied")?;
            let body: String = store.db.query_row(
                "SELECT l.body FROM work_router_items i JOIN work_router_links l ON l.link=i.link WHERE i.role='executor' AND i.request=?1 AND l.active=1",
                [request], |r| r.get(0)).map_err(|_| "permission_denied")?;
            let link: crate::work_router::WorkLink =
                serde_json::from_str(&body).map_err(|_| "permission_denied")?;
            self.work_witnesses
                .iter()
                .find(|w| crate::work_router::WitnessPin::of(w) == link.witness)
                .ok_or("permission_denied")?
        };
        if let Some(policy) = self.ask.as_deref() {
            store.with_runtime_work_ask_authority(
                target,
                witness,
                event,
                deadline,
                clock,
                Some(policy),
                apply,
            )
        } else {
            store.with_runtime_work_authority(target, witness, event, deadline, clock, apply)
        }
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
        assert_eq! { store.db.execute("INSERT INTO work_execution_custody(request,pin) VALUES('original','{}')", []).unwrap(), 1 };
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
        assert_eq! { store.db.prepare("SELECT request,pin FROM work_execution_custody").unwrap()
        .query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?))).unwrap()
        .map(|r| r.unwrap()).collect::<Vec<_>>(), [("original".into(), "{}".into())] };
    }
}
