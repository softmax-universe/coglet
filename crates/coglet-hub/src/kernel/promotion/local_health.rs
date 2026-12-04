//! Trusted-local health observations for one authenticated applied activation.
//! Ordering is in memory. Durable probation belongs to the hub Store.
pub use super::local_applied::{Activation, ActivationKind};
use super::local_applied::{AppliedAttestation, AppliedBinding};
use super::local_emergency::{
    EmergencyError, Object, decode_reply, exchange_frame, hex, string_enum,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Semaphore;

const METHOD: &str = "observe_health";

#[derive(Debug, thiserror::Error)]
pub enum HealthError {
    #[error(transparent)]
    Local(#[from] EmergencyError),
    #[error("local health producer or clock domain changed")]
    DomainChanged,
    #[error("local health sample violates sequence, counter or clock ordering")]
    OutOfOrder,
}

/// Exact read-only evidence from a UID-authenticated socket exchange.
#[derive(Clone, Debug)]
pub struct HealthObservation {
    daemon_instance: String,
    result: HealthSample,
    raw_reply: Vec<u8>,
}

impl HealthObservation {
    pub fn daemon_instance(&self) -> &str {
        &self.daemon_instance
    }

    pub fn result(&self) -> &HealthSample {
        &self.result
    }

    /// Original frame, including its terminating newline.
    pub fn raw_reply(&self) -> &[u8] {
        &self.raw_reply
    }
}

/// Typed wire data. Only a `HealthObservation` conveys socket provenance.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthSample {
    pub version: u64,
    pub target: String,
    pub generation: u64,
    pub commit: String,
    pub applied_operation_id: String,
    pub executable_sha256: String,
    activation: Object<Activation>,
    counters: Object<HealthCounters>,
    pub observation_sequence: u64,
    pub producer_instance: String,
    clock: Object<HealthClock>,
    pub admitted_capabilities: Vec<String>,
    #[serde(deserialize_with = "string_enum")]
    pub integrity: Integrity,
    #[serde(deserialize_with = "string_enum")]
    pub storage: Storage,
    #[serde(deserialize_with = "string_enum")]
    pub attempt_fence: AttemptFence,
    #[serde(deserialize_with = "string_enum")]
    pub lifecycle: Lifecycle,
    pub code_pending: bool,
    #[serde(deserialize_with = "string_enum")]
    pub output_lease_state: OutputLeaseState,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Integrity {
    Verified,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Storage {
    Available,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AttemptFence {
    Clear,
    Uncertain,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    Running,
    Stopped,
    Faulted,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutputLeaseState {
    Closed,
    Enabled,
    Revoked,
    Uncertain,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HealthCounters {
    pub attempted: u64,
    pub committed: u64,
    pub failed: u64,
    pub budget_exceeded: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthClock {
    pub supervisor_boot: String,
    pub continuous_millis: u64,
    pub runtime_anchor: String,
    pub logical_millis: u64,
    pub runtime_boundary_millis: u64,
    pub anchor_continuous_millis: u64,
    pub anchor_logical_millis: u64,
}

/// The attestation fixes the operator's socket, UID, request scope, generation,
/// code admission, activation and daemon. The first authenticated health reply
/// fixes the producer instance and clock domain for this client's lifetime.
/// Keep one client across observations to retain its in-memory high-water marks.
pub struct HealthClient<'a> {
    attestation: &'a AppliedAttestation,
    capacity: Arc<Semaphore>,
    ordering: Ordering,
}

impl<'a> HealthClient<'a> {
    pub fn new(attestation: &'a AppliedAttestation) -> Self {
        Self {
            attestation,
            capacity: Arc::new(Semaphore::new(1)),
            ordering: Ordering::default(),
        }
    }

    /// Serial observations with no implicit retry. The shared exchange retains
    /// the permit even if cancellation leaves a filesystem probe running.
    pub async fn observe(&mut self) -> Result<HealthObservation, HealthError> {
        let permit = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| EmergencyError::Capacity)?;
        let (binding, activation, code_operation) = self.attestation.health_pins();
        let nonce = super::admission::id();
        let request = json!({
            "version":1, "method":METHOD, "nonce":nonce, "principal":binding.principal,
            "actor":binding.actor, "target":binding.target, "ticket":binding.ticket,
            "params":{"generation":binding.generation,"commit":binding.commit,
                      "executable_sha256":binding.executable_sha256}
        });
        let line = exchange_frame(
            &binding.socket,
            binding.producer_uid,
            Arc::new(permit),
            request,
        )
        .await?;
        let reply = read_reply(&line, binding, &nonce, activation, code_operation)?;
        if reply.daemon_instance != self.attestation.daemon_instance() {
            return Err(HealthError::DomainChanged);
        }
        self.ordering.accept(&reply.result)?;
        Ok(HealthObservation {
            daemon_instance: reply.daemon_instance,
            result: reply.result,
            raw_reply: line,
        })
    }
}

fn read_reply(
    line: &[u8],
    binding: &AppliedBinding,
    nonce: &str,
    activation: &Activation,
    code_operation: &str,
) -> Result<super::local_emergency::Success<HealthSample>, EmergencyError> {
    let reply = decode_reply::<HealthSample>(
        line,
        METHOD,
        nonce,
        [&binding.principal, &binding.actor, &binding.target],
        binding.ticket.as_deref(),
    )?;
    let r = &reply.result;
    if r.version != 1
        || r.target != binding.target
        || r.generation != binding.generation
        || r.commit != binding.commit
        || r.executable_sha256 != binding.executable_sha256
        || r.activation() != activation
        || r.applied_operation_id != code_operation
        || (r.applied_operation_id == r.activation().operation_id)
            != (activation.kind == ActivationKind::Code)
        || r.observation_sequence == 0
        || !hex(&r.producer_instance, 64)
        || !r.counters().valid(r.attempt_fence)
        || !r.clock().valid()
        || !valid_capabilities(&r.admitted_capabilities)
    {
        return Err(EmergencyError::InvalidReply);
    }
    Ok(reply)
}

impl HealthSample {
    pub fn activation(&self) -> &Activation {
        &self.activation.0
    }

    pub fn counters(&self) -> &HealthCounters {
        &self.counters.0
    }

    pub fn clock(&self) -> &HealthClock {
        &self.clock.0
    }
}

impl HealthCounters {
    fn valid(&self, fence: AttemptFence) -> bool {
        self.committed
            .checked_add(self.failed)
            .and_then(|total| total.checked_add(u64::from(fence == AttemptFence::Uncertain)))
            == Some(self.attempted)
            && self.budget_exceeded <= self.failed
    }

    pub(super) fn precedes(&self, next: &Self) -> bool {
        self.attempted <= next.attempted
            && self.committed <= next.committed
            && self.failed <= next.failed
            && self.budget_exceeded <= next.budget_exceeded
    }
}

impl HealthClock {
    fn valid(&self) -> bool {
        let mapped = self
            .continuous_millis
            .checked_sub(self.anchor_continuous_millis)
            .and_then(|elapsed| self.anchor_logical_millis.checked_add(elapsed));
        (1..=128).contains(&self.supervisor_boot.chars().count())
            && hex(&self.runtime_anchor, 64)
            && self.logical_millis >= self.runtime_boundary_millis
            && mapped.is_some_and(|mapped| self.logical_millis.abs_diff(mapped) <= 1)
    }

    pub(super) fn same_domain(&self, next: &Self) -> bool {
        self.supervisor_boot == next.supervisor_boot
            && self.runtime_anchor == next.runtime_anchor
            && self.anchor_continuous_millis == next.anchor_continuous_millis
            && self.anchor_logical_millis == next.anchor_logical_millis
    }
}

fn valid_capabilities(caps: &[String]) -> bool {
    fn segment(value: &str) -> bool {
        value.len() <= 32
            && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }

    caps.len() <= 4096
        && caps.windows(2).all(|pair| pair[0] < pair[1])
        && caps.iter().all(|cap| {
            cap.split_once('.')
                .is_some_and(|(ns, name)| segment(ns) && segment(name))
        })
}

#[derive(Default)]
struct Ordering {
    previous: Option<HighWater>,
}

struct HighWater {
    instance: String,
    sequence: u64,
    counters: HealthCounters,
    clock: HealthClock,
}

impl Ordering {
    fn accept(&mut self, sample: &HealthSample) -> Result<(), HealthError> {
        let clock = sample.clock();
        if let Some(previous) = &self.previous {
            if previous.instance != sample.producer_instance || !previous.clock.same_domain(clock) {
                return Err(HealthError::DomainChanged);
            }
            if previous.sequence >= sample.observation_sequence
                || !previous.counters.precedes(sample.counters())
                || previous.clock.continuous_millis > clock.continuous_millis
                || previous.clock.logical_millis > clock.logical_millis
                || previous.clock.runtime_boundary_millis > clock.runtime_boundary_millis
            {
                return Err(HealthError::OutOfOrder);
            }
        }
        self.previous = Some(HighWater {
            instance: sample.producer_instance.clone(),
            sequence: sample.observation_sequence,
            counters: *sample.counters(),
            clock: clock.clone(),
        });
        Ok(())
    }
}

#[cfg(test)]
#[path = "local_health_tests.rs"]
pub(super) mod tests;
