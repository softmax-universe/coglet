//! Current ordinary-Work Store -> receiver-WAL ingress. No scheduler/provider activation.
use super::*;
use coglet_proto::authority::Authority;
use coglet_proto::peering::PeeringSession;
use coglet_runtime::{RuntimeService, SurfaceSession, WorkExecutionEvidence};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
fn now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|v| v.as_secs())
}
#[allow(clippy::too_many_arguments)]
fn current(
    tx: &Transaction<'_>,
    consumer: &Witness,
    runtime: &RuntimeService,
    router: &SurfaceSession,
    peer: &PeeringSession,
    event: &Value,
    evidence: &WorkExecutionEvidence,
    expected: &str,
) -> Result<WorkLink> {
    let (item, link) = guard_item(tx, WorkRole::Executor, evidence.request())?;
    let m = &evidence.deadline().mapping;
    if item.state != expected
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
        || link.origin != m.origin
        || link.owner != m.owner
        || link.executor != m.executor
        || link.local_router != m.executor_router
        || link.remote_router != m.origin_router
        || link.local_router != format!("hub:{}", peer.local())
        || link.remote_router != format!("hub:{}", peer.peer())
        || link.witness.target != link.executor
        || event["payload"]["epoch"] != m.work_epoch
        || !matches!(
            event["payload"]["kind"].as_str(),
            Some("ask" | "remember" | "recall")
        )
        || item.deadline != num(evidence.request_body(), "deadline")?
        || (expected == "claimed" && item.attempted)
        || router.is_closed()
    {
        return Err(Error::Denied);
    }
    evidence
        .check_current(runtime, peer, Some(m))
        .map_err(|_| Error::DeadlineExceeded)?;
    check_link_witness(tx, &link, Some(consumer), now())?;
    crate::peering::authorize_disclosure_in(
        tx,
        &inbound_pin(&link, false),
        &link.recv_actor,
        link.recv_ticket.as_deref(),
        None,
        true,
    )?;
    Ok(link)
}
impl Store {
    /// Once-only ordinary Work admission. Uses the existing Store writer BEFORE
    /// the actual receiver coordinator. No second Store, nested Authority owner,
    /// await, guest call or remote I/O is performed under these locks.
    ///
    /// Assigned/attempted is durably burned first. Any receiver failure afterward
    /// remains possibly entered/unknown across restart; neither exact retries nor
    /// fresh calibration can readopt it. No cross-database atomicity is claimed.
    #[allow(clippy::too_many_arguments)]
    pub fn work_executor_admit(
        &mut self,
        consumer: &Witness,
        service: &Arc<Mutex<RuntimeService>>,
        router: &SurfaceSession,
        peer: &PeeringSession,
        event: &Value,
        evidence: WorkExecutionEvidence,
    ) -> Result<()> {
        if !router.belongs_to_service(service) || router.is_closed() {
            return Err(Error::Denied);
        }
        let original_link = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let runtime = service.try_lock().map_err(|_| Error::Unavailable)?;
            let link = current(
                &tx, consumer, &runtime, router, peer, event, &evidence, "claimed",
            )?;
            let changed = tx.execute("UPDATE work_router_items SET state='assigned', attempted=1, local_deadline=?2 WHERE role='executor' AND request=?1 AND state='claimed' AND attempted=0",
                params![evidence.request(), evidence.deadline().local_deadline.to_string()])?;
            if changed != 1 {
                return Err(Error::Denied);
            }
            audit(
                &tx,
                json!({"method":"work_router.assign","request":evidence.request(),"executor":link.executor,"outcome":"assigned"}),
            )?;
            tx.commit()?;
            link
        };
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut runtime = service.try_lock().map_err(|_| Error::Unavailable)?;
        let link = current(
            &tx, consumer, &runtime, router, peer, event, &evidence, "assigned",
        )?;
        let item = guard_item(&tx, WorkRole::Executor, evidence.request())?.0;
        if link != original_link
            || !item.attempted
            || item.local_deadline != evidence.deadline().local_deadline
        {
            return Err(Error::Denied);
        }
        let window = Authority::authorize_runtime_window_in(
            &tx,
            consumer.hub,
            consumer.device,
            &consumer.target,
            &consumer.scope,
            &consumer.grant,
            consumer.delegation_generation,
            now(),
        )
        .map_err(|_| Error::Denied)?;
        // Read-only second writer holds policy stable. It is dropped, not committed
        // after WAL publication: no fallible SQL commit may reinterpret that result.
        runtime
            .admit_calibrated_work(router, peer, event, evidence, &|| {
                window
                    .check_at(now())
                    .map_err(|_| "permission_denied".into())
            })
            .map_err(|_| Error::Denied)
    }
}
