//! Independently granted child custody (work-child-custody.md).
//! Local runtime boundaries exist; no private-data handoff/provider/Work-success API.
//! No configuration or installed serving path calls this opt-in Store API yet.
use super::*;
mod continuation;
mod current;
pub use current::MemoryChildRuntime;
mod disclosure;
pub use disclosure::MemoryChildDisclosure;
mod execution;
pub(crate) mod receipt;
pub use receipt::MemoryChildReceipt;

/// Independent trusted receiving-runtime observations. Neither epoch is derived
/// from the other or recovered from a persisted envelope.
#[derive(Clone, Copy, Default)]
pub struct MemoryChildClock {
    /// One trusted wall observation at the sole Authority/Store receiver. The
    /// existing global Unix high-water is shared by BOTH Witness validations.
    pub unix_s: Option<u64>,
    pub parent_logical_us: Option<u64>,
    pub child_logical_us: Option<u64>,
}
impl MemoryChildClock {
    fn parent(self) -> WorkClock {
        WorkClock {
            unix_s: self.unix_s,
            logical_us: self.parent_logical_us,
        }
    }
    fn child(self) -> WorkClock {
        WorkClock {
            unix_s: self.unix_s,
            logical_us: self.child_logical_us,
        }
    }
}

fn monotonic(clock: impl Fn() -> MemoryChildClock) -> impl Fn() -> MemoryChildClock {
    let high = std::cell::Cell::new(None::<MemoryChildClock>);
    move || {
        let next = clock();
        let invalid = |c: WorkClock| c.unix_s.is_none() || c.logical_us.is_none();
        let backwards =
            |a: WorkClock, b: WorkClock| a.unix_s < b.unix_s || a.logical_us < b.logical_us;
        if invalid(next.parent())
            || invalid(next.child())
            || high.get().is_some_and(|old| {
                backwards(next.parent(), old.parent()) || backwards(next.child(), old.child())
            })
        {
            return MemoryChildClock::default();
        }
        high.set(Some(next));
        next
    }
}
use crate::memory_boundary::{
    self as memory, ActorSession, ActorWrite, Intent, Record, SourceBinding, WriteReceipt,
};

const MAX_BINDING_BYTES: usize = 1024 * 1024;
const MAX_METADATA_BYTES: i64 = 128 * 1024 * 1024;

/// Immutable command-planner metadata, not authentication or execution evidence.
/// Command bytes remain owned by the runner; their digest is checked at admission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryChildPlan {
    pub child_deadline_us: u64,
    pub intent: Intent,
    pub session: ActorSession,
    pub writes: Vec<ActorWrite>,
    pub imported: Vec<Record>,
    pub dependencies: Vec<SourceBinding>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    request: Value,
    link: WorkLink,
    parent: WitnessPin,
    child: WitnessPin,
    plan: MemoryChildPlan,
}

/// New-admission custody. No loader, Clone, serde or public constructor.
/// Dropping it never authorizes another attempt under this or a replacement ID.
/// ```compile_fail
/// use coglet_hub::work_router::MemoryChildAttempt;
/// fn duplicate(a: MemoryChildAttempt) { let _ = a.clone(); }
/// ```
pub struct MemoryChildAttempt {
    request: String,
    binding: String,
}
/// Consumed original custody. Execution requires the trusted-local combined
/// writer APIs; no result accessor, receipt capability or parent success authority.
/// ```compile_fail
/// use coglet_hub::work_router::MemoryChildExecution;
/// fn reconstruct() { let _ = MemoryChildExecution {}; }
/// ```
pub struct MemoryChildExecution {
    attempt: MemoryChildAttempt,
}

