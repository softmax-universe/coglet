//! Trusted-local memory executor custody. Never used by the transport drivers.
use super::*;
mod completed_inbox;
use crate::memory_boundary::{
    self as memory, ActorSession, ActorWrite, Intent, Record, SourceBinding, WriteReceipt,
};
pub use completed_inbox::{CompletedMemoryDelivery, CompletedMemoryInbox, completed_memory_inbox};

/// A new admission's unique execution custody. Deliberately not Clone or serde.
/// Dropping it permanently abandons this attempt; no loader can recreate it.
pub struct MemoryAttempt {
    request: String,
    binding: String,
}
/// Live, move-only custody retained across installation and consumed at begin.
/// There is deliberately no loader, Clone, serde, or public constructor.
/// ```compile_fail
/// use coglet_hub::work_router::MemoryExecution;
/// fn duplicate(custody: MemoryExecution) { let _copy = custody.clone(); }
/// ```
/// ```compile_fail
/// use coglet_hub::work_router::MemoryExecution;
/// fn consume(_: MemoryExecution) {}
/// fn twice(custody: MemoryExecution) { consume(custody); consume(custody); }
/// ```
/// ```compile_fail
/// use coglet_hub::work_router::MemoryExecution;
/// fn reconstruct() { let _custody = MemoryExecution {}; }
/// ```
pub struct MemoryExecution {
    attempt: MemoryAttempt,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_memory_deliveries_v1(request TEXT PRIMARY KEY NOT NULL,target TEXT NOT NULL,delivery TEXT NOT NULL,body TEXT NOT NULL,UNIQUE(target,delivery));
    CREATE TRIGGER IF NOT EXISTS work_memory_deliveries_u BEFORE UPDATE ON work_memory_deliveries_v1 BEGIN SELECT RAISE(ABORT,'immutable delivery'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_deliveries_d BEFORE DELETE ON work_memory_deliveries_v1 BEGIN SELECT RAISE(ABORT,'immutable delivery'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_deliveries_i BEFORE INSERT ON work_memory_deliveries_v1 WHEN EXISTS(SELECT 1 FROM work_memory_deliveries_v1 WHERE request=NEW.request OR (target=NEW.target AND delivery=NEW.delivery) OR rowid=NEW.rowid) BEGIN SELECT RAISE(ABORT,'immutable delivery'); END;
    CREATE TABLE IF NOT EXISTS work_memory_delivery_results_v1(request TEXT PRIMARY KEY NOT NULL REFERENCES work_memory_deliveries_v1(request), line BLOB NOT NULL CHECK(length(line) BETWEEN 1 AND 65536)) WITHOUT ROWID;
    CREATE TRIGGER IF NOT EXISTS work_memory_delivery_results_u BEFORE UPDATE ON work_memory_delivery_results_v1 BEGIN SELECT RAISE(ABORT,'immutable delivery result'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_delivery_results_d BEFORE DELETE ON work_memory_delivery_results_v1 BEGIN SELECT RAISE(ABORT,'immutable delivery result'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_delivery_results_i BEFORE INSERT ON work_memory_delivery_results_v1 WHEN EXISTS(SELECT 1 FROM work_memory_delivery_results_v1 WHERE request=NEW.request) BEGIN SELECT RAISE(ABORT,'immutable delivery result'); END;
    CREATE TABLE IF NOT EXISTS work_memory_attempts_v1(request TEXT PRIMARY KEY NOT NULL, target TEXT NOT NULL, operation TEXT NOT NULL, body TEXT NOT NULL, UNIQUE(target,operation));
    CREATE TABLE IF NOT EXISTS work_memory_consumed_v1(request TEXT PRIMARY KEY NOT NULL);
    CREATE TRIGGER IF NOT EXISTS work_memory_attempts_v1_u BEFORE UPDATE ON work_memory_attempts_v1 BEGIN SELECT RAISE(ABORT,'immutable attempt'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_attempts_v1_d BEFORE DELETE ON work_memory_attempts_v1 BEGIN SELECT RAISE(ABORT,'immutable attempt'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_attempts_v1_i BEFORE INSERT ON work_memory_attempts_v1 WHEN EXISTS(SELECT 1 FROM work_memory_attempts_v1 WHERE request=NEW.request OR (target=NEW.target AND operation=NEW.operation) OR rowid=NEW.rowid) BEGIN SELECT RAISE(ABORT,'immutable attempt'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_consumed_v1_u BEFORE UPDATE ON work_memory_consumed_v1 BEGIN SELECT RAISE(ABORT,'immutable consumption'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_consumed_v1_d BEFORE DELETE ON work_memory_consumed_v1 BEGIN SELECT RAISE(ABORT,'immutable consumption'); END;
    CREATE TRIGGER IF NOT EXISTS work_memory_consumed_v1_i BEFORE INSERT ON work_memory_consumed_v1 WHEN EXISTS(SELECT 1 FROM work_memory_consumed_v1 WHERE request=NEW.request OR rowid=NEW.rowid) BEGIN SELECT RAISE(ABORT,'immutable consumption'); END;")?;
    Ok(())
}
fn one(n: usize) -> Result<()> {
    if n == 1 { Ok(()) } else { Err(Error::Denied) }
}

pub(super) fn monotonic(clock: impl Fn() -> WorkClock) -> impl Fn() -> WorkClock {
    let high = std::cell::Cell::new(None::<WorkClock>);
    move || {
        let next = clock();
        if next.unix_s.is_none()
            || next.logical_us.is_none()
            || high
                .get()
                .is_some_and(|old| next.unix_s < old.unix_s || next.logical_us < old.logical_us)
        {
            return WorkClock::default();
        }
        high.set(Some(next));
        next
    }
}
pub(super) fn gate(
    tx: &Transaction<'_>,
    w: &Witness,
    request: &str,
    expected: &Value,
    authority: bool,
    now: WorkClock,
    completed: bool,
) -> Result<(Item, WorkLink)> {
    let (item, link) = guard_item(tx, WorkRole::Executor, request)?;
    check_witness(tx, &link.witness, Some(w), now.unix_s)?;
    crate::peering::authorize_disclosure_in(
        tx,
        &inbound_pin(&link, false),
        &link.recv_actor,
        link.recv_ticket.as_deref(),
        private_claim(&link).as_ref(),
        authority,
    )?;
    if item.cancel
        || now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        || (!completed && !matches!(item.state.as_str(), "claimed" | "assigned"))
        || item.body.as_ref().is_some_and(|body| body != expected)
        || (completed
            && item
                .terminal
                .as_ref()
                .is_some_and(|v| v["status"] != "succeeded"))
        || item.digest != digest(expected)?
    {
        return Err(Error::Denied);
    }
    Ok((item, link))
}
// Child execution calls `gate` only for its independently authenticated parent.
// Every legacy same-target memory entry instead uses this target-level fence,
// including transaction-local actor helpers that bypass the public wrappers.
#[allow(clippy::too_many_arguments)]
fn legacy_gate(
    tx: &Transaction<'_>,
    w: &Witness,
    request: &str,
    expected: &Value,
    authority: bool,
    now: WorkClock,
    completed: bool,
) -> Result<(Item, WorkLink)> {
    memory::refuse_child_target(tx, &w.target)?;
    gate(tx, w, request, expected, authority, now, completed)
}
/// Newly executed commands retain exact current Write gates at final return;
/// original-ID read-only reconciliation requires current Query, not historical Write.
#[derive(Clone, Copy)]
pub enum MemoryFinish {
    Executed,
    Reconciled,
}

fn completed_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    request: &str,
    expected: &Value,
    authority: bool,
    now: WorkClock,
) -> Result<(memory::CompletedEpoch, Value)> {
    let (_, link) = legacy_gate(tx, w, request, expected, authority, now, true)?;
    let body: String = tx.query_row("SELECT body FROM work_memory_attempts_v1 WHERE request=?1 AND target=?2 AND operation=?1", params![request,w.target], |r|r.get(0)).optional()?.ok_or(Error::Denied)?;
    let binding: Value = serde_json::from_str(&body)?;
    if binding["request"] != *expected
        || binding["link"] != serde_json::to_value(&link)?
        || binding["witness"] != serde_json::to_value(WitnessPin::of(w))?
    {
        return Err(Error::Denied);
    }
    let consumed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_memory_consumed_v1 WHERE request=?1)",
        [request],
        |r| r.get(0),
    )?;
    if !consumed {
        return Err(Error::Denied);
    }
    let intent: Intent = serde_json::from_value(binding["intent"].clone())?;
    let epoch = memory::actor_session::completed_original_tx(tx, w, &intent, now.unix_s)?;
    if binding["session"] != serde_json::to_value(epoch.session())? {
        return Err(Error::Denied);
    }
    Ok((epoch, binding))
}
fn original(
    tx: &Transaction<'_>,
    w: &Witness,
    binding: &Value,
    now: WorkClock,
    mode: MemoryFinish,
) -> Result<()> {
    let intent: Intent = serde_json::from_value(binding["intent"].clone())?;
    memory::actor_session::check_original_tx(tx, w, &intent, now.unix_s)?;
    if matches!(mode, MemoryFinish::Executed) {
        let writes: Vec<ActorWrite> = serde_json::from_value(binding["writes"].clone())?;
        let dependencies: Vec<SourceBinding> =
            serde_json::from_value(binding["dependencies"].clone())?;
        memory::actor_session::check_new_authority_tx(tx, w, &writes, &dependencies, now.unix_s)?;
    }
    Ok(())
}
impl Store {
    /// Hold Work route and exact new Write gates through private history loading.
    #[allow(clippy::too_many_arguments)]
    pub fn work_memory_history(
        &mut self,
        w: &Witness,
        expected: &Value,
        r: &memory::SessionRequest,
        writes: &[ActorWrite],
        authority: bool,
        clock: impl Fn() -> WorkClock,
    ) -> Result<Vec<memory::CompletedEpoch>> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = clock();
        legacy_gate(&tx, w, &r.id, expected, authority, now, false)?;
        memory::actor_session::check_new_authority_tx(&tx, w, writes, &r.additions, now.unix_s)?;
        let result = memory::actor_session::history_tx(&tx, w, r, now.unix_s)?;
        let now = clock();
        legacy_gate(&tx, w, &r.id, expected, authority, now, false)?;
        memory::actor_session::check_new_authority_tx(&tx, w, writes, &r.additions, now.unix_s)?;
        audit(
            &tx,
            json!({"method":"work.memory.history","request":r.id,"outcome":"authorized"}),
        )?;
        let final_now = clock();
        legacy_gate(&tx, w, &r.id, expected, authority, final_now, false)?;
        memory::actor_session::check_new_authority_tx(
            &tx,
            w,
            writes,
            &r.additions,
            final_now.unix_s,
        )?;
        if final_now.unix_s.is_none_or(|n| n >= r.deadline_unix_s) {
            return Err(Error::Denied);
        }
        tx.commit()?;
        Ok(result)
    }
    /// Legacy runner entries must not adopt an executor-owned attempt.
    pub fn work_memory_refuse_legacy(&self, target: &str, operation: &str) -> Result<()> {
        let owned: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_memory_attempts_v1 WHERE target=?1 AND operation=?2)",
            params![target, operation],
            |r| r.get(0),
        )?;
        if owned || super::child_memory::owns(&self.db, target, operation)? {
            Err(Error::Denied)
        } else {
            Ok(())
        }
    }
    /// Retain only a metadata completion after the local runner verified its WAL.
    /// No private records are inserted into a Work report or transport queue here.
    pub fn work_memory_finish(
        &mut self,
        w: &Witness,
        request: &str,
        expected: &Value,
        mode: MemoryFinish,
        authority: bool,
        clock: impl Fn() -> WorkClock,
    ) -> Result<()> {
        let clock = monotonic(clock);
        // Completed custody and final return gates compose in the SAME writer.
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = clock();
        let (_, binding) = completed_tx(&tx, w, request, expected, authority, now)?;
        original(&tx, w, &binding, now, mode)?;
        let mut report = expected.clone();
        let object = report.as_object_mut().ok_or(Error::Invalid)?;
        object.remove("kind");
        object.remove("text");
        object.insert("status".into(), json!("succeeded"));
        object.insert("summary".into(), json!("completed locally"));
        let (_, persist) = complete_tx(&tx, w, &report, &clock())?;
        // A suppressed shared terminal UPDATE must not acknowledge success.
        let item = load_item(&tx, WorkRole::Executor, request)?.ok_or(Error::Denied)?;
        if item.state != "terminal" || item.terminal.as_ref() != Some(&report) {
            return Err(Error::Denied);
        }
        let final_now = clock();
        legacy_gate(&tx, w, request, expected, authority, final_now, true)?;
        original(&tx, w, &binding, final_now, mode)?;
        if persist {
            tx.commit()?;
        }
        Ok(())
    }
    /// Commit unresolved begin first, then retain the Immediate writer across
    /// the one local guest step and completion. Callback must not reenter Store,
    /// Authority, transport or provider APIs. Failure leaves durable begin intact.
    #[allow(clippy::too_many_arguments)]
    pub fn work_memory_run<T>(
        &mut self,
        execution: MemoryExecution,
        w: &Witness,
        request: &str,
        expected: &Value,
        intent: &Intent,
        session: &ActorSession,
        writes: &[ActorWrite],
        dependencies: &[SourceBinding],
        authority: bool,
        clock: impl Fn() -> WorkClock,
        run: impl FnOnce() -> Result<(memory::RuntimePin, T)>,
    ) -> Result<(memory::RuntimePin, T)> {
        let clock = monotonic(clock);
        {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (_, link) = legacy_gate(&tx, w, request, expected, authority, clock(), false)?;
            let body: String = tx.query_row(
                "SELECT body FROM work_memory_attempts_v1 WHERE request=?1",
                [request],
                |r| r.get(0),
            )?;
            let binding: Value = serde_json::from_str(&body)?;
            let consumed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_memory_consumed_v1 WHERE request=?1)",
                [request],
                |r| r.get(0),
            )?;
            if !consumed
                || execution.attempt.request != request
                || execution.attempt.binding != body
                || binding["writes"] != serde_json::to_value(writes)?
                || binding["dependencies"] != serde_json::to_value(dependencies)?
                || binding["link"] != serde_json::to_value(link)?
                || binding["intent"] != serde_json::to_value(intent)?
                || binding["session"] != serde_json::to_value(session)?
            {
                return Err(Error::Denied);
            }
            let now = clock();
            memory::actor_session::check_new_authority_tx(
                &tx,
                w,
                writes,
                dependencies,
                now.unix_s,
            )?;
            memory::actor_session::transition_tx(&tx, w, intent, session, None, 2, now.unix_s)?;
            let final_now = clock();
            legacy_gate(&tx, w, request, expected, authority, final_now, false)?;
            memory::actor_session::check_new_authority_tx(
                &tx,
                w,
                writes,
                dependencies,
                final_now.unix_s,
            )?;
            memory::actor_session::check_original_tx(&tx, w, intent, final_now.unix_s)?;
            tx.commit()?;
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let first = clock();
        legacy_gate(&tx, w, request, expected, authority, first, false)?;
        memory::actor_session::check_new_authority_tx(&tx, w, writes, dependencies, first.unix_s)?;
        memory::actor_session::check_original_tx(&tx, w, intent, first.unix_s)?;
        let (pin, result) = run()?;
        let last = clock();
        if last.unix_s < first.unix_s || last.logical_us < first.logical_us {
            return Err(Error::DeadlineExceeded);
        }
        legacy_gate(&tx, w, request, expected, authority, last, false)?;
        memory::actor_session::check_new_authority_tx(&tx, w, writes, dependencies, last.unix_s)?;
        memory::actor_session::transition_tx(&tx, w, intent, session, Some(&pin), 3, last.unix_s)?;
        let final_now = clock();
        legacy_gate(&tx, w, request, expected, authority, final_now, false)?;
        memory::actor_session::check_new_authority_tx(
            &tx,
            w,
            writes,
            dependencies,
            final_now.unix_s,
        )?;
        memory::actor_session::check_original_tx(&tx, w, intent, final_now.unix_s)?;
        tx.commit()?;
        Ok((pin, result))
    }
    /// Completed original-ID reconciliation only. Requires full completed Store
    /// custody before any private command/preparation is returned. No attempt token.
    pub fn work_memory_completed(
        &mut self,
        w: &Witness,
        request: &str,
        expected: &Value,
        authority: bool,
        clock: impl Fn() -> WorkClock,
    ) -> Result<memory::CompletedEpoch> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let first = clock();
        let (epoch, binding) = completed_tx(&tx, w, request, expected, authority, first)?;
        let intent: Intent = serde_json::from_value(binding["intent"].clone())?;
        let last = clock();
        if last.unix_s < first.unix_s || last.logical_us < first.logical_us {
            return Err(Error::DeadlineExceeded);
        }
        legacy_gate(&tx, w, request, expected, authority, last, true)?;
        memory::actor_session::check_original_tx(&tx, w, &intent, last.unix_s)?;
        audit(
            &tx,
            json!({"method":"work.memory.completed","request":request,"outcome":"authorized"}),
        )?;
        let final_now = clock();
        legacy_gate(&tx, w, request, expected, authority, final_now, true)?;
        original(&tx, w, &binding, final_now, MemoryFinish::Reconciled)?;
        tx.commit()?;
        Ok(epoch)
    }
    /// Check only metadata/current route and Query + exact proposed Write grants.
    /// Must precede every private history/capsule/WAL read by an executor.
    #[allow(clippy::too_many_arguments)]
    pub fn work_memory_check(
        &mut self,
        w: &Witness,
        request: &str,
        expected: &Value,
        writes: &[ActorWrite],
        additions: &[SourceBinding],
        authority: bool,
        clock: impl Fn() -> WorkClock,
    ) -> Result<()> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        legacy_gate(&tx, w, request, expected, authority, clock(), false)?;
        memory::actor_session::check_new_authority_tx(&tx, w, writes, additions, clock().unix_s)?;
        let final_now = clock();
        legacy_gate(&tx, w, request, expected, authority, final_now, false)?;
        memory::actor_session::check_new_authority_tx(&tx, w, writes, additions, final_now.unix_s)?;
        tx.commit()?;
        Ok(())
    }
    /// One writer commits immutable exact binding, unique claim, actor admission,
    /// assignment and audits. Assigned/attempted legacy work can never be adopted.
    #[allow(clippy::too_many_arguments)]
    pub fn work_memory_admit(
        &mut self,
        w: &Witness,
        request: &str,
        expected: &Value,
        intent: &Intent,
        session: &ActorSession,
        command: &[u8],
        writes: &[ActorWrite],
        imported: &[Record],
        dependencies: &[SourceBinding],
        authority: bool,
        clock: impl Fn() -> WorkClock,
    ) -> Result<(MemoryAttempt, Vec<WriteReceipt>)> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let first = clock();
        let (item, link) = legacy_gate(&tx, w, request, expected, authority, first, false)?;
        if item.state != "claimed" || item.attempted || intent.id != request {
            return Err(Error::Denied);
        }
        let binding = serde_json::to_string(
            &json!({"request":expected,"link":link,"witness":WitnessPin::of(w),"intent":intent,"session":session,"writes":writes,"dependencies":dependencies}),
        )?;
        one(tx.execute(
            "INSERT INTO work_memory_attempts_v1 VALUES(?1,?2,?3,?4)",
            params![request, w.target, intent.id, binding],
        )?)?;
        let receipts = memory::actor_session::admit_records_tx(
            &tx,
            w,
            intent,
            session,
            command,
            writes,
            imported,
            dependencies,
            first.unix_s,
        )?;
        let last = clock();
        if last.unix_s < first.unix_s || last.logical_us < first.logical_us {
            return Err(Error::DeadlineExceeded);
        }
        let (_, current) = legacy_gate(&tx, w, request, expected, authority, last, false)?;
        if current != link {
            return Err(Error::Denied);
        }
        memory::actor_session::check_new_authority_tx(&tx, w, writes, dependencies, last.unix_s)?;
        one(tx.execute("UPDATE work_router_items SET state='assigned',attempted=1 WHERE role='executor' AND request=?1 AND state='claimed' AND attempted=0",[request])?)?;
        audit(
            &tx,
            json!({"method":"work.memory.admit","request":request,"target":w.target,"outcome":"admitted"}),
        )?;
        let final_now = clock();
        legacy_gate(&tx, w, request, expected, authority, final_now, false)?;
        memory::actor_session::check_new_authority_tx(
            &tx,
            w,
            writes,
            dependencies,
            final_now.unix_s,
        )?;
        memory::actor_session::check_original_tx(&tx, w, intent, final_now.unix_s)?;
        tx.commit()?;
        Ok((
            MemoryAttempt {
                request: request.into(),
                binding,
            },
            receipts,
        ))
    }
    /// Consume before preparation/WAL/guest entry. Retried or uncertain attempts
    /// never mint another capability, even when no WAL was created.
    pub fn work_memory_consume(
        &mut self,
        attempt: MemoryAttempt,
        w: &Witness,
        expected: &Value,
        authority: bool,
        clock: impl Fn() -> WorkClock,
    ) -> Result<MemoryExecution> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (_, link) = legacy_gate(
            &tx,
            w,
            &attempt.request,
            expected,
            authority,
            clock(),
            false,
        )?;
        let retained: String = tx.query_row(
            "SELECT body FROM work_memory_attempts_v1 WHERE request=?1",
            [&attempt.request],
            |r| r.get(0),
        )?;
        let value: Value = serde_json::from_str(&retained)?;
        if retained != attempt.binding
            || value["link"] != serde_json::to_value(link)?
            || value["witness"] != serde_json::to_value(WitnessPin::of(w))?
        {
            return Err(Error::Denied);
        }
        let intent: Intent = serde_json::from_value(value["intent"].clone())?;
        memory::actor_session::check_original_tx(&tx, w, &intent, clock().unix_s)?;
        one(tx.execute(
            "INSERT INTO work_memory_consumed_v1 VALUES(?1)",
            [&attempt.request],
        )?)?;
        audit(
            &tx,
            json!({"method":"work.memory.consume","request":attempt.request,"outcome":"consumed"}),
        )?;
        let final_now = clock();
        legacy_gate(
            &tx,
            w,
            &attempt.request,
            expected,
            authority,
            final_now,
            false,
        )?;
        original(&tx, w, &value, final_now, MemoryFinish::Executed)?;
        tx.commit()?;
        Ok(MemoryExecution { attempt })
    }
}
