//! Retained actual original runtime, not a caller-supplied current-pin claim.
use super::*;
use coglet_runtime::{Runtime, RuntimeService};

/// Exclusive original completed runtime plus its protected namespace custody.
/// No Clone, serde, loader, result accessor or execution API. The service is
/// dropped BEFORE the embedding custody. Neither receipt lookup nor a saved
/// pin can reconstruct this live owner. Provider/publication gates are separate.
/// ```compile_fail
/// use coglet_hub::work_router::MemoryChildRuntime;
/// fn forge() { let _ = MemoryChildRuntime::<()> {}; }
/// ```
pub struct MemoryChildRuntime<K> {
    service: RuntimeService,
    receipt: receipt::MemoryChildReceipt,
    setup: Value,
    operation: String,
    pin: memory::RuntimePin,
    _custody: K,
}

fn observe(
    service: &mut RuntimeService,
    setup: &Value,
    operation: &str,
) -> Result<memory::RuntimePin> {
    let logical = setup["inputs"]["logical_time"]
        .as_u64()
        .ok_or(Error::Denied)?;
    let trace = service
        .export_trace(&json!(operation), logical)
        .map_err(|_| Error::Denied)?;
    Runtime::import_trace(&trace).map_err(|_| Error::Denied)?;
    Ok(memory::RuntimePin {
        configuration: hex::encode(Sha256::digest(serde_json::to_vec(setup)?)),
        snapshot: trace["final_hash"].as_str().ok_or(Error::Denied)?.into(),
        trace: hex::encode(Sha256::digest(serde_json::to_vec(&trace)?)),
    })
}

/// Only original run may construct this, after actual compiled replay and
/// receipt persistence. The private service is independently observed here.
#[allow(clippy::too_many_arguments)]
pub(super) fn finish_in<K>(
    tx: &Transaction<'_>,
    service: RuntimeService,
    custody: K,
    completed: &memory::CompletedEpoch,
    parent: &Witness,
    child: &Witness,
    request: &Value,
    authority: bool,
    clock: &dyn Fn() -> MemoryChildClock,
) -> Result<MemoryChildRuntime<K>> {
    let receipt = receipt::original_in(tx, parent, child, request, authority, clock())?;
    let command: Value = serde_json::from_slice(completed.command())?;
    let setup = command.get("setup").ok_or(Error::Denied)?.clone();
    if setup["manifest"]["id"] != child.target {
        return Err(Error::Denied);
    }
    let mut owner = MemoryChildRuntime {
        service,
        receipt,
        setup,
        operation: completed.intent().id.clone(),
        pin: completed.final_pin().clone(),
        _custody: custody,
    };
    owner.authorize_in(tx, parent, child, request, authority, clock)?;
    Ok(owner)
}

impl<K> MemoryChildRuntime<K> {
    /// Immutable ORIGINAL command identity for composing another retained owner.
    /// Metadata only: neither this value nor `original_pin` authenticates current
    /// authority, reconstructs this owner, or permits runtime/result access.
    pub fn original_operation(&self) -> &str {
        &self.operation
    }

    /// Immutable ORIGINAL final configuration/snapshot/trace metadata. The
    /// configuration digest is SHA-256 of the exact original serialized setup.
    /// This is NOT a fresh observation or a publication lease. A composed owner
    /// must retain this actual runtime and call `authorize_in` under its supplied
    /// writer before/after materialization and every real Pending wake. Saved or
    /// caller-modified copies cannot replace the live owner or its original pin.
    pub fn original_pin(&self) -> &memory::RuntimePin {
        &self.pin
    }

    /// The concrete service stays owned across ALL Pending wakes. Recheck under
    /// the actual publication writer, before materialization/each real poll;
    /// this method is NOT a lease and performs no provider or network operation.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn authorize_in(
        &mut self,
        tx: &Transaction<'_>,
        parent: &Witness,
        child: &Witness,
        request: &Value,
        authority: bool,
        clock: &dyn Fn() -> MemoryChildClock,
    ) -> Result<()> {
        receipt::authorize_in(
            tx,
            &self.receipt,
            parent,
            child,
            request,
            authority,
            clock(),
        )?;
        if observe(&mut self.service, &self.setup, &self.operation)? != self.pin {
            return Err(Error::Denied);
        }
        receipt::authorize_in(
            tx,
            &self.receipt,
            parent,
            child,
            request,
            authority,
            clock(),
        )
    }
}

impl Store {
    /// Trusted-local no-output current-owner check. Opens one writer; future
    /// combined provider owners must instead use the supplied-transaction core.
    /// No runtime/result export, provider access, new execution or Work success.
    #[allow(clippy::too_many_arguments)]
    pub fn work_child_memory_current_check<K>(
        &mut self,
        owner: &mut MemoryChildRuntime<K>,
        parent: &Witness,
        child: &Witness,
        request: &Value,
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
    ) -> Result<()> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner.authorize_in(&tx, parent, child, request, authority, &clock)?;
        tx.commit()?;
        Ok(())
    }
}
