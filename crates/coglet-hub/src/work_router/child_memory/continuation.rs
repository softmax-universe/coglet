//! Completed history and NEW child admission share one writer. No public loader.
use super::*;
use memory::{CompletedEpoch, SessionRequest};

#[allow(clippy::too_many_arguments)]
fn fresh_parent(
    tx: &Transaction<'_>,
    parent: &Witness,
    child: &Witness,
    request: &Value,
    fence: &SessionRequest,
    child_deadline_us: u64,
    authority: bool,
    now: MemoryChildClock,
) -> Result<()> {
    disclosure::refuse_destination(tx, &child.target)?;
    let (item, _) = gate(tx, parent, child, request, authority, now)?;
    if item.state != "claimed"
        || item.attempted
        || now.child_logical_us.is_none_or(|n| n >= child_deadline_us)
        || now.unix_s.is_none_or(|n| n >= fence.deadline_unix_s)
        || request["request"] == fence.id
        || !matches!(
            request["kind"].as_str(),
            Some("ask" | "recall" | "remember")
        )
        || match request["kind"].as_str() {
            Some("remember") => {
                fence.additions.len() != 1 || fence.additions[0].target != child.target
            }
            _ => !fence.additions.is_empty(),
        }
    {
        return Err(Error::Denied);
    }
    Ok(())
}

impl Store {
    /// Validate completed original history, derive a NEW remember/recall/ask memory
    /// command locally and admit it atomically under both current Witnesses.
    /// Unlike old-command reconciliation, historical deadlines/grants are only
    /// integrity evidence. The NEW parent and child authorize the complete union.
    /// No pending/begun/uncertain predecessor, old ID or export is allowed.
    /// A remember admits exactly one new actor write with its own current grant;
    /// its source is authorized in the full Query union BEFORE loading history.
    ///
    /// # Safety
    /// The reviewed local runner must verify every historical completed WAL and
    /// lineage under its protected root, preserve every old byte, and derive only
    /// the exact new command from the final verified files. The callback must not
    /// reenter Store/Authority, perform effects/network/provider I/O or disclose or
    /// retain history except in the derived plan consumed by this operation. Its
    /// captured plan may be used ONLY after this method commits successfully.
    /// The callback must invoke the supplied same-writer current-authority/time
    /// check before each private read/mount/replay and after blocking work. Only
    /// that supplied check may enter the existing transaction; no Store reentry.
    /// A failed callback/final check returns no attempt and authorizes no effect.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn work_child_memory_continue(
        &mut self,
        parent: &Witness,
        child: &Witness,
        request: &Value,
        fence: &SessionRequest,
        writes: &[ActorWrite],
        child_deadline_us: u64,
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
        derive: impl FnOnce(
            &[CompletedEpoch],
            &dyn Fn() -> Result<()>,
        ) -> Result<(MemoryChildPlan, Vec<u8>)>,
    ) -> Result<(MemoryChildAttempt, Vec<WriteReceipt>)> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Proposed metadata is fixed before any historical private read. Query
        // over the complete proposed union never stands in for current Write.
        if (request["kind"] == "remember" && writes.len() != 1)
            || (request["kind"] != "remember" && !writes.is_empty())
            || fence.additions
                != writes
                    .iter()
                    .map(|w| w.record.source.clone())
                    .collect::<Vec<_>>()
        {
            return Err(Error::Denied);
        }
        let check_writes = |now| -> Result<()> {
            for write in writes {
                memory::actor_write::authorize_in(&tx, child, write, now)?;
            }
            Ok(())
        };
        let first = clock();
        fresh_parent(
            &tx,
            parent,
            child,
            request,
            fence,
            child_deadline_us,
            authority,
            first,
        )?;
        check_writes(first.unix_s)?;
        let history = memory::actor_session::combined_history_tx(&tx, child, fence, first.unix_s)?;
        let check = || {
            let sample = clock();
            fresh_parent(
                &tx,
                parent,
                child,
                request,
                fence,
                child_deadline_us,
                authority,
                sample,
            )?;
            check_writes(sample.unix_s)?;
            memory::actor_session::combined_check_tx(&tx, child, fence, sample.unix_s)
        };
        check()?;
        let (plan, command) = derive(&history, &check)?;
        check()?;
        if plan.child_deadline_us != child_deadline_us
            || plan.intent.id != fence.id
            || plan.intent.deadline_unix_s != fence.deadline_unix_s
            || plan.session.epoch != fence.head.epoch + 1
            || plan.session.parent.as_ref() != Some(&fence.head.pin)
            || match request["kind"].as_str() {
                Some("remember") => {
                    plan.writes.len() != 1
                        || fence.additions
                            != plan
                                .writes
                                .iter()
                                .map(|w| w.record.source.clone())
                                .collect::<Vec<_>>()
                }
                _ => !plan.writes.is_empty(),
            }
            || plan.writes != writes
            || !plan.imported.is_empty()
        {
            return Err(Error::Denied);
        }
        fresh_parent(
            &tx,
            parent,
            child,
            request,
            fence,
            child_deadline_us,
            authority,
            clock(),
        )?;
        // Admission rechecks current full union, fresh ID, exact original head
        // CAS and NEW authority. Its clock samples share the planner high-water;
        // there is no committed check/load/admit gap and no planning-only lease.
        let result = admit_tx(
            &tx, parent, child, request, &plan, &command, authority, &clock,
        )?;
        tx.commit()?;
        Ok(result)
    }
}
