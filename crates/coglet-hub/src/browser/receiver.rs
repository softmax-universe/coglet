//! Local installed receiver joins. These are queue-admission boundaries, not
//! browser effects, provider publication, or transport acknowledgements.
//!
//! The composition owner authenticates and owns both runtime sessions. It retains
//! the original event envelope (including source sequence and correlation) before
//! calling these methods. No method constructs enrollment or private consent.
//! SQL custody is held through the actual receiver WAL admission. If the later
//! acknowledgement commit fails, recovery imports the receiver's opaque receipt;
//! it MUST NOT allocate a new event or redispatch the guest.
use super::*;
use coglet_runtime::browser_work::{
    BrowserAssignmentReceipt, BrowserRegistration, BrowserReportReceipt,
};
use coglet_runtime::{RuntimeService, SurfaceSession};

impl Store {
    /// Join an ordinary assignment already released by `work_browser_assign_for`
    /// to the actual consumer receiver. An arbitrary payload cannot replace the
    /// original Store request. Current independent execution consent, registration,
    /// operation grants, origin policy and runtime epochs are checked by the
    /// receiver again while the original Store writer remains held.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_receive_assignment(
        &mut self,
        witness: &Witness,
        registration: &BrowserRegistration,
        runtime: &mut RuntimeService,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        event: &Value,
        mut clock: impl FnMut() -> WorkClock,
    ) -> Result<BrowserAssignmentReceipt> {
        self.work_browser_receive_assignment_inner(
            witness,
            registration,
            runtime,
            router,
            browser,
            event,
            |_| AdapterNow {
                adapter_us: None,
                work: clock(),
            },
            false,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::work_router) fn work_browser_receive_assignment_inner(
        &mut self,
        witness: &Witness,
        registration: &BrowserRegistration,
        runtime: &mut RuntimeService,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        event: &Value,
        mut clock: impl FnMut(&RuntimeService) -> AdapterNow,
        retained: bool,
    ) -> Result<BrowserAssignmentReceipt> {
        let request = field(&event["payload"], "request")?;
        let (receipt, admitted_clock) = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
            let pin: String = tx
                .query_row(
                    "SELECT body FROM work_browser_origin_pins WHERE link=?1 AND request=?2",
                    params![item.link, request],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(Error::Denied)?;
            let pin: Value = serde_json::from_str(&pin)?;
            let now = clock(runtime).work;
            check_link_witness(&tx, &link, Some(witness), now.unix_s)?;
            if !browser::guard(&tx, WorkRole::Executor, request)?
                || item.cancel
                || item.state != "assigned"
                || item.terminal.is_some()
                || item.body.as_ref() != Some(&event["payload"])
                || event["source"] != router.surface()
                || event["kind"] != "intent.assign"
                || pin["correlation"].as_str().is_none()
                || event["correlation_id"] != pin["correlation"]
            {
                return Err(Error::Denied);
            }
            let time = now.logical_us.ok_or(Error::DeadlineExceeded)?;
            if time >= item.local_deadline {
                return Err(Error::DeadlineExceeded);
            }
            let ready = runtime
                .browser_execution_readiness(registration, router, browser, time)
                .map_err(|_| Error::Denied)?;
            browser::check_readiness(&tx, WorkRole::Executor, request, &ready, &now)?;
            let sample = clock(runtime);
            let fresh = sample.work;
            if retained {
                super::browser_delivery::check_in(
                    &tx,
                    WorkRole::Executor,
                    request,
                    router,
                    event,
                    witness,
                    sample.adapter_us.ok_or(Error::DeadlineExceeded)?,
                )?;
            }
            if fresh.unix_s < now.unix_s || fresh.logical_us < now.logical_us {
                return Err(Error::DeadlineExceeded);
            }
            check_link_witness(&tx, &link, Some(witness), fresh.unix_s)?;
            let time = fresh.logical_us.ok_or(Error::DeadlineExceeded)?;
            if time >= item.local_deadline {
                return Err(Error::DeadlineExceeded);
            }
            runtime
                .admit_browser_work(registration, router, browser, event, time)
                .map_err(|_| Error::Denied)?;
            let receipt = runtime
                .browser_assignment_receipt(request)
                .map_err(|_| Error::Unavailable)?;
            if receipt.event_sha256()
                != coglet_runtime::digest(&coglet_runtime::cbor(event).map_err(|_| Error::Invalid)?)
            {
                // Runtime exact-ID retries return historical metadata. They
                // cannot bless a replacement event sequence/envelope as a new
                // delivery, even when the request tuple and correlation agree.
                return Err(Error::Denied);
            }
            // Retain the authorization clock high-water used for the external
            // WAL admission. A failed commit is reconciliation-only: the actual
            // receiver receipt, not a retransmission, resolves that uncertainty.
            tx.commit()?;
            (receipt, fresh)
        };
        self.work_browser_ack_assignment_data(
            witness,
            &serde_json::to_value(&receipt)?,
            // Sampled inside the canonical ACK writer, after any lock wait.
            || {
                let ack_clock = clock(runtime).work;
                if ack_clock.unix_s < admitted_clock.unix_s
                    || ack_clock.logical_us < admitted_clock.logical_us
                {
                    return Err(Error::DeadlineExceeded);
                }
                Ok(ack_clock)
            },
            retained,
        )?;
        Ok(receipt)
    }

    /// Original report only, under the same current Store/runtime writer used
    /// for report publication. `event` supplies the retained transport envelope,
    /// NOT a result: its payload must equal the actual immutable Store report.
    /// The origin runtime independently matches the original action/correlation,
    /// binding, speech epoch and current receiver grants before queue admission.
    /// `clock` samples the executor/Store mapping; `origin_clock` independently
    /// samples the receiving runtime's OWN established mapping. They must never
    /// be substituted for one another, even on the same host. Native callers use
    /// each service's `supervised_clock_mapping`; fixture clocks prove only the
    /// explicitly selected fixture path.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_receive_report(
        &mut self,
        witness: &Witness,
        request: &str,
        executor: &RuntimeService,
        registration: &BrowserRegistration,
        executor_router: &SurfaceSession,
        browser: &SurfaceSession,
        origin: &mut RuntimeService,
        origin_router: &SurfaceSession,
        event: &Value,
        mut clock: impl FnMut() -> WorkClock,
        mut origin_clock: impl FnMut() -> Result<u64>,
    ) -> Result<BrowserReportReceipt> {
        self.work_browser_receive_report_inner(
            witness,
            request,
            executor,
            registration,
            executor_router,
            browser,
            origin,
            origin_router,
            event,
            || AdapterNow {
                adapter_us: None,
                work: clock(),
            },
            |_| origin_clock(),
            false,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::work_router) fn work_browser_receive_report_inner(
        &mut self,
        witness: &Witness,
        request: &str,
        executor: &RuntimeService,
        registration: &BrowserRegistration,
        executor_router: &SurfaceSession,
        browser: &SurfaceSession,
        origin: &mut RuntimeService,
        origin_router: &SurfaceSession,
        event: &Value,
        mut clock: impl FnMut() -> AdapterNow,
        mut origin_clock: impl FnMut(&RuntimeService) -> Result<u64>,
        retained: bool,
    ) -> Result<BrowserReportReceipt> {
        let observed = std::cell::Cell::new(None);
        let adapter_time = std::cell::Cell::new(None);
        let receipt = self.work_browser_poll_report_inner(
            witness,
            request,
            || {
                let sample = clock();
                adapter_time.set(sample.adapter_us);
                let now = sample.work;
                let time = now.logical_us.ok_or(Error::DeadlineExceeded)?;
                let ready = executor
                    .browser_work_readiness(registration, executor_router, browser, request, time)
                    .map_err(|_| Error::Denied)?;
                observed.set(Some(now));
                Ok((now, ready))
            },
            |tx, report| {
                if retained {
                    super::browser_delivery::check_in(
                        tx,
                        WorkRole::Origin,
                        request,
                        origin_router,
                        event,
                        witness,
                        adapter_time.get().ok_or(Error::DeadlineExceeded)?,
                    )?;
                }
                if event["payload"] != *report
                    || event["kind"] != "intent.report"
                    || event["source"] != origin_router.surface()
                {
                    return Err(Error::Denied);
                }
                origin
                    .admit_browser_report(origin_router, event, origin_clock(origin)?)
                    .map_err(|_| Error::Denied)
            },
        )??;
        let admitted_clock = observed.get().ok_or(Error::Unavailable)?;
        self.work_browser_ack_report_data(
            witness,
            &serde_json::to_value(&receipt)?,
            // Sampled inside the canonical ACK writer, after any lock wait.
            || {
                let ack_clock = clock().work;
                if ack_clock.unix_s < admitted_clock.unix_s
                    || ack_clock.logical_us < admitted_clock.logical_us
                {
                    return Err(Error::DeadlineExceeded);
                }
                Ok(ack_clock)
            },
            retained,
        )?;
        Ok(receipt)
    }

    /// Historical receiver reconciliation only. This neither emits an event nor
    /// starts a guest, and cannot convert a transport write into an ack.
    pub fn work_browser_reconcile_assignment_receiver(
        &mut self,
        witness: &Witness,
        runtime: &RuntimeService,
        request: &str,
        now: &WorkClock,
    ) -> Result<()> {
        let receipt = runtime
            .browser_assignment_receipt(request)
            .map_err(|_| Error::Unavailable)?;
        self.work_browser_ack_assignment(witness, &receipt, now)
    }

    /// Historical report queue admission is not Face consumption/provider ack.
    pub fn work_browser_reconcile_report_receiver(
        &mut self,
        witness: &Witness,
        runtime: &RuntimeService,
        request: &str,
        now: &WorkClock,
    ) -> Result<()> {
        let receipt = runtime
            .browser_report_receipt(request)
            .map_err(|_| Error::Unavailable)?;
        self.work_browser_ack_report(witness, &receipt, now)
    }
}
