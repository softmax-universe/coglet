//! Executor-clock calibration bound to an exact original native Work emission.
//! Evidence only: the Store still owns current WorkLink/Authority admission and
//! the runtime must retain a once-only admission before any guest/effect entry.
use super::*;
use coglet_proto::peering::{PeerWorkClockObservation, PeeringSession};
use coglet_types::work_clock::{ClockMapping, ExecutionDeadline, MAX_LIFETIME_US};
use serde_json::Value;

/// Opaque process-local evidence. In particular, deserializing a ClockMapping
/// does not construct this token. No RuntimeClockSource is retained here: a
/// runtime may own this evidence without forming an Arc cycle back to its WAL.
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
    /// Bracket the complete authenticated request-bound exchange in this actual
    /// executor's established native epoch. This does not assign or run work.
    pub async fn calibrate_work_request(
        &self,
        session: &PeeringSession,
        correlation: &str,
        original: &Value,
    ) -> Result<WorkExecutionEvidence> {
        let before = self.observe()?;
        if original["args"]["executor"] != before.coglet() {
            return Err("Work calibration executor mismatch".into());
        }
        let request = original["args"]["request"]
            .as_str()
            .ok_or("missing Work request")?;
        let origin = original["coglet"].as_str().ok_or("missing Work origin")?;
        let pin = RuntimeService::work_request_binding_pin(original)?;
        let peer = session
            .sample_work_clock(correlation, origin, request, &pin)
            .await
            .map_err(|e| e.to_string())?;
        let after = self.observe()?;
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
            peer_epoch: correlation.into(),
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
        let original_deadline = original["args"]["deadline"]
            .as_u64()
            .ok_or("missing Work deadline")?;
        let deadline = mapping
            .deadline(original_deadline, after.logical_us())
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
    /// Exact connection custody, not merely matching endpoint strings or a
    /// still-live observation from a different connection to the same peer.
    pub fn is_current_for(&self, session: &PeeringSession) -> bool {
        self.peer.is_current_for(session)
    }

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
    /// Sample this borrowed actual runtime, not a caller's retained timestamp.
    /// Caller retains its ordinary writer/Authority/output custody separately.
    pub fn check_current(&self, runtime: &RuntimeService) -> Result<RuntimeClockObservation> {
        let now = runtime.watched_clock_observation()?;
        self.check_sample(&now)?;
        Ok(now)
    }
    fn check_sample(&self, now: &RuntimeClockObservation) -> Result<()> {
        if !self.peer.binding().is_current()
            || now.coglet() != self.executor.coglet()
            || now.anchor() != self.executor.anchor()
            || now.instance() != self.executor.instance()
            || now.logical_us() < self.executor.logical_us()
            || now.continuous_us() < self.executor.continuous_us()
            || !self.deadline.current(
                Some(&self.deadline.mapping),
                self.request["deadline"]
                    .as_u64()
                    .ok_or("missing original deadline")?,
                now.logical_us(),
            )
        {
            return Err("Work execution evidence expired or retired".into());
        }
        Ok(())
    }
}
