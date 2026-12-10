//! Executor assignment, completion, and custody inspection.
use super::*;

impl Store {
    // ------------------------------------------------------------- executor
    /// Authority checked BEFORE executor entry: ACTIVE link, retained pinned
    /// consumer Witness under current Authority, and current peering disclosure
    /// authority for the inbound route. Returns the exact `intent.assign` payload
    /// (the retained request) for ordinary granted event delivery to the exact
    /// consumer. Idempotent while assigned (at-least-once delivery).
    pub fn work_router_assign(
        &mut self,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Value> {
        self.work_router_assign_inner(None, request, authority_current, |_| Ok(*now))
    }

    /// Adapter-bound assignment: authenticate the receiving consumer BEFORE
    /// releasing payload bytes or mutating the item. This narrow adapter path
    /// intentionally refuses private work pending transport/epoch qualification.
    pub fn work_router_assign_for(
        &mut self,
        consumer: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Value> {
        self.work_router_assign_for_sampled(consumer, request, authority_current, || *now)
    }

    /// Assignment with trusted host time sampled AFTER acquiring the writer and
    /// again after authorization. The callback must be bounded and nonblocking;
    /// it must not access this Store. Returned bytes are local assignment only,
    /// not an execution claim, provider permission or transport disclosure lease.
    pub fn work_router_assign_for_sampled(
        &mut self,
        consumer: &Witness,
        request: &str,
        authority_current: bool,
        mut clock: impl FnMut() -> WorkClock,
    ) -> Result<Value> {
        self.work_router_assign_inner(Some(consumer), request, authority_current, |_| Ok(clock()))
    }

    pub(super) fn work_router_assign_inner(
        &mut self,
        consumer: Option<&Witness>,
        request: &str,
        authority_current: bool,
        observe: impl FnMut(&Transaction<'_>) -> Result<WorkClock>,
    ) -> Result<Value> {
        self.work_router_assign_inner_browser(consumer, request, authority_current, observe, None)
    }
    pub(super) fn work_router_assign_inner_browser(
        &mut self,
        consumer: Option<&Witness>,
        request: &str,
        authority_current: bool,
        mut observe: impl FnMut(&Transaction<'_>) -> Result<WorkClock>,
        mut browser_current: Option<
            &mut dyn FnMut() -> Result<coglet_runtime::browser_work::BrowserExecutionReadiness>,
        >,
    ) -> Result<Value> {
        // ONE writer owns the exact link/item, current Authority, peering and
        // assignment mutation. Separate disclosure/read transactions allow an
        // independent writer to revoke the route in the admission gap.
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
        if work_admission::retained(&tx, request)?.is_some() {
            return Err(Error::Denied);
        }
        let browser_work = browser::guard(&tx, WorkRole::Executor, request)?;
        if catalog::contains(&tx, &item.link)? && (consumer.is_none() || item.state != "claimed") {
            // Assignment is a possibly-entered effect boundary. Never hand it to
            // an executor twice, including after reopen or a lost delivery.
            return Err(Error::Denied);
        }
        if consumer.is_some() && link.private.is_some() {
            return Err(Error::Denied);
        }
        let now = observe(&tx)?;
        now.logical_us.ok_or(Error::DeadlineExceeded)?;
        if browser_work {
            let readiness = browser_current.as_mut().ok_or(Error::Unavailable)?()?;
            browser::check_readiness(&tx, WorkRole::Executor, request, &readiness, &now)?;
        }
        check_link_witness(&tx, &link, consumer, now.unix_s)?;
        if browser_local::pair(&tx, &link)?.is_none() {
            crate::peering::authorize_disclosure_in(
                &tx,
                &inbound_pin(&link, false),
                &link.recv_actor,
                link.recv_ticket.as_deref(),
                private_claim(&link).as_ref(),
                authority_current,
            )?;
        } else if !browser_work || consumer.is_none() {
            // The local exception is only for the actual browser receiver;
            // generic WorkRouter assignment must not select another trust model.
            return Err(Error::Denied);
        }
        let fresh = observe(&tx)?;
        if fresh.unix_s < now.unix_s || fresh.logical_us < now.logical_us {
            return Err(Error::DeadlineExceeded);
        }
        check_link_witness(&tx, &link, consumer, fresh.unix_s)?;
        if browser_work {
            let readiness = browser_current.as_mut().ok_or(Error::Unavailable)?()?;
            browser::check_readiness(&tx, WorkRole::Executor, request, &readiness, &fresh)?;
        }
        if item.cancel
            || !matches!(item.state.as_str(), "claimed" | "assigned")
            || fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::Denied);
        }
        // Resolve the required body before committing; no successful mutation
        // may leave its caller without a usable assignment.
        let body = item.body.ok_or(Error::Denied)?;
        let changed = tx.execute(
            "UPDATE work_router_items SET state='assigned', attempted=1 WHERE role='executor' AND request=?1",
            [request],
        )?;
        if changed != 1 {
            return Err(Error::Denied);
        }
        audit(
            &tx,
            json!({"method":"work_router.assign","request":request,"executor":link.executor,"outcome":"assigned"}),
        )?;
        tx.commit()?;
        Ok(body)
    }

    /// `intent.complete` from the authenticated retained executor consumer: the
    /// supplied Witness must equal the pinned consumer exactly (payload claims
    /// prove nothing) and pass current Authority. Terminal statuses are
    /// write-once and durable BEFORE any report; `working` only audits progress.
    pub fn work_router_complete(
        &mut self,
        w: &Witness,
        report: &Value,
        now: &WorkClock,
    ) -> Result<String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, persist) = complete_tx(&tx, w, report, now)?;
        if persist {
            tx.commit()?;
        }
        Ok(state)
    }

    /// Requests/messages awaiting driver action (assign, report dispatch).
    pub fn work_router_state(&self, role: WorkRole, request: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT state FROM work_router_items WHERE role=?1 AND request=?2",
                params![role.as_str(), request],
                |r| r.get(0),
            )
            .optional()?)
    }
    pub fn work_router_cancel_flag(&self, role: WorkRole, request: &str) -> Result<bool> {
        Ok(self
            .db
            .query_row(
                "SELECT cancel FROM work_router_items WHERE role=?1 AND request=?2",
                params![role.as_str(), request],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|c| c != 0))
    }
}
