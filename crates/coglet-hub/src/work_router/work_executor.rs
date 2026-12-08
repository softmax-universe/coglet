//! Native ordinary-Work receiver composition (not a socket adapter).
//!
//! The host supplies the existing DeviceHandler-owned service and its negotiated
//! intent SurfaceSession, plus the actual encrypted origin PeeringSession. No
//! WAL is opened here, and neither serialized mappings nor startup offsets mint
//! execution evidence. The installed socket-only work_service does not yet own
//! these objects and MUST NOT treat this library seam as installed qualification.
use super::*;
use coglet_proto::peering::PeeringSession;
use coglet_runtime::{RuntimeClockSource, RuntimeService, SurfaceSession, WorkExecutionEvidence};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// One actual receiver association. Construction confers no operation grants.
pub struct WorkExecutor {
    runtime: Arc<Mutex<RuntimeService>>,
    router: SurfaceSession,
    peer: PeeringSession,
    clock: RuntimeClockSource,
}
impl WorkExecutor {
    pub fn new(
        runtime: Arc<Mutex<RuntimeService>>,
        router: SurfaceSession,
        peer: PeeringSession,
    ) -> Result<Self> {
        if !router.belongs_to_service(&runtime) || router.is_closed() {
            return Err(Error::Denied);
        }
        let clock = RuntimeClockSource::bind(runtime.clone()).map_err(|_| Error::Unavailable)?;
        Ok(Self {
            runtime,
            router,
            peer,
            clock,
        })
    }

    /// Calibration is read-only and happens before any Store writer is acquired.
    /// `original` is the original common action, not a reconstructed assignment.
    /// Its entire nested body/correlation are authenticated by the origin relay.
    pub async fn calibrate(
        &self,
        exchange_correlation: &str,
        original: &Value,
    ) -> Result<WorkExecutionEvidence> {
        if !self.router.belongs_to_service(&self.runtime) || self.router.is_closed() {
            return Err(Error::Denied);
        }
        self.clock
            .calibrate_work_request(&self.peer, exchange_correlation, original)
            .await
            .map_err(|_| Error::Denied)
    }

    /// Admit the retained event exactly once. This is queue/WAL admission only,
    /// not guest execution, effect preparation, transport send or provider consent.
    pub fn admit(
        &self,
        store: &mut Store,
        consumer: &Witness,
        event: &Value,
        evidence: WorkExecutionEvidence,
    ) -> Result<()> {
        if !self.router.belongs_to_service(&self.runtime) || self.router.is_closed() {
            return Err(Error::Denied);
        }
        let mut runtime = self.runtime.try_lock().map_err(|_| Error::Unavailable)?;
        store.work_executor_admit(
            consumer,
            &mut runtime,
            &self.router,
            &self.peer,
            event,
            evidence,
        )
    }
}

impl Drop for WorkExecutor {
    fn drop(&mut self) {
        self.router.disconnect();
    }
}

fn unix_now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| v.as_secs())
        .map_err(|_| Error::DeadlineExceeded)
}

