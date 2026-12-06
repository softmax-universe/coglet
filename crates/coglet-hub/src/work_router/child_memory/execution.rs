//! Trusted-local child runtime boundaries. No provider, result export or parent
//! success API. Callbacks must not reenter Store/Authority or perform network I/O.
use super::*;
use memory::RuntimePin;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_memory_child_clocks_v1(
        request TEXT PRIMARY KEY NOT NULL REFERENCES work_memory_children_v1(request),
        pu TEXT NOT NULL CHECK(length(pu)=16 AND pu NOT GLOB '*[^0-9a-f]*'),
        pl TEXT NOT NULL CHECK(length(pl)=16 AND pl NOT GLOB '*[^0-9a-f]*'),
        cu TEXT NOT NULL CHECK(length(cu)=16 AND cu NOT GLOB '*[^0-9a-f]*'),
        cl TEXT NOT NULL CHECK(length(cl)=16 AND cl NOT GLOB '*[^0-9a-f]*')) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_clocks_i BEFORE INSERT ON work_memory_child_clocks_v1 WHEN EXISTS(SELECT 1 FROM work_memory_child_clocks_v1 WHERE request=NEW.request) BEGIN SELECT RAISE(ABORT,'retained child clock'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_clocks_d BEFORE DELETE ON work_memory_child_clocks_v1 BEGIN SELECT RAISE(ABORT,'retained child clock'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_clocks_u BEFORE UPDATE ON work_memory_child_clocks_v1 WHEN NEW.request!=OLD.request OR NEW.pu<OLD.pu OR NEW.pl<OLD.pl OR NEW.cu<OLD.cu OR NEW.cl<OLD.cl BEGIN SELECT RAISE(ABORT,'child clock rollback'); END;")?;
    Ok(())
}

pub(super) fn clocks(
    tx: &Transaction<'_>,
    request: &Value,
    plan: &MemoryChildPlan,
    now: MemoryChildClock,
    new: bool,
) -> Result<()> {
    let pu = now.unix_s.ok_or(Error::DeadlineExceeded)?;
    let pl = now.parent_logical_us.ok_or(Error::DeadlineExceeded)?;
    let cu = now.unix_s.ok_or(Error::DeadlineExceeded)?;
    let cl = now.child_logical_us.ok_or(Error::DeadlineExceeded)?;
    if cl >= plan.child_deadline_us
        || cu >= plan.intent.deadline_unix_s
        || pl
            >= load_item(tx, WorkRole::Executor, field(request, "request")?)?
                .ok_or(Error::Denied)?
                .local_deadline
    {
        return Err(Error::DeadlineExceeded);
    }
    let id = field(request, "request")?;
    let v = [pu, pl, cu, cl].map(|n| format!("{n:016x}"));
    if new {
        one(tx.execute(
            "INSERT INTO work_memory_child_clocks_v1 VALUES(?1,?2,?3,?4,?5)",
            params![id, v[0], v[1], v[2], v[3]],
        )?)?;
    } else {
        one(tx.execute("UPDATE work_memory_child_clocks_v1 SET pu=?2,pl=?3,cu=?4,cl=?5 WHERE request=?1 AND pu<=?2 AND pl<=?3 AND cu<=?4 AND cl<=?5", params![id,v[0],v[1],v[2],v[3]])?)?;
    }
    Ok(())
}

fn live(
    tx: &Transaction<'_>,
    execution: &MemoryChildExecution,
    parent: &Witness,
    child: &Witness,
    request: &Value,
    authority: bool,
    now: MemoryChildClock,
) -> Result<Binding> {
    let (body, binding) = retained(tx, parent, child, request, authority, now)?;
    let consumed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_memory_children_consumed_v1 WHERE request=?1)",
        [&execution.attempt.request],
        |r| r.get(0),
    )?;
    if !consumed
        || execution.attempt.binding != body
        || execution.attempt.request != field(request, "request")?
    {
        return Err(Error::Denied);
    }
    Ok(binding)
}

pub(super) fn phase(
    tx: &Transaction<'_>,
    child: &Witness,
    plan: &MemoryChildPlan,
    expected: i64,
) -> Result<()> {
    if plan.session.epoch > memory::MAX_EPOCHS {
        return Err(Error::Invalid);
    }
    let (count, last): (i64, i64) = if plan.session.epoch == 0 {
        tx.query_row("SELECT COUNT(*), COALESCE(MAX(sequence),-1) FROM scoped_memory_runtime WHERE target=?1", [&child.target], |r| Ok((r.get(0)?,r.get(1)?)))?
    } else {
        tx.query_row("SELECT COUNT(*), COALESCE(MAX(sequence),-1) FROM scoped_memory_epochs WHERE target=?1 AND epoch=?2", params![child.target,plan.session.epoch as i64], |r| Ok((r.get(0)?,r.get(1)?)))?
    };
    if count != expected + 1 || last != expected {
        return Err(Error::Denied);
    }
    Ok(())
}

