//! Current ordinary-Work Store -> receiver-WAL ingress. No scheduler/provider activation.
use super::*;
#[path = "work_ask.rs"]
pub(crate) mod ask;
use coglet_proto::authority::Authority;
use coglet_proto::peering::PeeringSession;
use coglet_runtime::{RuntimeService, SurfaceSession, WorkExecutionEvidence};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_report_fences(request TEXT PRIMARY KEY NOT NULL) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS work_report_fences_noinsert BEFORE INSERT ON work_report_fences WHEN EXISTS(SELECT 1 FROM work_report_fences WHERE request=NEW.request) BEGIN SELECT RAISE(ABORT,'Work report fence is permanent'); END;
        CREATE TRIGGER IF NOT EXISTS work_report_fences_noupdate BEFORE UPDATE ON work_report_fences BEGIN SELECT RAISE(ABORT,'Work report fence is permanent'); END;
        CREATE TRIGGER IF NOT EXISTS work_report_fences_nodelete BEFORE DELETE ON work_report_fences BEGIN SELECT RAISE(ABORT,'Work report fence is permanent'); END;
        CREATE TABLE IF NOT EXISTS work_execution_custody(request TEXT PRIMARY KEY NOT NULL,pin TEXT NOT NULL);
        CREATE TRIGGER IF NOT EXISTS work_execution_custody_noinsert BEFORE INSERT ON work_execution_custody WHEN EXISTS(SELECT 1 FROM work_execution_custody WHERE request=NEW.request OR rowid=NEW.rowid) BEGIN SELECT RAISE(ABORT,'Work execution custody is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_execution_custody_immutable BEFORE UPDATE ON work_execution_custody BEGIN SELECT RAISE(ABORT,'Work execution custody is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_execution_custody_nodelete BEFORE DELETE ON work_execution_custody BEGIN SELECT RAISE(ABORT,'Work execution custody is permanent'); END;")?;
    Ok(())
}
pub(crate) fn retained(tx: &Transaction<'_>, request: &str) -> Result<Option<Value>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT pin FROM work_execution_custody WHERE request=?1",
            [request],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|s| serde_json::from_str(&s).map_err(Error::from))
        .transpose()
}
pub(crate) fn refuse_generic_report(tx: &Transaction<'_>, id: &str) -> Result<()> {
    if retained(tx, id)?.is_some()
        || load_item(tx, WorkRole::Executor, id)?.is_some_and(|i| i.cancel)
    {
        return Err(Error::Denied);
    }
    Ok(())
}
pub(super) type Receiver<'a> = (&'a Arc<Mutex<RuntimeService>>, &'a PeeringSession);
fn receiver_lock<T>(service: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
    service.try_lock().map_err(|error| match error {
        std::sync::TryLockError::WouldBlock => Error::WorkReceiverBusy,
        std::sync::TryLockError::Poisoned(_) => Error::Unavailable,
    })
}
#[test]
fn receiver_busy_is_not_permanent_unavailability() {
    let service = Mutex::new(7);
    let guard = service.lock().unwrap();
    assert!(matches!(
        receiver_lock(&service),
        Err(Error::WorkReceiverBusy)
    ));
    assert_eq!(*guard, 7);
    drop(guard);
    assert_eq!(*receiver_lock(&service).unwrap(), 7);
    let _ = std::panic::catch_unwind(|| {
        let _guard = service.lock().unwrap();
        panic!("poison receiver fixture");
    });
    assert!(matches!(receiver_lock(&service), Err(Error::Unavailable)));
}
fn check_custody(runtime: &RuntimeService, request: &str, pin: &Value) -> Result<()> {
    let retained = runtime
        .calibrated_work_custody(request)
        .map_err(|_| Error::Denied)?;
    if retained != *pin {
        return Err(Error::Denied);
    }
    Ok(())
}
pub(crate) fn report_receiver<'a>(
    tx: &Transaction<'_>,
    request: &str,
    selected: Option<Receiver<'a>>,
    report: bool,
    now_unix: Option<u64>,
) -> Result<Option<std::sync::MutexGuard<'a, RuntimeService>>> {
    if !report {
        return Ok(None);
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_report_fences WHERE request=?1)",
        [request],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Denied);
    }
    match (retained(tx, request)?, selected) {
        (None, _) => Ok(None),
        (Some(pin), Some((service, peer))) => {
            let runtime = receiver_lock(service)?;
            runtime
                .check_calibrated_work_peer(request, peer)
                .map_err(|_| Error::Denied)?;
            check_custody(&runtime, request, &pin)?;
            let (item, link) = guard_item(tx, WorkRole::Executor, request)?;
            if item.cancel || item.state != "terminal" {
                return Err(Error::Denied);
            }
            // Reuse the transaction caller's sample: a second wall-clock read can
            // advance the high-water mark past that sample and look like rollback.
            check_link_witness(tx, &link, None, now_unix)?;
            disclose_request(tx, &link, None, true)?;
            Ok(Some(runtime))
        }
        _ => Err(Error::Unavailable),
    }
}
fn custody(event: &Value, e: &WorkExecutionEvidence) -> Value {
    json!({"event":event,"execution":e.deadline(),"origin_instance":e.origin_instance(),
        "executor_instance":e.executor_instance(),"binding_sha256":e.binding_sha256()})
}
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
    if expected == "claimed" {
        runtime
            .check_calibrated_work_slot()
            .map_err(|_| Error::Unavailable)?;
    }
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
// Runtime independently checks its original peer/mapping; never capture either here.
fn execution_window<'tx, 'db>(
    tx: &'tx Transaction<'db>,
    consumer: &Witness,
    target: &str,
    event: &Value,
    local_deadline: u64,
    unix: Option<u64>,
) -> Result<coglet_proto::authority::RuntimeAuthorizationWindow<'tx, 'db>> {
    let body = &event["payload"];
    let request = field(body, "request")?;
    let (item, link) = guard_item(tx, WorkRole::Executor, request)?;
    let pin = retained(tx, request)?.ok_or(Error::Denied)?;
    if pin["event"] != *event || pin["execution"]["local_deadline"] != local_deadline {
        return Err(Error::Denied);
    }
    if consumer.target != target
        || consumer.grant.target.as_deref() != Some(target)
        || link.executor != target
        || link.witness.target != target
        || link.id()? != item.link
        || body["owner"] != link.owner
        || body["executor"] != link.executor
        // Runtime pins the original SurfaceSession/epoch/configuration, not a hub ID.
        || event["source"].as_str().is_none_or(|s| {
            s.strip_prefix("surface:").is_none_or(|id| {
                id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        })
        || event["kind"] != "intent.assign"
        || request_correlation::retained(tx, WorkRole::Executor, request)?.as_deref()
            != Some(field(event, "correlation_id")?)
        || item.body.as_ref() != Some(body)
        || item.digest != digest(body)?
        || item.deadline != num(body, "deadline")?
        || item.state != "assigned"
        || !item.attempted
        || item.local_deadline != local_deadline
        || local_deadline == 0
        || item.cancel
        || item.terminal.is_some()
        || link.private.is_some()
        || browser::guard(tx, WorkRole::Executor, request)?
        || browser_local::pair(tx, &link)?.is_some()
        || !matches!(body["kind"].as_str(), Some("ask" | "remember" | "recall"))
    {
        return Err(Error::Denied);
    }
    check_link_witness(tx, &link, Some(consumer), unix)?;
    disclose_request(tx, &link, None, true)?;
    check_witness_window(tx, &link.witness, Some(consumer), unix)
}
impl Store {
    /// Commit only the real receiver's original completion under current Store policy.
    pub fn work_executor_complete_calibrated(
        &mut self,
        consumer: &Witness,
        service: &Arc<Mutex<RuntimeService>>,
        request: &str,
    ) -> Result<String> {
        self.work_executor_try_complete_calibrated(consumer, service, request)?
            .ok_or(Error::Unavailable)
    }
    /// None is exclusively a pre-transaction coordinator contention result.
    /// Every result after entering the transaction remains non-retryable.
    pub fn work_executor_try_complete_calibrated(
        &mut self,
        consumer: &Witness,
        service: &Arc<Mutex<RuntimeService>>,
        request: &str,
    ) -> Result<Option<String>> {
        let runtime = match service.try_lock() {
            Ok(runtime) => runtime,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(Error::Unavailable),
        };
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pin = retained(&tx, request)?.ok_or(Error::Denied)?;
        check_custody(&runtime, request, &pin)?;
        let deadline = pin["execution"]["local_deadline"]
            .as_u64()
            .ok_or(Error::Denied)?;
        let event = &pin["event"];
        let window = execution_window(&tx, consumer, &consumer.target, event, deadline, now())?;
        let completion = runtime
            .calibrated_work_completion(request)
            .map_err(|_| Error::Denied)?;
        let logical = runtime
            .check_calibrated_work(request)
            .map_err(|_| Error::DeadlineExceeded)?;
        window.check_at(now()).map_err(|_| Error::Denied)?;
        let (state, persist) = complete_retained_tx(
            &tx,
            consumer,
            &completion["args"],
            &WorkClock {
                unix_s: now(),
                logical_us: Some(logical),
            },
            None,
        )?;
        runtime
            .check_calibrated_work(request)
            .map_err(|_| Error::DeadlineExceeded)?;
        window.check_at(now()).map_err(|_| Error::Denied)?;
        if persist {
            tx.commit()?;
        }
        // Commit may cross expiry: retain evidence, never renew publication or retry.
        runtime
            .check_calibrated_work(request)
            .map_err(|_| Error::DeadlineExceeded)?;
        Ok(Some(state))
    }
    pub(crate) fn with_runtime_work_authority(
        &mut self,
        target: &str,
        consumer: &Witness,
        event: &Value,
        local_deadline: u64,
        clock: &dyn Fn() -> Option<u64>,
        apply: &mut coglet_runtime::RuntimeEntryApply<'_>,
    ) -> coglet_runtime::Result<()> {
        self.with_runtime_work_ask_authority(
            target,
            consumer,
            event,
            local_deadline,
            clock,
            None,
            apply,
        )
    }
    /// Hold the sole writer: no nested SQL, guest/await or peer/service access.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn with_runtime_work_ask_authority(
        &mut self,
        target: &str,
        consumer: &Witness,
        event: &Value,
        local_deadline: u64,
        clock: &dyn Fn() -> Option<u64>,
        ask: Option<&ask::AskPolicy>,
        apply: &mut coglet_runtime::RuntimeEntryApply<'_>,
    ) -> coglet_runtime::Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "authority storage unavailable")?;
        if event["payload"]["kind"] == "ask" {
            ask.ok_or("permission_denied: Work ask policy missing")?
                .check(&tx, target)
                .map_err(|_| "permission_denied: Work ask policy changed")?;
        }
        let window = execution_window(&tx, consumer, target, event, local_deadline, clock())
            .map_err(|_| "permission_denied")?;
        // Drop read-only SQL: no post-WAL commit may reinterpret a known effect.
        apply(&|| {
            window
                .check_at(clock())
                .map_err(|_| "permission_denied".into())
        })
    }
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
        self.work_executor_try_admit(consumer, service, router, peer, event, evidence)?
            .then_some(())
            .ok_or(Error::Unavailable)
    }

    /// `false` means only pre-entry mutex contention: no Store or receiver write
    /// occurred. Once custody is burned every failure remains non-retryable.
    #[allow(clippy::too_many_arguments)]
    pub fn work_executor_try_admit(
        &mut self,
        consumer: &Witness,
        service: &Arc<Mutex<RuntimeService>>,
        router: &SurfaceSession,
        peer: &PeeringSession,
        event: &Value,
        evidence: WorkExecutionEvidence,
    ) -> Result<bool> {
        if !router.belongs_to_service(service) || router.is_closed() {
            return Err(Error::Denied);
        }
        // Never wait under the Store writer. Keep this exact coordinator borrow
        // across both transactions, so a relay cannot steal it after the burn.
        let mut runtime = match service.try_lock() {
            Ok(runtime) => runtime,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(Error::Unavailable),
        };
        let original_link = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let link = current(
                &tx, consumer, &runtime, router, peer, event, &evidence, "claimed",
            )?;
            let changed = tx.execute("UPDATE work_router_items SET state='assigned', attempted=1, local_deadline=?2 WHERE role='executor' AND request=?1 AND state='claimed' AND attempted=0",
                params![evidence.request(), evidence.deadline().local_deadline.to_string()])?;
            if changed != 1 {
                return Err(Error::Denied);
            }
            if tx.execute(
                "INSERT INTO work_execution_custody(request,pin) VALUES(?1,?2)",
                params![
                    evidence.request(),
                    serde_json::to_string(&custody(event, &evidence))?
                ],
            )? != 1
            {
                return Err(Error::Unavailable);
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
            .map(|()| true)
            .map_err(|_| Error::Denied)
    }
}