/// Exact current Store/Authority/peering join. The native evidence supplies the
/// execution clock; WorkLink.clock_offset and the earlier custody deadline are
/// deliberately NOT execution authority here.
#[allow(clippy::too_many_arguments)] // Keep each borrowed custody owner explicit.
fn current(
    tx: &Transaction<'_>,
    consumer: &Witness,
    runtime: &RuntimeService,
    router: &SurfaceSession,
    peer: &PeeringSession,
    event: &Value,
    evidence: &WorkExecutionEvidence,
    expected_state: &str,
) -> Result<(Item, WorkLink)> {
    let (item, link) = guard_item(tx, WorkRole::Executor, evidence.request())?;
    let mapping = &evidence.deadline().mapping;
    if item.state != expected_state
        || !evidence.is_current_for(peer)
        || item.cancel
        || item.terminal.is_some()
        || link.private.is_some()
        || browser::guard(tx, WorkRole::Executor, evidence.request())?
        || browser_local::pair(tx, &link)?.is_some()
        || item.body.as_ref() != Some(evidence.request_body())
        || event["payload"] != *evidence.request_body()
        || event["kind"] != "intent.assign"
        || event["source"] != router.surface()
        || event["correlation_id"] != evidence.correlation()
        || request_correlation::retained(tx, WorkRole::Executor, evidence.request())?.as_deref()
            != Some(evidence.correlation())
        || link.origin != evidence.origin()
        || link.origin != mapping.origin
        || link.owner != mapping.owner
        || link.executor != mapping.executor
        || link.local_router != mapping.executor_router
        || link.remote_router != mapping.origin_router
        || link.witness.target != link.executor
        || event["payload"]["owner"] != link.owner
        || event["payload"]["executor"] != link.executor
        || event["payload"]["epoch"] != mapping.work_epoch
        || item.deadline != num(evidence.request_body(), "deadline")?
        || (expected_state == "claimed" && item.attempted)
        || router.is_closed()
    {
        return Err(Error::Denied);
    }
    evidence
        .check_current(runtime)
        .map_err(|_| Error::DeadlineExceeded)?;
    check_link_witness(tx, &link, Some(consumer), Some(unix_now()?))?;
    crate::peering::authorize_disclosure_in(
        tx,
        &inbound_pin(&link, false),
        &link.recv_actor,
        link.recv_ticket.as_deref(),
        None,
        true,
    )?;
    // Sample after Authority/peering, with the same native epoch and live peer.
    evidence
        .check_current(runtime)
        .map_err(|_| Error::DeadlineExceeded)?;
    check_link_witness(tx, &link, Some(consumer), Some(unix_now()?))?;
    Ok((item, link))
}

impl Store {
    /// Once-only native executor admission under the sole Store IMMEDIATE writer.
    /// The caller must use the real receiver session/service association (the
    /// WorkExecutor wrapper checks Arc identity), not an independently reopened WAL.
    ///
    /// A durable assigned/attempted burn PRECEDES receiver entry. Then a second
    /// IMMEDIATE writer rechecks every current pin and stays held through the WAL
    /// write. SQLite and the receiver WAL cannot commit atomically: any failure
    /// after the burn remains possibly entered/unknown, never readopted or retried.
    /// No success receipt or transport acknowledgement is fabricated on failure.
    pub(crate) fn work_executor_admit(
        &mut self,
        consumer: &Witness,
        runtime: &mut RuntimeService,
        router: &SurfaceSession,
        peer: &PeeringSession,
        event: &Value,
        evidence: WorkExecutionEvidence,
    ) -> Result<()> {
        let original_link = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (_, link) = current(
                &tx, consumer, runtime, router, peer, event, &evidence, "claimed",
            )?;
            let changed = tx.execute(
                "UPDATE work_router_items SET state='assigned', attempted=1, local_deadline=?2 WHERE role='executor' AND request=?1 AND state='claimed' AND attempted=0",
                params![evidence.request(), evidence.deadline().local_deadline.to_string()],
            )?;
            if changed != 1 {
                return Err(Error::Denied);
            }
            audit(
                &tx,
                json!({"method":"work_router.assign","request":evidence.request(),
                "executor":link.executor,"outcome":"assigned"}),
            )?;
            tx.commit()?;
            link
        };
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = current(
            &tx, consumer, runtime, router, peer, event, &evidence, "assigned",
        )?;
        if link != original_link
            || !item.attempted
            || item.local_deadline != evidence.deadline().local_deadline
        {
            return Err(Error::Denied);
        }
        runtime
            .admit_calibrated_work(router, event, evidence)
            .map_err(|_| Error::Denied)?;
        // This commit retains the current Authority clock high-water. Failure is
        // reconciliation-only: the durable burn forbids allocating another event.
        tx.commit()?;
        Ok(())
    }
}