/// Move-only installed child owner. Failed installation never returns it.
pub struct MemoryChildInstalled {
    execution: MemoryChildExecution,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_memory_children_v1(
        request TEXT PRIMARY KEY NOT NULL, target TEXT NOT NULL, operation TEXT NOT NULL,
        body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 1048576),
        UNIQUE(target,operation)) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS work_memory_children_u BEFORE UPDATE ON work_memory_children_v1 BEGIN SELECT RAISE(ABORT,'immutable child'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_children_d BEFORE DELETE ON work_memory_children_v1 BEGIN SELECT RAISE(ABORT,'immutable child'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_children_i BEFORE INSERT ON work_memory_children_v1 WHEN EXISTS(SELECT 1 FROM work_memory_children_v1 WHERE request=NEW.request OR (target=NEW.target AND operation=NEW.operation)) BEGIN SELECT RAISE(ABORT,'immutable child'); END;
        CREATE TABLE IF NOT EXISTS work_memory_children_consumed_v1(
        request TEXT PRIMARY KEY NOT NULL REFERENCES work_memory_children_v1(request)) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS work_memory_children_consumed_u BEFORE UPDATE ON work_memory_children_consumed_v1 BEGIN SELECT RAISE(ABORT,'immutable child consumption'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_children_consumed_d BEFORE DELETE ON work_memory_children_consumed_v1 BEGIN SELECT RAISE(ABORT,'immutable child consumption'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_children_consumed_i BEFORE INSERT ON work_memory_children_consumed_v1 WHEN EXISTS(SELECT 1 FROM work_memory_children_consumed_v1 WHERE request=NEW.request) BEGIN SELECT RAISE(ABORT,'immutable child consumption'); END;")?;
    execution::initialize(db)?;
    receipt::initialize(db)?;
    disclosure::initialize(db)?;
    Ok(())
}
fn one(n: usize) -> Result<()> {
    if n == 1 {
        Ok(())
    } else {
        Err(Error::Unavailable)
    }
}
pub(crate) fn owns(tx: &Connection, target: &str, operation: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_memory_children_v1 WHERE target=?1 AND operation=?2)",
        params![target, operation],
        |r| r.get(0),
    )?)
}
/// No successful completion can escape an unqualified child obligation. The
/// partial layer permits only honest original-ID unknown-effect termination.
pub(super) fn check_completion(tx: &Transaction<'_>, request: &str, report: &Value) -> Result<()> {
    let owned: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_memory_children_v1 WHERE request=?1)",
        [request],
        |r| r.get(0),
    )?;
    if owned
        && report["status"] != "working"
        && !(report["status"] == "failed" && report["error"]["details"]["effect"] == "unknown")
    {
        return Err(Error::Unavailable);
    }
    Ok(())
}
fn identities(parent: &Witness, child: &Witness) -> Result<()> {
    if parent.hub != child.hub
        || parent.target == child.target
        || parent.scope.actor != child.scope.actor
        || parent.scope.ticket != child.scope.ticket
    {
        return Err(Error::Denied);
    }
    Ok(())
}
fn shape(request: &Value, plan: &MemoryChildPlan) -> Result<()> {
    let id = &plan.intent.id;
    if id.len() != 32
        || !id
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        || request["request"] == *id
        || plan.intent.purpose != memory::Purpose::Query
    {
        return Err(Error::Invalid);
    }
    match request["kind"].as_str() {
        Some("ask" | "recall") if plan.writes.is_empty() => (),
        Some("remember") if plan.writes.len() == 1 => (),
        _ => return Err(Error::Invalid),
    }
    if plan.dependencies.len() > 4096 || plan.imported.len() > 4096 {
        return Err(Error::Full);
    }
    Ok(())
}
fn gate(
    tx: &Transaction<'_>,
    parent: &Witness,
    child: &Witness,
    request: &Value,
    authority: bool,
    now: MemoryChildClock,
) -> Result<(Item, WorkLink)> {
    identities(parent, child)?;
    let id = field(request, "request")?;
    let result = memory_executor::gate(tx, parent, id, request, authority, now.parent(), false)?;
    check_witness(tx, &WitnessPin::of(child), Some(child), now.unix_s)?;
    Ok(result)
}
fn retained(
    tx: &Transaction<'_>,
    parent: &Witness,
    child: &Witness,
    request: &Value,
    authority: bool,
    now: MemoryChildClock,
) -> Result<(String, Binding)> {
    let (_, link) = gate(tx, parent, child, request, authority, now)?;
    let body: String = tx.query_row("SELECT body FROM work_memory_children_v1 WHERE request=?1 AND target=?2 AND length(CAST(body AS BLOB))<=?3", params![field(request,"request")?,child.target,MAX_BINDING_BYTES as i64], |r|r.get(0)).optional()?.ok_or(Error::Denied)?;
    let binding: Binding = serde_json::from_str(&body)?;
    if binding.request != *request
        || binding.link != link
        || binding.parent != WitnessPin::of(parent)
        || binding.child != WitnessPin::of(child)
    {
        return Err(Error::Denied);
    }
    shape(request, &binding.plan)?;
    execution::clocks(tx, request, &binding.plan, now, false)?;
    memory::actor_session::check_original_tx(tx, child, &binding.plan.intent, now.unix_s)?;
    memory::actor_session::check_new_authority_tx(
        tx,
        child,
        &binding.plan.writes,
        &binding.plan.dependencies,
        now.unix_s,
    )?;
    Ok((body, binding))
}
impl Store {
    /// Bind parent custody and independently granted child actor admission in ONE
    /// writer. No command can adopt an existing actor intent or uncertain session.
    /// This admission itself never installs/steps a guest or exports data.
    #[allow(clippy::too_many_arguments)]
    pub fn work_child_memory_admit(
        &mut self,
        parent: &Witness,
        child: &Witness,
        request: &Value,
        plan: &MemoryChildPlan,
        command: &[u8],
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
    ) -> Result<(MemoryChildAttempt, Vec<WriteReceipt>)> {
        shape(request, plan)?;
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (attempt, receipts) = admit_tx(
            &tx, parent, child, request, plan, command, authority, &clock,
        )?;
        tx.commit()?;
        Ok((attempt, receipts))
    }
    /// Current metadata-only check; never returns private bytes or reusable grant.
    pub fn work_child_memory_check(
        &mut self,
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
        retained(&tx, parent, child, request, authority, clock())?;
        audit(
            &tx,
            json!({"method":"work.child.memory.check","request":field(request,"request")?,"outcome":"authorized"}),
        )?;
        retained(&tx, parent, child, request, authority, clock())?;
        tx.commit()?;
        Ok(())
    }
    /// Consume exactly once. Failure/drop never mints another live capability.
    /// Possession alone permits no I/O; combined runtime boundaries reauthorize it.
    pub fn work_child_memory_consume(
        &mut self,
        attempt: MemoryChildAttempt,
        parent: &Witness,
        child: &Witness,
        request: &Value,
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
    ) -> Result<MemoryChildExecution> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (body, _) = retained(&tx, parent, child, request, authority, clock())?;
        if attempt.request != field(request, "request")? || attempt.binding != body {
            return Err(Error::Denied);
        }
        one(tx.execute(
            "INSERT INTO work_memory_children_consumed_v1 VALUES(?1)",
            [&attempt.request],
        )?)?;
        audit(
            &tx,
            json!({"method":"work.child.memory.consume","request":attempt.request,"outcome":"consumed"}),
        )?;
        retained(&tx, parent, child, request, authority, clock())?;
        tx.commit()?;
        Ok(MemoryChildExecution { attempt })
    }
}
#[allow(clippy::too_many_arguments)]
fn admit_tx(
    tx: &Transaction<'_>,
    parent: &Witness,
    child: &Witness,
    request: &Value,
    plan: &MemoryChildPlan,
    command: &[u8],
    authority: bool,
    clock: &impl Fn() -> MemoryChildClock,
) -> Result<(MemoryChildAttempt, Vec<WriteReceipt>)> {
    disclosure::refuse_destination(tx, &child.target)?;
    shape(request, plan)?;
    let first = clock();
    let (item, link) = gate(tx, parent, child, request, authority, first)?;
    if item.state != "claimed" || item.attempted {
        return Err(Error::Denied);
    }
    let id = field(request, "request")?;
    // No retry/adoption of an independently admitted original child command.
    let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM scoped_memory_intents WHERE target=?1 AND key=?2) OR EXISTS(SELECT 1 FROM work_memory_attempts_v1 WHERE target=?1 AND operation=?2)", params![child.target,plan.intent.id], |r|r.get(0))?;
    if exists {
        return Err(Error::Denied);
    }
    let binding = serde_json::to_string(&Binding {
        request: request.clone(),
        link,
        parent: WitnessPin::of(parent),
        child: WitnessPin::of(child),
        plan: plan.clone(),
    })?;
    if binding.len() > MAX_BINDING_BYTES {
        return Err(Error::Full);
    }
    let (count, bytes): (i64, i64) = tx.query_row(
        "SELECT COUNT(*),COALESCE(SUM(length(CAST(body AS BLOB))),0) FROM work_memory_children_v1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if count >= MAX_ITEMS || bytes < 0 || bytes > MAX_METADATA_BYTES - binding.len() as i64 {
        return Err(Error::Full);
    }
    one(tx.execute(
        "INSERT INTO work_memory_children_v1 VALUES(?1,?2,?3,?4)",
        params![id, child.target, plan.intent.id, binding],
    )?)?;
    execution::clocks(tx, request, plan, first, true)?;
    let receipts = memory::actor_session::admit_records_tx(
        tx,
        child,
        &plan.intent,
        &plan.session,
        command,
        &plan.writes,
        &plan.imported,
        &plan.dependencies,
        first.unix_s,
    )?;
    one(tx.execute("UPDATE work_router_items SET state='assigned',attempted=1 WHERE role='executor' AND request=?1 AND state='claimed' AND attempted=0",[id])?)?;
    audit(
        tx,
        json!({"method":"work.child.memory.admit","request":id,"target":child.target,"operation_id":plan.intent.id,"outcome":"admitted"}),
    )?;
    retained(tx, parent, child, request, authority, clock())?;
    Ok((
        MemoryChildAttempt {
            request: id.into(),
            binding,
        },
        receipts,
    ))
}