impl Store {
    /// Retain preparation and open/install the original child runtime under BOTH
    /// independently current Witnesses and one sole-Store writer. No loaded bytes
    /// escape this callback; its side effects remain uncertain on final refusal.
    ///
    /// # Safety
    /// Trusted embedding only: callback must exclusively open/observe this exact
    /// child's protected runtime reservation, retain its WAL owner on return, and
    /// verify the installed pin equals the bound reservation. Never reenter Store
    /// or Authority, disclose private bytes, call providers, or perform other effects.
    /// Invoke the supplied same-writer check before private observation and after
    /// blocking preparation; it is the only permitted transaction reentry.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn work_child_memory_install(
        &mut self,
        execution: MemoryChildExecution,
        parent: &Witness,
        child: &Witness,
        request: &Value,
        prepared: &[u8],
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
        install: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<()>,
    ) -> Result<MemoryChildInstalled> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let binding = live(&tx, &execution, parent, child, request, authority, clock())?;
        phase(&tx, child, &binding.plan, 0)?;
        memory::replay_capsules::prepare_tx(
            &tx,
            child,
            &binding.plan.intent,
            &binding.plan.session.runtime.configuration,
            prepared,
            clock().unix_s,
        )?;
        live(&tx, &execution, parent, child, request, authority, clock())?;
        clocks(&tx, request, &binding.plan, clock(), false)?;
        let check = || {
            live(&tx, &execution, parent, child, request, authority, clock())?;
            phase(&tx, child, &binding.plan, 0)
        };
        check()?;
        install(&check)?;
        check()?;
        live(&tx, &execution, parent, child, request, authority, clock())?;
        memory::actor_session::transition_tx(
            &tx,
            child,
            &binding.plan.intent,
            &binding.plan.session,
            None,
            1,
            clock().unix_s,
        )?;
        live(&tx, &execution, parent, child, request, authority, clock())?;
        clocks(&tx, request, &binding.plan, clock(), false)?;
        tx.commit()?;
        Ok(MemoryChildInstalled { execution })
    }

    /// Commit unresolved begin first, then hold both authorities under the SAME
    /// writer through the one actual compiled step, WAL verification and completion.
    /// Atomically retains original completion evidence, never parent Work success
    /// or current native-runtime/provider/publication authority.
    ///
    /// # Safety
    /// Trusted embedding must own the exact installed child WAL and execute its
    /// reviewed command once. Callback must validate committed/no-external-effects
    /// guest output, replay the complete WAL with the approved compiled engine and
    /// return its observed final pin, exact completed RuntimeService and permanent
    /// protected-root custody K. The original service/root must remain exclusive;
    /// no replacement service or released/reacquired namespace. No Store or
    /// Authority reentry, network/provider I/O or private result export is permitted.
    /// Invoke the supplied same-writer check after every blocking preparation and
    /// immediately before guest execution, replay or private observation. A check
    /// is not an authorization lease. Failure leaves the original begin unresolved.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn work_child_memory_run<K>(
        &mut self,
        installed: MemoryChildInstalled,
        parent: &Witness,
        child: &Witness,
        request: &Value,
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
        run: impl FnOnce(
            &dyn Fn() -> Result<()>,
        ) -> Result<(RuntimePin, coglet_runtime::RuntimeService, K)>,
    ) -> Result<MemoryChildRuntime<K>> {
        let execution = installed.execution;
        let clock = monotonic(clock);
        {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let binding = live(&tx, &execution, parent, child, request, authority, clock())?;
            phase(&tx, child, &binding.plan, 1)?;
            memory::actor_session::transition_tx(
                &tx,
                child,
                &binding.plan.intent,
                &binding.plan.session,
                None,
                2,
                clock().unix_s,
            )?;
            live(&tx, &execution, parent, child, request, authority, clock())?;
            clocks(&tx, request, &binding.plan, clock(), false)?;
            tx.commit()?;
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let binding = live(&tx, &execution, parent, child, request, authority, clock())?;
        clocks(&tx, request, &binding.plan, clock(), false)?;
        phase(&tx, child, &binding.plan, 2)?;
        let check = || {
            live(&tx, &execution, parent, child, request, authority, clock())?;
            phase(&tx, child, &binding.plan, 2)
        };
        check()?;
        let (pin, service, custody) = run(&check)?;
        check()?;
        live(&tx, &execution, parent, child, request, authority, clock())?;
        memory::actor_session::transition_tx(
            &tx,
            child,
            &binding.plan.intent,
            &binding.plan.session,
            Some(&pin),
            3,
            clock().unix_s,
        )?;
        // Validate original command/preparation and final reservation together.
        let completed = memory::actor_session::completed_original_tx(
            &tx,
            child,
            &binding.plan.intent,
            clock().unix_s,
        )?;
        if completed.session() != &binding.plan.session || completed.final_pin() != &pin {
            return Err(Error::Denied);
        }
        super::receipt::record_in(&tx, &execution, &completed)?;
        let owner = super::current::finish_in(
            &tx, service, custody, &completed, parent, child, request, authority, &clock,
        )?;
        audit(
            &tx,
            json!({"method":"work.child.memory.runtime","request":execution.attempt.request,"target":child.target,"operation_id":binding.plan.intent.id,"outcome":"completed-locally"}),
        )?;
        live(&tx, &execution, parent, child, request, authority, clock())?;
        clocks(&tx, request, &binding.plan, clock(), false)?;
        tx.commit()?;
        Ok(owner)
    }
}
