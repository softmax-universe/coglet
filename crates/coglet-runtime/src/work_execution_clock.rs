//! Request-bound executor calibration, not assignment or effect permission.
//! The origin tuple is immutable. Only the separate executor deadline is local.
use crate::{Result, RuntimeClockObservation, RuntimeClockSource, RuntimeService};
use coglet_proto::peering::{PeerWorkClockObservation, PeeringSession};
use coglet_types::work_clock::{ClockMapping, ExecutionDeadline, MAX_LIFETIME_US};
use serde_json::Value;

/// Opaque, nonserialized evidence from one authenticated original observation.
/// This retains no RuntimeClockSource, so a receiver may retain it without an
/// Arc cycle back to its WAL. It never installs a mapping or admits work.
///
/// The peer sample is a bounded observation, not a continuing remote-liveness
/// oracle. Current Store/Authority, original-source lifecycle, once-only admission
/// and every effect/provider/publication boundary remain the host's obligation.
#[derive(Clone)]
pub struct WorkExecutionEvidence {
    request: Value,
    origin: String,
    correlation: String,
    peer: PeerWorkClockObservation,
    executor: RuntimeClockObservation,
    deadline: ExecutionDeadline,
}
impl RuntimeClockSource {
    /// Bracket the ENTIRE authenticated exchange in this actual executor epoch.
    /// Project from the earlier endpoint, never increase the origin lifetime.
    /// No WorkLink offset, wall clock, startup timestamp or caller JSON can mint
    /// this token. The returned deadline cannot renew an already-admitted request.
    pub async fn calibrate_work_request(
        &self,
        session: &PeeringSession,
        exchange_correlation: &str,
        original: &Value,
    ) -> Result<WorkExecutionEvidence> {
        let before = self
            .observe_when_ready()
            .await
            .map_err(|_| "Work calibration executor clock before unavailable")?;
        if original["args"]["executor"] != before.coglet() {
            return Err("Work calibration executor mismatch".into());
        }
        let request = original["args"]["request"]
            .as_str()
            .ok_or("missing Work request")?;
        let origin = original["coglet"].as_str().ok_or("missing Work origin")?;
        let pin = RuntimeService::work_request_binding_pin(original)
            .map_err(|_| "Work calibration binding invalid")?;
        let peer = session
            .sample_work_clock(exchange_correlation, origin, request, &pin)
            .await
            .map_err(|_| "Work calibration peer observation unavailable")?;
        let after = self
            .observe_when_ready()
            .await
            .map_err(|_| "Work calibration executor clock after unavailable")?;
        if !peer.is_current_for(session)
            || before.coglet() != after.coglet()
            || before.instance() != after.instance()
            || before.anchor() != after.anchor()
            || before.logical_us() > after.logical_us()
            || before.continuous_us() > after.continuous_us()
            || peer.sample().coglet != origin
        {
            return Err("Work calibration source retired or rolled back".into());
        }
        let mapping = ClockMapping {
            origin_router: format!("hub:{}", session.peer()),
            executor_router: format!("hub:{}", session.local()),
            origin: origin.into(),
            owner: original["args"]["owner"]
                .as_str()
                .ok_or("missing Work owner")?
                .into(),
            executor: after.coglet().into(),
            origin_anchor: peer.sample().anchor.clone(),
            executor_anchor: after.anchor().into(),
            peer_epoch: exchange_correlation.into(),
            work_epoch: original["args"]["epoch"]
                .as_u64()
                .ok_or("missing Work epoch")?,
            origin_sample: peer.sample().logical_us,
            executor_before: before.logical_us(),
            executor_after: after.logical_us(),
            valid_until: before
                .logical_us()
                .checked_add(MAX_LIFETIME_US)
                .ok_or("Work calibration overflow")?,
        };
        let deadline = mapping
            .deadline(
                original["args"]["deadline"]
                    .as_u64()
                    .ok_or("missing Work deadline")?,
                after.logical_us(),
            )
            .ok_or("Work calibration expired or unavailable")?;
        Ok(WorkExecutionEvidence {
            request: original["args"].clone(),
            origin: origin.into(),
            correlation: original["correlation_id"]
                .as_str()
                .ok_or("missing original correlation")?
                .into(),
            peer,
            executor: after,
            deadline,
        })
    }
}
impl WorkExecutionEvidence {
    pub fn request_body(&self) -> &Value {
        &self.request
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn correlation(&self) -> &str {
        &self.correlation
    }
    pub fn deadline(&self) -> &ExecutionDeadline {
        &self.deadline
    }
    pub fn origin_instance(&self) -> &str {
        &self.peer.sample().instance
    }
    pub fn executor_instance(&self) -> &str {
        self.executor.instance()
    }
    pub fn request(&self) -> &str {
        self.peer.request()
    }
    pub fn binding_sha256(&self) -> &str {
        self.peer.binding_sha256()
    }
    /// Exact connection custody, not just matching endpoint strings.
    pub fn is_current_for(&self, session: &PeeringSession) -> bool {
        self.peer.is_current_for(session)
    }
    /// Recheck the borrowed actual receiver and the caller's retained mapping.
    /// Missing/changed mappings, a different connection or reopened receiver
    /// refuse. This read-only check supplies NO Store/effect/output permission.
    pub fn check_current(
        &self,
        runtime: &RuntimeService,
        session: &PeeringSession,
        mapping: Option<&ClockMapping>,
    ) -> Result<RuntimeClockObservation> {
        self.check_identity(runtime, session, mapping, false)
    }
    /// Cleanup retains every original binding; only the elapsed cutoff differs.
    pub(crate) fn check_cleanup(
        &self,
        runtime: &RuntimeService,
        session: &PeeringSession,
        mapping: Option<&ClockMapping>,
    ) -> Result<RuntimeClockObservation> {
        self.check_identity(runtime, session, mapping, true)
    }
    fn check_identity(
        &self,
        runtime: &RuntimeService,
        session: &PeeringSession,
        mapping: Option<&ClockMapping>,
        cleanup: bool,
    ) -> Result<RuntimeClockObservation> {
        if !self.is_current_for(session) {
            return Err("Work calibration peer retired or changed".into());
        }
        let now = runtime.watched_clock_observation()?;
        if now.coglet() != self.executor.coglet()
            || now.anchor() != self.executor.anchor()
            || now.instance() != self.executor.instance()
            || now.logical_us() < self.executor.logical_us()
            || now.continuous_us() < self.executor.continuous_us()
            || !self.deadline.current(
                mapping,
                self.request["deadline"]
                    .as_u64()
                    .ok_or("missing original deadline")?,
                if cleanup {
                    self.executor.logical_us()
                } else {
                    now.logical_us()
                },
            )
            || (cleanup && now.logical_us() < self.deadline.local_deadline)
        {
            return Err("Work calibration expired, changed or retired".into());
        }
        Ok(now)
    }
}
