//! Durable original event ownership for the installed local receiver join.
//! This is not a peering transport, provider acknowledgement or browser executor.
//! Payloads and correlations come from ordinary admitted WorkRouter custody;
//! callers cannot inject a report or allocate a replacement delivery on retry.
use super::*;
use coglet_runtime::browser_work::{
    BrowserAssignmentReceipt, BrowserRegistration, BrowserReportReceipt,
};
use coglet_runtime::{RuntimeService, SurfaceSession};

pub(in crate::work_router) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_browser_deliveries(
        role TEXT NOT NULL,request TEXT NOT NULL,source TEXT NOT NULL,
        grant_epoch TEXT NOT NULL,event TEXT NOT NULL,PRIMARY KEY(role,request));
        CREATE TRIGGER IF NOT EXISTS work_browser_deliveries_i BEFORE INSERT ON work_browser_deliveries
        WHEN EXISTS(SELECT 1 FROM work_browser_deliveries WHERE role=NEW.role AND request=NEW.request)
        BEGIN SELECT RAISE(ABORT,'original browser delivery replacement'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_deliveries_u BEFORE UPDATE ON work_browser_deliveries
        BEGIN SELECT RAISE(ABORT,'original browser delivery is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_deliveries_d BEFORE DELETE ON work_browser_deliveries
        BEGIN SELECT RAISE(ABORT,'original browser delivery is permanent'); END;")?;
    Ok(())
}
fn load(tx: &Connection, role: WorkRole, request: &str) -> Result<Option<(String, u64, Value)>> {
    let row: Option<(String, String, String)> = tx.query_row(
        "SELECT source,grant_epoch,event FROM work_browser_deliveries WHERE role=?1 AND request=?2",
        params![role.as_str(),request], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).optional()?;
    row.map(|(s, e, v)| {
        Ok((
            s,
            e.parse().map_err(|_| Error::Denied)?,
            serde_json::from_str(&v)?,
        ))
    })
    .transpose()
}
/// The receiver's retained admission must identify the original delivery, even
/// when acknowledgement happens after the original runtime session closes.
pub(in crate::work_router) fn check_ack_in(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
    ack: &Value,
    require_retained: bool,
) -> Result<()> {
    if let Some((source, epoch, event)) = load(tx, role, request)? {
        let event_digest =
            coglet_runtime::digest(&coglet_runtime::cbor(&event).map_err(|_| Error::Invalid)?);
        if ack["source"] != source
            || ack["grant_epoch"] != epoch
            || ack["correlation"] != event["correlation_id"]
            || ack["event_sha256"] != event_digest
        {
            return Err(Error::Denied);
        }
    } else if require_retained {
        return Err(Error::Denied);
    }
    Ok(())
}

/// Recheck the original delivery under the SAME writer as receiver WAL entry.
/// Epoch advancement and adapter expiry cannot race between retain and admit.
#[allow(clippy::too_many_arguments)]
pub(in crate::work_router) fn check_in(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
    router: &SurfaceSession,
    event: &Value,
    w: &Witness,
    adapter_us: u64,
) -> Result<()> {
    let (source, epoch, original) = load(tx, role, request)?.ok_or(Error::Denied)?;
    if source != router.surface()
        || epoch != router.grant_epoch()
        || original != *event
        || adapter_us < num(event, "logical_time")?
    {
        return Err(Error::Denied);
    }
    adapter::check_event_epoch(tx, &source, role, &w.target, epoch, w, adapter_us).map(|_| ())
}
impl Store {
    /// Retain one exact assignment/report event AND its source sequence in ONE
    /// transaction, before receiver WAL entry. `router` is the actual original
    /// negotiated receiver session. Configuration/epoch pins confer no grants.
    /// Existing historical events cannot be rebound to another source or epoch.
    /// Every actual delivery still enters the current runtime receiver boundary.
    pub fn work_browser_retain_delivery(
        &mut self,
        role: WorkRole,
        w: &Witness,
        request: &str,
        router: &SurfaceSession,
        now: &AdapterNow,
    ) -> Result<Value> {
        self.work_browser_retain_delivery_for(
            role,
            w,
            request,
            router.surface(),
            router.grant_epoch(),
            || Ok(*now),
        )
    }

    pub(in crate::work_router) fn work_browser_retain_delivery_for(
        &mut self,
        role: WorkRole,
        w: &Witness,
        request: &str,
        surface: &str,
        epoch: u64,
        now: impl FnOnce() -> Result<AdapterNow>,
    ) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Sampled inside the canonical writer, after any lock wait.
        let now = &now()?;
        let (item, link) = guard_item(&tx, role, request)?;
        check_link_witness(&tx, &link, Some(w), now.work.unix_s)?;
        let adapter_us = now.adapter_us.ok_or(Error::DeadlineExceeded)?;
        adapter::check_event_epoch(&tx, surface, role, &w.target, epoch, w, adapter_us)?;
        if !browser::guard(&tx, role, request)?
            || item.cancel
            || now.work.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::Denied);
        }
        let (kind, payload, correlation) = match role {
            WorkRole::Executor => {
                if item.state != "assigned" || item.terminal.is_some() {
                    return Err(Error::Denied);
                }
                let pin: String = tx
                    .query_row(
                        "SELECT body FROM work_browser_origin_pins WHERE link=?1 AND request=?2",
                        params![item.link, request],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(Error::Denied)?;
                let pin: Value = serde_json::from_str(&pin)?;
                (
                    "intent.assign",
                    item.body.as_ref().ok_or(Error::Denied)?.clone(),
                    field(&pin, "correlation")?.to_owned(),
                )
            }
            WorkRole::Origin => {
                if item.state != "reported" {
                    return Err(Error::Denied);
                }
                let correlation: String = tx.query_row(
                    "SELECT correlation FROM work_adapter_actions WHERE coglet=?1 AND id=?2 AND request=?2 AND surface=?3 AND accepted=1 AND capability='intent.request'",
                    params![link.owner,request,surface], |r| r.get(0),
                ).optional()?.ok_or(Error::Denied)?;
                (
                    "intent.report",
                    item.terminal.as_ref().ok_or(Error::Denied)?.clone(),
                    correlation,
                )
            }
        };
        if let Some((source, retained_epoch, event)) = load(&tx, role, request)? {
            if source != surface
                || retained_epoch != epoch
                || event["payload"] != payload
                || event["correlation_id"] != correlation
            {
                return Err(Error::Denied);
            }
            tx.commit()?;
            return Ok(event);
        }
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM work_browser_deliveries", [], |r| {
            r.get(0)
        })?;
        if count >= MAX_ITEMS {
            return Err(Error::Full);
        }
        let seq = adapter::reserve_seq_in(&tx, surface, 1)?;
        let event = json!({"source":surface,"kind":kind,"seq":seq,
            "logical_time":adapter_us,"correlation_id":correlation,"payload":payload});
        if tx.execute(
            "INSERT INTO work_browser_deliveries VALUES(?1,?2,?3,?4,?5)",
            params![
                role.as_str(),
                request,
                surface,
                epoch.to_string(),
                serde_json::to_string(&event)?
            ],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        audit(
            &tx,
            json!({"method":"work_browser.delivery.retain","request":request,"role":role.as_str(),"outcome":"retained_not_received"}),
        )?;
        tx.commit()?;
        Ok(event)
    }

    /// Historical metadata only. This cannot admit an event, allocate a sequence,
    /// renew a grant, acknowledge a recipient or restart an uncertain guest.
    pub fn work_browser_delivery(&self, role: WorkRole, request: &str) -> Result<Option<Value>> {
        Ok(load(&self.db, role, request)?.map(|(_, _, v)| v))
    }

    /// Finite local delivery: original Store payload -> actual runtime receiver
    /// -> opaque receiver ack. On retry, a retained receiver receipt takes ONLY
    /// the reconciliation branch, even after a fence or session replacement.
    /// No caller-created event/terminal, sender-write-as-ack or guest redispatch.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_deliver_assignment(
        &mut self,
        w: &Witness,
        request: &str,
        registration: &BrowserRegistration,
        runtime: &mut RuntimeService,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        mut clock: impl FnMut() -> AdapterNow,
    ) -> Result<BrowserAssignmentReceipt> {
        self.work_browser_deliver_assignment_current(
            w,
            request,
            registration,
            runtime,
            router,
            browser,
            |_| clock(),
        )
    }
    /// Native receiver clock is sampled from the actual locked runtime inside
    /// each writer observation, including after staging and before admission.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_deliver_assignment_current(
        &mut self,
        w: &Witness,
        request: &str,
        registration: &BrowserRegistration,
        runtime: &mut RuntimeService,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        mut clock: impl FnMut(&RuntimeService) -> AdapterNow,
    ) -> Result<BrowserAssignmentReceipt> {
        if let Ok(receipt) = runtime.browser_assignment_receipt(request) {
            self.work_browser_ack_assignment_data(
                w,
                &serde_json::to_value(&receipt)?,
                || Ok(clock(runtime).work),
                true,
            )?;
            return Ok(receipt);
        }
        let event = match self.work_browser_delivery(WorkRole::Executor, request)? {
            Some(event) => event,
            None => self.work_browser_retain_delivery(
                WorkRole::Executor,
                w,
                request,
                router,
                &clock(runtime),
            )?,
        };
        self.work_browser_receive_assignment_inner(
            w,
            registration,
            runtime,
            router,
            browser,
            &event,
            clock,
            true,
        )
    }

    /// The report comes from the immutable actual Store terminal. Origin and
    /// executor mappings are sampled independently at actual receiver admission.
    /// Receiver queue admission is not Face consumption or provider acceptance.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_deliver_report(
        &mut self,
        w: &Witness,
        request: &str,
        executor: &RuntimeService,
        registration: &BrowserRegistration,
        executor_router: &SurfaceSession,
        browser: &SurfaceSession,
        origin: &mut RuntimeService,
        origin_router: &SurfaceSession,
        clock: impl FnMut() -> AdapterNow,
        mut origin_clock: impl FnMut() -> Result<u64>,
    ) -> Result<BrowserReportReceipt> {
        self.work_browser_deliver_report_current(
            w,
            request,
            executor,
            registration,
            executor_router,
            browser,
            origin,
            origin_router,
            clock,
            |_| origin_clock(),
        )
    }
    /// Receiving origin samples its own native mapping at final admission.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_deliver_report_current(
        &mut self,
        w: &Witness,
        request: &str,
        executor: &RuntimeService,
        registration: &BrowserRegistration,
        executor_router: &SurfaceSession,
        browser: &SurfaceSession,
        origin: &mut RuntimeService,
        origin_router: &SurfaceSession,
        mut clock: impl FnMut() -> AdapterNow,
        origin_clock: impl FnMut(&RuntimeService) -> Result<u64>,
    ) -> Result<BrowserReportReceipt> {
        if let Ok(receipt) = origin.browser_report_receipt(request) {
            self.work_browser_ack_report_data(
                w,
                &serde_json::to_value(&receipt)?,
                || Ok(clock().work),
                true,
            )?;
            return Ok(receipt);
        }
        let event = match self.work_browser_delivery(WorkRole::Origin, request)? {
            Some(event) => event,
            None => self.work_browser_retain_delivery(
                WorkRole::Origin,
                w,
                request,
                origin_router,
                &clock(),
            )?,
        };
        self.work_browser_receive_report_inner(
            w,
            request,
            executor,
            registration,
            executor_router,
            browser,
            origin,
            origin_router,
            &event,
            clock,
            origin_clock,
            true,
        )
    }
}
