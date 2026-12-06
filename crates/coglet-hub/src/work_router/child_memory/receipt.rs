//! Original compiled-child completion evidence, never a runtime/publication lease.
use super::*;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Evidence {
    binding: String,
    command: String,
    preparation: String,
    epoch: u64,
    guest: String,
    pin: memory::RuntimePin,
}

/// Opaque original completion evidence. No Clone, serde, constructor or result
/// bytes. Possession never authorizes execution, provider use or Work success.
/// Every use must recheck both current Witnesses and the full dependency union.
/// This is NOT evidence of a currently retained native WAL owner.
/// ```compile_fail
/// use coglet_hub::work_router::MemoryChildReceipt;
/// fn forge() { let _ = MemoryChildReceipt {}; }
/// ```
pub struct MemoryChildReceipt {
    request: String,
    body: String,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_memory_child_receipts_v1(
        request TEXT PRIMARY KEY NOT NULL REFERENCES work_memory_children_v1(request),
        body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 2048)) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_receipts_u BEFORE UPDATE ON work_memory_child_receipts_v1 BEGIN SELECT RAISE(ABORT,'immutable child receipt'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_receipts_d BEFORE DELETE ON work_memory_child_receipts_v1 BEGIN SELECT RAISE(ABORT,'immutable child receipt'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_receipts_i BEFORE INSERT ON work_memory_child_receipts_v1 WHEN EXISTS(SELECT 1 FROM work_memory_child_receipts_v1 WHERE request=NEW.request) BEGIN SELECT RAISE(ABORT,'immutable child receipt'); END;")?;
    Ok(())
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn evidence(binding: &str, completed: &memory::CompletedEpoch) -> Result<String> {
    if completed.aborted() {
        return Err(Error::Denied);
    }
    Ok(serde_json::to_string(&Evidence {
        binding: hash(binding.as_bytes()),
        command: hash(completed.command()),
        preparation: hash(completed.prepared()),
        epoch: completed.session().epoch,
        guest: completed.session().guest.clone(),
        pin: completed.final_pin().clone(),
    })?)
}
/// Called ONLY by the original compiled run after full WAL verification and
/// final-pin comparison. Receipt and sequence 3 commit or roll back together.
pub(super) fn record_in(
    tx: &Transaction<'_>,
    execution: &MemoryChildExecution,
    completed: &memory::CompletedEpoch,
) -> Result<()> {
    one(tx.execute(
        "INSERT INTO work_memory_child_receipts_v1 VALUES(?1,?2)",
        params![
            execution.attempt.request,
            evidence(&execution.attempt.binding, completed)?
        ],
    )?)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn original_in(
    tx: &Transaction<'_>,
    parent: &Witness,
    child: &Witness,
    request: &Value,
    authority: bool,
    now: MemoryChildClock,
) -> Result<MemoryChildReceipt> {
    // Authorize BEFORE loading command/preparation or receipt metadata. No new
    // Store/Authority transaction, cached observation, or foreign callback.
    let (body, binding) = retained(tx, parent, child, request, authority, now)?;
    let id = field(request, "request")?;
    let consumed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_memory_children_consumed_v1 WHERE request=?1)",
        [id],
        |r| r.get(0),
    )?;
    if !consumed {
        return Err(Error::Denied);
    }
    execution::phase(tx, child, &binding.plan, 3)?;
    let latest: i64 = tx.query_row(
        "SELECT MAX(epoch) FROM scoped_memory_actor_sessions_v1 WHERE target=?1",
        [&child.target],
        |r| r.get(0),
    )?;
    if latest != binding.plan.session.epoch as i64 {
        return Err(Error::Denied);
    }
    let completed =
        memory::actor_session::completed_original_tx(tx, child, &binding.plan.intent, now.unix_s)?;
    if completed.session() != &binding.plan.session {
        return Err(Error::Denied);
    }
    let expected = evidence(&body, &completed)?;
    let stored: String = tx.query_row(
        "SELECT body FROM work_memory_child_receipts_v1 WHERE request=?1 AND length(CAST(body AS BLOB))<=2048",
        [id], |r| r.get(0),
    ).optional()?.ok_or(Error::Denied)?;
    if stored != expected {
        return Err(Error::Denied);
    }
    Ok(MemoryChildReceipt {
        request: id.into(),
        body: stored,
    })
}

/// Supplied-transaction metadata authorizer for a future combined owner. It
/// neither opens/commits a writer nor validates a currently held native runtime.
/// Call on EVERY actual poll/materialization alongside that owner's runtime,
/// provider, purpose and current full-union checks; not sufficient on its own.
#[allow(clippy::too_many_arguments)]
pub(crate) fn authorize_in(
    tx: &Transaction<'_>,
    receipt: &MemoryChildReceipt,
    parent: &Witness,
    child: &Witness,
    request: &Value,
    authority: bool,
    now: MemoryChildClock,
) -> Result<()> {
    let actual = original_in(tx, parent, child, request, authority, now)?;
    if actual.request != receipt.request || actual.body != receipt.body {
        return Err(Error::Denied);
    }
    Ok(())
}

impl Store {
    /// Reconcile ONLY a fully committed original receipt, without WAL access,
    /// new execution, retry, identity adoption, private result or Work success.
    /// A missing receipt/uncertain begin remains uncertain; there is no repair.
    /// Returned evidence is not current runtime ownership or a publication lease.
    pub fn work_child_memory_receipt(
        &mut self,
        parent: &Witness,
        child: &Witness,
        request: &Value,
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
    ) -> Result<MemoryChildReceipt> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let receipt = original_in(&tx, parent, child, request, authority, clock())?;
        authorize_in(&tx, &receipt, parent, child, request, authority, clock())?;
        tx.commit()?;
        Ok(receipt)
    }
}
