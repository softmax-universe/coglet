//! Trusted-local probation decisions in the existing hub Store.
//!
//! The operator schedules checks and provisions the ordinary and reserved Unix
//! sockets. A decision confers no activation, rollback, stop or lease authority.
//! Successful checks publish local lifecycle state and historical code custody.
mod clock_evidence;
mod lifecycle;
use super::dispatch::{custody, patch_request};
use super::local_applied::{ActivationKind, AppliedAttestation, AppliedClient};
use super::local_emergency::{EmergencyClient, Revocation};
use super::local_health::{
    AttemptFence, HealthClient, HealthClock, HealthCounters, HealthObservation, HealthSample,
    Lifecycle, OutputLeaseState,
};
use super::{LastSample, Policy, Probation, ProbationDecision, ProbationLimits, ProbationSample};
use super::{PromotionAuthority, admission, dispatch_check};
use crate::{Error, Kernel, Result, audit};
use clock_evidence::ClockEvidence;
use coglet_proto::{authority::patches::PatchOperation, wire};
use iroh::EndpointId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS promotion_probation_checks(
            operation TEXT PRIMARY KEY NOT NULL CHECK(length(operation)=32 AND operation NOT GLOB '*[^0-9a-f]*'),
            binding BLOB NOT NULL CHECK(typeof(binding)='blob' AND length(binding) BETWEEN 1 AND 8192),
            pending TEXT CHECK(pending IS NULL OR (length(pending)=32 AND pending NOT GLOB '*[^0-9a-f]*')),
            poisoned INTEGER NOT NULL CHECK(poisoned IN (0,1) AND (poisoned=0 OR pending IS NOT NULL)));
         CREATE TABLE IF NOT EXISTS promotion_probation_pins(
            operation TEXT PRIMARY KEY NOT NULL CHECK(length(operation)=32 AND operation NOT GLOB '*[^0-9a-f]*'),
            policy BLOB NOT NULL CHECK(typeof(policy)='blob' AND length(policy) BETWEEN 1 AND 65536),
            applied BLOB NOT NULL CHECK(typeof(applied)='blob' AND length(applied) BETWEEN 1 AND 65536));
         CREATE TABLE IF NOT EXISTS promotion_probation_history(
            sequence INTEGER PRIMARY KEY, operation TEXT NOT NULL CHECK(length(operation)=32 AND operation NOT GLOB '*[^0-9a-f]*'),
            token TEXT NOT NULL UNIQUE CHECK(length(token)=32 AND token NOT GLOB '*[^0-9a-f]*'),
            decision TEXT NOT NULL CHECK(decision IN ('observing','stable','rollback_required')),
            snapshot BLOB CHECK(snapshot IS NULL OR (typeof(snapshot)='blob' AND length(snapshot) BETWEEN 1 AND 8192)),
            health BLOB CHECK(health IS NULL OR (typeof(health)='blob' AND length(health) BETWEEN 1 AND 65536)),
            revoke BLOB CHECK(revoke IS NULL OR (typeof(revoke)='blob' AND length(revoke) BETWEEN 1 AND 65536)),
            CHECK((decision='rollback_required' AND revoke IS NOT NULL)
                OR (decision!='rollback_required' AND revoke IS NULL AND snapshot IS NOT NULL AND health IS NOT NULL)));
         CREATE INDEX IF NOT EXISTS promotion_probation_history_by_operation
            ON promotion_probation_history(operation,sequence);
         CREATE TRIGGER IF NOT EXISTS promotion_probation_checks_no_replace
            BEFORE INSERT ON promotion_probation_checks
            WHEN EXISTS(SELECT 1 FROM promotion_probation_checks WHERE operation=NEW.operation)
            BEGIN SELECT RAISE(ABORT,'retained probation check'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_checks_identity
            BEFORE UPDATE ON promotion_probation_checks
            WHEN NEW.operation IS NOT OLD.operation OR NEW.binding IS NOT OLD.binding
              OR NEW.poisoned < OLD.poisoned
              OR (OLD.pending IS NOT NULL AND NEW.pending IS NULL AND NOT EXISTS(
                   SELECT 1 FROM promotion_probation_history
                   WHERE operation=OLD.operation AND token=OLD.pending))
              OR (OLD.pending IS NOT NULL AND NEW.pending IS NOT NULL AND NEW.pending IS NOT OLD.pending)
            BEGIN SELECT RAISE(ABORT,'pinned probation check'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_checks_no_delete
            BEFORE DELETE ON promotion_probation_checks
            BEGIN SELECT RAISE(ABORT,'retained probation check'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_pins_no_replace
            BEFORE INSERT ON promotion_probation_pins
            WHEN EXISTS(SELECT 1 FROM promotion_probation_pins WHERE operation=NEW.operation)
            BEGIN SELECT RAISE(ABORT,'retained probation pins'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_pins_no_update
            BEFORE UPDATE ON promotion_probation_pins
            BEGIN SELECT RAISE(ABORT,'immutable probation pins'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_pins_no_delete
            BEFORE DELETE ON promotion_probation_pins
            BEGIN SELECT RAISE(ABORT,'retained probation pins'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_history_no_replace
            BEFORE INSERT ON promotion_probation_history
            WHEN EXISTS(SELECT 1 FROM promotion_probation_history WHERE sequence=NEW.sequence OR token=NEW.token)
              OR EXISTS(SELECT 1 FROM promotion_probation_history WHERE operation=NEW.operation AND decision!='observing')
              OR NOT EXISTS(SELECT 1 FROM promotion_probation_checks
                  WHERE operation=NEW.operation AND pending=NEW.token
                    AND (poisoned=0 OR NEW.decision='rollback_required'))
            BEGIN SELECT RAISE(ABORT,'invalid probation history transition'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_history_no_update
            BEFORE UPDATE ON promotion_probation_history
            BEGIN SELECT RAISE(ABORT,'immutable probation history'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_probation_history_no_delete
            BEFORE DELETE ON promotion_probation_history
            BEGIN SELECT RAISE(ABORT,'retained probation history'); END;",
    )?;
    lifecycle::initialize(db)
}

/// Immutable operator-selected operation, device, and local clients. The clients
/// must agree on socket path, UID, principal, actor, target and ticket. The begin
/// check independently verifies original scope and code against hub custody.
#[derive(Clone)]
pub struct ProbationSupervisor {
    pub(super) operation: String,
    device: EndpointId,
    applied: AppliedClient,
    pub(super) emergency: EmergencyClient,
    binding: Vec<u8>,
}

impl ProbationSupervisor {
    pub fn new(
        operation: &str,
        device: EndpointId,
        applied: AppliedClient,
        emergency: EmergencyClient,
    ) -> Result<Self> {
        let a = applied.binding();
        let e = emergency.binding();
        dispatch_check::validate_ids(&a.target, operation)?;
        if a.socket != e.socket
            || a.producer_uid != e.producer_uid
            || a.principal != e.principal
            || a.actor != e.actor
            || a.target != e.target
            || a.ticket != e.ticket
            || operation == e.stop_operation_id
        {
            return Err(Error::Invalid);
        }
        let binding = serde_json::to_vec(&json!({
            "device": device.to_string(), "socket": a.socket.to_str().ok_or(Error::Invalid)?,
            "producer_uid": a.producer_uid, "principal": a.principal, "actor": a.actor,
            "target": a.target, "ticket": a.ticket, "generation": a.generation.to_string(),
            "commit": a.commit, "executable_sha256": a.executable_sha256, "router": a.router,
            "stop_operation": e.stop_operation_id,
        }))?;
        if binding.len() > 8192 {
            return Err(Error::Full);
        }
        Ok(Self {
            operation: operation.into(),
            device,
            applied,
            emergency,
            binding,
        })
    }
}

/// A committed historical decision for the pinned operation. A reserved
/// acknowledgement reports the closed output gate and its own durability only.
#[derive(Clone, Debug)]
pub enum SupervisionDecision {
    Observing,
    Stable,
    RollbackRequired(Revocation),
}

enum Mode {
    Begin(Arc<dyn PromotionAuthority>),
    Observe,
}

enum Claim {
    Owned(String),
    Unresolved(String),
}

type Clock = Arc<dyn Fn() -> Result<(String, u64)> + Send + Sync>;

fn clock_sample() -> Result<(String, u64)> {
    let (boot, micros) =
        coglet_runtime::supervisor_clock_sample().map_err(|_| Error::Unavailable)?;
    Ok((boot, micros / 1000))
}

impl Kernel {
    /// Begin local lifecycle supervision of an already applied code operation.
    /// Start requires fresh original dispatch eligibility and independent local
    /// applied and health evidence. This API does not activate code or arm a lease.
    pub async fn begin_promotion_probation(
        &self,
        supervisor: &ProbationSupervisor,
        authority: Arc<dyn PromotionAuthority>,
    ) -> Result<SupervisionDecision> {
        self.supervise_probation(supervisor, Mode::Begin(authority), Arc::new(clock_sample))
            .await
    }

    /// Observe and check together. Even an expiry check requires fresh authenticated
    /// health. A decision is historical and cannot authorize a subsequent effect.
    pub async fn check_promotion_probation(
        &self,
        supervisor: &ProbationSupervisor,
    ) -> Result<SupervisionDecision> {
        self.supervise_probation(supervisor, Mode::Observe, Arc::new(clock_sample))
            .await
    }

    async fn supervise_probation(
        &self,
        supervisor: &ProbationSupervisor,
        mode: Mode,
        clock: Clock,
    ) -> Result<SupervisionDecision> {
        let permit = self
            .probation
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Full)?;
        let driver = Driver {
            kernel: self.clone(),
            supervisor: supervisor.clone(),
            clock,
        };
        // Dropping the waiter leaves this bounded check running through its
        // socket deadlines and final commit. Process death leaves the guard.
        tokio::spawn(async move {
            let _permit = permit;
            driver.run(mode).await
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
}

struct Driver {
    kernel: Kernel,
    supervisor: ProbationSupervisor,
    clock: Clock,
}

impl Driver {
    async fn run(&self, mode: Mode) -> Result<SupervisionDecision> {
        let supervisor = self.supervisor.clone();
        let begin = matches!(mode, Mode::Begin(_));
        let claim = match self
            .kernel
            .work(move |s| Ok(claim(&mut s.store.db, &supervisor, s.hub, begin)))
            .await
        {
            Ok(Ok(claim)) => claim,
            Ok(Err(error @ (Error::Denied | Error::Invalid))) => return Err(error),
            Ok(Err(error)) | Err(error) => {
                // The Store may still hold a pending guard, and the failed
                // claim gives us no token we can use to record a decision.
                self.supervisor
                    .emergency
                    .revoke()
                    .await
                    .map_err(|_| Error::Unavailable)?;
                return Err(error);
            }
        };
        let token = match claim {
            Claim::Owned(token) => token,
            Claim::Unresolved(token) => {
                return self
                    .fence(
                        &token,
                        "uncompleted_or_inflight_check",
                        FailureEvidence::default(),
                    )
                    .await;
            }
        };
        let attestation = match self.supervisor.applied.attest().await {
            Ok(a) => a,
            Err(_) => {
                return self
                    .fence(&token, "applied_unavailable", FailureEvidence::default())
                    .await;
            }
        };
        let (_, activation, original) = attestation.health_pins();
        if activation.kind != ActivationKind::Code || original != self.supervisor.operation {
            return self
                .fence(
                    &token,
                    "wrong_applied_operation",
                    FailureEvidence::default(),
                )
                .await;
        }
        let (operation, guard) = (self.supervisor.operation.clone(), token.clone());
        let still_owned = self
            .kernel
            .work(move |s| {
                let tx = s.store.db.transaction()?;
                owned(&tx, &operation, &guard).map(|poisoned| !poisoned)
            })
            .await;
        if !matches!(still_owned, Ok(true)) {
            return self
                .fence(
                    &token,
                    "uncompleted_or_inflight_check",
                    FailureEvidence::default(),
                )
                .await;
        }
        let observation = match HealthClient::new(&attestation).observe().await {
            Ok(sample) => sample,
            Err(_) => {
                return self
                    .fence(&token, "health_unavailable", FailureEvidence::default())
                    .await;
            }
        };

        let evidence = observation.raw_reply().to_vec();
        let supervisor = self.supervisor.clone();
        let boundary = self.kernel.boundary.clone();
        let owned = token.clone();
        let clock = self.clock.clone();
        let result = self
            .kernel
            .work(move |s| {
                let _boundary = boundary.lock().map_err(|_| Error::Unavailable)?;
                let tx = s
                    .store
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let check = Check {
                    tx: &tx,
                    supervisor: &supervisor,
                    token: &owned,
                    attestation: &attestation,
                    observation: &observation,
                };
                let result = check.evaluate(mode, s.hub, s.clock.as_ref(), clock)?;
                tx.commit()?;
                Ok(result)
            })
            .await;
        match result {
            Ok(Evaluation::Committed(decision)) => Ok(decision),
            Ok(Evaluation::Fence(reason, snapshot, pins, clock)) => {
                self.fence(
                    &token,
                    reason,
                    FailureEvidence {
                        health: Some(evidence),
                        snapshot,
                        pins,
                        clock,
                        ..Default::default()
                    },
                )
                .await
            }
            Err(error) => {
                self.fence(
                    &token,
                    "check_unavailable",
                    FailureEvidence {
                        health: Some(evidence),
                        retain_guard: matches!(
                            error,
                            Error::Storage(_)
                                | Error::Unavailable
                                | Error::Full
                                | Error::Encoding(_)
                        ),
                        ..Default::default()
                    },
                )
                .await
            }
        }
    }

    async fn fence(
        &self,
        token: &str,
        reason: &'static str,
        evidence: FailureEvidence,
    ) -> Result<SupervisionDecision> {
        // No failure decision or diagnostic is written until this reserved
        // exchange acknowledges the closed gate. A refused exchange leaves
        // the precommitted guard intact.
        let (ack, raw) = self
            .supervisor
            .emergency
            .revoke_with_evidence()
            .await
            .map_err(|_| Error::Unavailable)?;
        let (supervisor, token) = (self.supervisor.clone(), token.to_owned());
        let (guarded, matched) = self
            .kernel
            .work(move |s| {
                let tx = s
                    .store
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let operation = &supervisor.operation;
                let poisoned = owned(&tx, operation, &token)?;
                let guarded = poisoned || evidence.retain_guard;
                // Another reserved exchange may already have durably contained
                // this same poisoned check. It could not clear the guard.
                if latest(&tx, operation)?.is_some_and(|row| row.decision == "rollback_required") {
                    return Ok((true, false));
                }
                let current = lifecycle::Current::load(&tx, &supervisor)?;
                if let Some(current) = &current {
                    current.transition(&tx, "rollback_required")?;
                }
                if !guarded && let Some(pins) = &evidence.pins {
                    pins.retain(&tx, operation)?;
                }
                record(
                    &tx,
                    operation,
                    &token,
                    Record {
                        decision: "rollback_required",
                        reason: Some(reason),
                        clock: evidence.clock.as_deref(),
                        snapshot: evidence.snapshot.as_deref(),
                        health: evidence.health.as_deref(),
                        revoke: Some(&raw),
                    },
                    !guarded,
                )?;
                tx.commit()?;
                Ok((guarded, current.is_some()))
            })
            .await?;
        if guarded {
            return Err(Error::Unavailable);
        }
        if !matched {
            return Err(Error::Denied);
        }
        Ok(SupervisionDecision::RollbackRequired(ack))
    }
}

fn claim(
    db: &mut Connection,
    supervisor: &ProbationSupervisor,
    hub: EndpointId,
    begin: bool,
) -> Result<Claim> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let op = &supervisor.operation;
    let saved: Option<(Vec<u8>, Option<String>)> = tx
        .query_row(
            "SELECT binding,pending FROM promotion_probation_checks WHERE operation=?1",
            [op],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((binding, pending)) = &saved {
        if *binding != supervisor.binding {
            return Err(Error::Denied);
        }
        if let Some(token) = pending {
            // Latch before releasing the writer so the old owner cannot race
            // a reserved request and publish a successful decision.
            lifecycle::written(tx.execute(
                "UPDATE promotion_probation_checks SET poisoned=1 WHERE operation=?1",
                [op],
            )?)?;
            tx.commit()?;
            return Ok(Claim::Unresolved(token.clone()));
        }
        if begin || latest(&tx, op)?.is_none_or(|row| row.decision != "observing") {
            return Err(Error::Denied);
        }
    } else {
        if !begin || supervisor.applied.binding().router != hub.to_string() {
            return Err(Error::Denied);
        }
        lifecycle::Current::load(&tx, supervisor)?
            .ok_or(Error::Denied)?
            .require_phase("activating")?;
        let (attempt, _) = applied_dispatch(&tx, op)?;
        let request = attempt.request()?;
        let binding = supervisor.applied.binding();
        if request["target"] != binding.target
            || request["correlation_id"] != *op
            || request["context"]["actor"] != binding.actor
            || request["context"]["ticket"].as_str() != binding.ticket.as_deref()
        {
            return Err(Error::Denied);
        }
    }
    let token = admission::id();
    if saved.is_some() {
        lifecycle::written(tx.execute(
            "UPDATE promotion_probation_checks SET pending=?2 WHERE operation=?1",
            params![op, token],
        )?)?;
    } else {
        lifecycle::written(tx.execute(
            "INSERT INTO promotion_probation_checks VALUES (?1,?2,?3,0)",
            params![op, supervisor.binding, token],
        )?)?;
    }
    tx.commit()?;
    Ok(Claim::Owned(token))
}

fn applied_dispatch(tx: &Transaction<'_>, op: &str) -> Result<(custody::Attempt, Value)> {
    let attempt = custody::attempt(tx, op)?.ok_or(Error::Denied)?;
    let terminal = custody::terminal(tx, op)?.ok_or(Error::Denied)?;
    if terminal["result"]["state"] != "applied" {
        return Err(Error::Denied);
    }
    Ok((attempt, terminal))
}

fn owned(tx: &Transaction<'_>, op: &str, token: &str) -> Result<bool> {
    tx.query_row(
        "SELECT poisoned FROM promotion_probation_checks WHERE operation=?1 AND pending=?2",
        params![op, token],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(Error::Denied)
}

struct History {
    decision: String,
    snapshot: Option<Vec<u8>>,
    health: Option<Vec<u8>>,
}

fn latest(tx: &Transaction<'_>, op: &str) -> Result<Option<History>> {
    Ok(tx
        .query_row(
            "SELECT decision,snapshot,health FROM promotion_probation_history
         WHERE operation=?1 ORDER BY sequence DESC LIMIT 1",
            [op],
            |r| {
                Ok(History {
                    decision: r.get(0)?,
                    snapshot: r.get(1)?,
                    health: r.get(2)?,
                })
            },
        )
        .optional()?)
}

struct Record<'a> {
    decision: &'static str,
    reason: Option<&'static str>,
    clock: Option<&'a ClockEvidence>,
    snapshot: Option<&'a [u8]>,
    health: Option<&'a [u8]>,
    revoke: Option<&'a [u8]>,
}

fn record(tx: &Transaction<'_>, op: &str, token: &str, r: Record<'_>, clear: bool) -> Result<()> {
    lifecycle::written(tx.execute(
        "INSERT INTO promotion_probation_history(operation,token,decision,snapshot,health,revoke)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![op, token, r.decision, r.snapshot, r.health, r.revoke],
    )?)?;
    let mut entry = json!({
        "method":"operator.promotion_probation","operation_id":op,
        "outcome":r.decision,"reason":r.reason
    });
    if let Some(clock) = r.clock {
        entry["clock_comparison"] = serde_json::to_value(clock)?;
    }
    audit(tx, entry)?;
    if clear {
        let n = tx.execute(
            "UPDATE promotion_probation_checks SET pending=NULL
             WHERE operation=?1 AND pending=?2 AND poisoned=0",
            params![op, token],
        )?;
        if n != 1 {
            return Err(Error::Unavailable);
        }
    }
    Ok(())
}

#[derive(Default)]
struct FailureEvidence {
    health: Option<Vec<u8>>,
    snapshot: Option<Vec<u8>>,
    pins: Option<StartPins>,
    retain_guard: bool,
    clock: Option<Box<ClockEvidence>>,
}

struct StartPins {
    policy: Vec<u8>,
    applied: Vec<u8>,
}

impl StartPins {
    fn retain(&self, tx: &Transaction<'_>, op: &str) -> Result<()> {
        lifecycle::written(tx.execute(
            "INSERT INTO promotion_probation_pins VALUES (?1,?2,?3)",
            params![op, self.policy, self.applied],
        )?)
    }
}

enum Evaluation {
    Committed(SupervisionDecision),
    Fence(
        &'static str,
        Option<Vec<u8>>,
        Option<StartPins>,
        Option<Box<ClockEvidence>>,
    ),
}

struct Check<'a> {
    tx: &'a Transaction<'a>,
    supervisor: &'a ProbationSupervisor,
    token: &'a str,
    attestation: &'a AppliedAttestation,
    observation: &'a HealthObservation,
}

impl Check<'_> {
    fn evaluate(
        &self,
        mode: Mode,
        hub: EndpointId,
        unix_clock: &dyn Fn() -> Option<u64>,
        clock: Clock,
    ) -> Result<Evaluation> {
        let op = &self.supervisor.operation;
        if owned(self.tx, op, self.token)? {
            return Ok(Evaluation::Fence(
                "uncompleted_or_inflight_check",
                None,
                None,
                None,
            ));
        }
        let begin = matches!(mode, Mode::Begin(_));
        let current = lifecycle::Current::load(self.tx, self.supervisor)?
            .ok_or(Error::Denied)?
            .require_phase(if begin { "activating" } else { "probation" })?;
        // Diagnostic duration only, never an authority or health clock.
        let eligibility_started = std::time::Instant::now();
        let (initial, previous) = match mode {
            Mode::Begin(authority) => {
                let (policy, document) = self.verify_begin(hub, unix_clock, authority.as_ref())?;
                let pins = StartPins {
                    policy: document,
                    applied: self.attestation.raw_reply().to_vec(),
                };
                (Some((policy, pins)), None)
            }
            Mode::Observe => (None, Some(self.previous()?)),
        };
        let eligibility_micros = eligibility_started.elapsed().as_micros();
        let mut clock_evidence = None;
        let result = self.reduce(
            initial.as_ref().map(|(policy, _)| policy),
            previous,
            clock,
            &mut clock_evidence,
        );
        if let Some(evidence) = clock_evidence.as_mut() {
            evidence.set_eligibility_micros(eligibility_micros);
        }
        let pins = initial.map(|(_, pins)| pins);
        let (decision, snapshot) = match result {
            Ok(result) => result,
            Err(reason) => return Ok(Evaluation::Fence(reason, None, pins, clock_evidence)),
        };
        let snapshot = serde_json::to_vec(&snapshot)?;
        if decision == ProbationDecision::Rollback {
            return Ok(Evaluation::Fence(
                "probation_limit",
                Some(snapshot),
                pins,
                None,
            ));
        }
        if let Some(pins) = pins {
            pins.retain(self.tx, op)?;
            current.transition(self.tx, "probation")?;
        }
        let (name, decision) = match decision {
            ProbationDecision::Stable => ("stable", SupervisionDecision::Stable),
            _ => ("observing", SupervisionDecision::Observing),
        };
        if name == "stable" {
            current.transition(self.tx, "stable")?;
        }
        record(
            self.tx,
            op,
            self.token,
            Record {
                decision: name,
                reason: None,
                clock: None,
                snapshot: Some(&snapshot),
                health: Some(self.observation.raw_reply()),
                revoke: None,
            },
            true,
        )?;
        if name == "stable" {
            current.retain_lkg(self.tx, self.supervisor, self.token)?;
        }
        Ok(Evaluation::Committed(decision))
    }

    fn reduce(
        &self,
        policy: Option<&Policy>,
        previous: Option<(Snapshot, HealthClock)>,
        clock: Clock,
        clock_evidence: &mut Option<Box<ClockEvidence>>,
    ) -> std::result::Result<(ProbationDecision, Snapshot), &'static str> {
        // Sampling here includes all pre-writer wait, socket reads, and
        // original eligibility checks. Peer time is used only to reject stale
        // or incompatible evidence in the same native boot domain.
        let (boot, now) = clock().map_err(|_| "clock_unavailable")?;
        if boot.is_empty() || boot.len() > 128 {
            return Err("clock_unavailable");
        }
        let sample = self.observation.result();
        let mut reducer = match (policy, &previous) {
            (Some(policy), None) => {
                Probation::start(policy, &boot, now, sample.generation, &sample.commit)
                    .map_err(|_| "invalid_clock_window")?
            }
            (None, Some((snapshot, _))) => snapshot.reducer.clone(),
            _ => return Err("missing_probation_pins"),
        };
        if sample.clock().supervisor_boot != boot
            || reducer.epoch != boot
            || now < reducer.last_now
            || now
                .checked_sub(sample.clock().continuous_millis)
                .is_none_or(|age| age >= reducer.limits.health_timeout_ms)
        {
            *clock_evidence = Some(Box::new(ClockEvidence::capture(
                &boot,
                now,
                &sample.clock().supervisor_boot,
                sample.clock().continuous_millis,
                &reducer.epoch,
                reducer.last_now,
                reducer.limits.health_timeout_ms,
            )));
            return Err("health_clock_epoch_or_age");
        }
        if let Some((snapshot, previous_clock)) = &previous
            && !snapshot.water.advances(sample, previous_clock)
        {
            return Err("health_domain_or_order");
        }
        if sample.lifecycle == Lifecycle::Faulted
            || sample.attempt_fence == AttemptFence::Uncertain
            || matches!(
                sample.output_lease_state,
                OutputLeaseState::Revoked | OutputLeaseState::Uncertain
            )
            || sample.code_pending
        {
            return Err("runtime_fault_or_uncertainty");
        }

        // A closed gate is insufficient evidence of healthy enabled operation.
        // This conservative choice applies to all policies in this slice.
        let healthy = sample.lifecycle == Lifecycle::Running
            && sample.output_lease_state == OutputLeaseState::Enabled;
        if policy.is_some() && !healthy {
            return Err("initial_health_not_enabled_running");
        }
        let decision = reducer.observe_ordered(
            &boot,
            now,
            &ProbationSample {
                coglet: sample.target.clone(),
                generation: sample.generation,
                commit: sample.commit.clone(),
                observed_at_ms: now,
                healthy,
                step_failures: sample.counters().failed,
                budget_violations: sample.counters().budget_exceeded,
            },
            true,
        );
        Ok((
            decision,
            Snapshot {
                reducer,
                water: Water::from(sample),
            },
        ))
    }

    fn verify_begin(
        &self,
        hub: EndpointId,
        unix_clock: &dyn Fn() -> Option<u64>,
        authority: &dyn PromotionAuthority,
    ) -> Result<(Policy, Vec<u8>)> {
        let b = self.supervisor.applied.binding();
        let op = &self.supervisor.operation;
        let checked = dispatch_check::check(
            self.tx,
            &b.target,
            op,
            self.supervisor.device,
            authority,
            hub,
            unix_clock,
            true,
        )?;
        let (attempt, terminal) = applied_dispatch(self.tx, op)?;
        let request = patch_request(&b.target, op, &checked);
        attempt.matches(&request, &checked.sha256)?;
        let original = PatchOperation::new(hub, &request).map_err(|_| Error::Denied)?;
        let attested = self.attestation.result();
        let code = &attested["code"];
        let mut scope = checked.context;
        scope["method"] = json!("manage.patch");
        if code["scope"] != scope
            || code["intent"] != original.intent()
            || wire::encode(&code["patch"]).map_err(|_| Error::Invalid)? != checked.bundle
            || attested["receipt"] != terminal["result"]
        {
            return Err(Error::Denied);
        }
        Ok((checked.policy, checked.policy_document))
    }

    fn previous(&self) -> Result<(Snapshot, HealthClock)> {
        let op = &self.supervisor.operation;
        let original: Vec<u8> = self.tx.query_row(
            "SELECT applied FROM promotion_probation_pins WHERE operation=?1",
            [op],
            |r| r.get(0),
        )?;
        let original: Value = serde_json::from_slice(&original)?;
        let old = &original["result"];
        let current = self.attestation.result();
        if original["daemon_instance"] != self.attestation.daemon_instance()
            || old["code"] != current["code"]
            || old["boundary"] != current["boundary"]
            || old["receipt"] != current["receipt"]
        {
            return Err(Error::Denied);
        }
        let row = latest(self.tx, op)?.ok_or(Error::Denied)?;
        if row.decision != "observing" {
            return Err(Error::Denied);
        }
        let snapshot: Snapshot = serde_json::from_slice(&row.snapshot.ok_or(Error::Invalid)?)?;
        let wire: Value = serde_json::from_slice(&row.health.ok_or(Error::Invalid)?)?;
        let clock = serde_json::from_value(wire["result"]["clock"].clone())?;
        Ok((snapshot, clock))
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    #[serde(with = "Reducer")]
    reducer: Probation,
    water: Water,
}

// The peer wire and original signed documents retain exact numeric encodings.
// Local normalized state uses canonical decimal strings for all u64 counters.
#[derive(Serialize, Deserialize)]
#[serde(remote = "Probation")]
struct Reducer {
    coglet: String,
    limits: ProbationLimits,
    epoch: String,
    #[serde(with = "decimal")]
    generation: u64,
    commit: String,
    #[serde(with = "decimal")]
    started_at: u64,
    #[serde(with = "decimal")]
    expires_at: u64,
    #[serde(with = "decimal")]
    last_now: u64,
    last_sample: Option<LastSample>,
    #[serde(with = "decimal")]
    consecutive_failures: u64,
    #[serde(with = "decimal")]
    step_failures: u64,
    #[serde(with = "decimal")]
    budget_violations: u64,
    decision: ProbationDecision,
}

#[derive(Serialize, Deserialize)]
struct Water {
    producer: String,
    #[serde(with = "decimal")]
    sequence: u64,
    #[serde(with = "decimal")]
    attempted: u64,
    #[serde(with = "decimal")]
    committed: u64,
    #[serde(with = "decimal")]
    failed: u64,
    #[serde(with = "decimal")]
    budget_exceeded: u64,
}

impl From<&HealthSample> for Water {
    fn from(sample: &HealthSample) -> Self {
        let c = sample.counters();
        Self {
            producer: sample.producer_instance.clone(),
            sequence: sample.observation_sequence,
            attempted: c.attempted,
            committed: c.committed,
            failed: c.failed,
            budget_exceeded: c.budget_exceeded,
        }
    }
}

impl Water {
    fn advances(&self, sample: &HealthSample, previous: &HealthClock) -> bool {
        let counters = HealthCounters {
            attempted: self.attempted,
            committed: self.committed,
            failed: self.failed,
            budget_exceeded: self.budget_exceeded,
        };
        let next = sample.clock();
        self.producer == sample.producer_instance
            && self.sequence < sample.observation_sequence
            && counters.precedes(sample.counters())
            && previous.same_domain(next)
            && previous.continuous_millis <= next.continuous_millis
            && previous.logical_millis <= next.logical_millis
            && previous.runtime_boundary_millis <= next.runtime_boundary_millis
    }
}

pub(super) mod decimal {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(value: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let text = String::deserialize(d)?;
        let value = text.parse::<u64>().map_err(D::Error::custom)?;
        if value.to_string() != text {
            return Err(D::Error::custom("noncanonical uint64"));
        }
        Ok(value)
    }
}

#[cfg(test)]
#[path = "durable_probation_tests.rs"]
mod tests;
