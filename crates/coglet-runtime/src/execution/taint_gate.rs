//! Opt-in [`SessionTaint`] gate on surface adapter dispatch. Off unless the
//! trusted host calls [`RuntimeService::enable_session_taint`].
//!
//! Gated: the first preparation of a surface dispatch. The session dispatch
//! pump and the browser router's `next_act` hold a refused call, and the queue
//! behind it, until the host decides or its deadline passes; direct
//! preparation, including the browser APIs, returns the refusal. Retained bytes
//! were decided already and are reconciled unchanged.
//!
//! Not gated: hosted `take_dispatches`, receiver actions, and reads (their
//! arguments can carry data to an adapter after taint).
//!
//! Tainting: a successful adapter `read_reply`, an admitted adapter or hosted
//! event (or the read it carries) and a successful action outcome, adapter or
//! hosted. A receiver action's outcome goes to its remote caller, never to this
//! guest, and adds no taint here.
//!
//! Audit journal: a required record, so it fails closed. It is appended
//! synchronously under the service lock. A failed append commits and dispatches
//! nothing, the pump or `next_act` returns the error, a later attempt is
//! evaluated and journaled again, and an approval spent on the failed attempt
//! is gone. An append that blocks is NOT bounded here: it stalls every caller
//! of this runtime until it returns, so the host must bound its own appends.
//!
//! Taint and approvals live in this process only. A host that reopens a journal
//! must restore labels with `record_sensitive_read` before it attaches a session.
use super::*;
use crate::session_taint::{AuditEvent, AuditJournal, Call, InterceptError, SessionTaint, Sink};
use std::collections::BTreeSet;

const REFUSED: &str = "permission_denied: session taint refused external dispatch";

/// `None` for a call the gate holds, for dispatchers that keep it queued in
/// call order until the host decides or its deadline passes.
pub(super) fn held(prepared: Result<Vec<u8>>) -> Result<Option<Vec<u8>>> {
    match prepared {
        Err(e) if e == REFUSED => Ok(None),
        bytes => bytes.map(Some),
    }
}

/// Trusted host classification, by catalog operation or event name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionTaintPolicy {
    /// Name of a sensitive read, event or action to its taint label.
    pub sensitive: BTreeMap<String, String>,
    /// Actions that write outside the host. All others are internal.
    pub external_sinks: BTreeSet<String>,
}

struct HostJournal(Box<dyn AuditJournal<Error = String> + Send>);

impl AuditJournal for HostJournal {
    type Error = String;
    fn append(&mut self, event: &AuditEvent) -> Result<()> {
        self.0.append(event)
    }
}

pub(super) struct TaintGate {
    gate: SessionTaint,
    policy: SessionTaintPolicy,
    journal: HostJournal,
    /// Refused (surface, action ID) pairs, so that retries are not journaled
    /// again; an ID's intent never changes. Cleared by anything that can change
    /// a decision.
    refused: BTreeSet<(String, String)>,
}

impl TaintGate {
    fn call(&self, surface: &str, intent: &Value) -> Result<Call> {
        let operation = intent["capability"].as_str().ok_or("missing capability")?;
        Ok(Call {
            id: intent["id"].as_str().ok_or("missing action ID")?.to_owned(),
            adapter: surface.to_owned(),
            operation: operation.to_owned(),
            sink: if self.policy.external_sinks.contains(operation) {
                Sink::External
            } else {
                Sink::Internal
            },
            payload: cbor(intent)?,
        })
    }
}

impl RuntimeService {
    /// Gate this session's surface dispatches. `journal` is the host's audit
    /// journal. Once enabled it cannot be replaced, which would forget taint.
    pub fn enable_session_taint(
        &mut self,
        gate: SessionTaint,
        policy: SessionTaintPolicy,
        journal: Box<dyn AuditJournal<Error = String> + Send>,
    ) -> Result<()> {
        if self.taint.is_some() {
            return Err("conflict: session taint already enabled".into());
        }
        self.taint = Some(TaintGate {
            gate,
            policy,
            journal: HostJournal(journal),
            refused: BTreeSet::new(),
        });
        Ok(())
    }

    /// Trusted host access for declassification, approval and mode changes.
    /// Never expose this to a guest or an adapter.
    pub fn session_taint(&mut self) -> Option<&mut SessionTaint> {
        self.taint.as_mut().map(|taint| {
            taint.refused.clear();
            &mut taint.gate
        })
    }

    /// The exact request the gate evaluates for a pending action, for the host
    /// to show for consent and pass to `approve_out_of_band`.
    pub fn session_taint_call(&self, surface: &str, id: &str) -> Result<Call> {
        let taint = self.taint.as_ref().ok_or("session taint is not enabled")?;
        let intent = self
            .dispatch_snapshot()
            .pending_actions
            .get(id)
            .ok_or("action is not durably pending")?;
        taint.call(surface, intent)
    }

    /// Record taint BEFORE the observation named `name` is published.
    pub(crate) fn taint_observation(&mut self, name: &str) {
        if let Some(taint) = &mut self.taint
            && let Some(label) = taint.policy.sensitive.get(name)
        {
            taint.gate.record_sensitive_read(label.clone());
            taint.refused.clear();
        }
    }

    /// Record a successful action result before it reaches the inbox.
    pub(super) fn taint_outcome(&mut self, outcome: &Value, operation: &str) {
        if outcome["status"] == "succeeded" {
            self.taint_observation(operation);
        }
    }

    /// `next_act`'s form of the deadline release in `next_dispatch`, so that a
    /// held call does not stay at the head of its queue. Only with the gate on.
    /// True when the unprepared action `id` is terminal, after rejecting it if
    /// its deadline has passed.
    #[cfg(feature = "device")]
    pub(super) fn release_expired_hold(&mut self, id: &str, now: u64) -> Result<bool> {
        if self.taint.is_none()
            || self.state.dispatches.contains_key(id)
            || !self.managed_running()
            || self.state.runtime.unresolved_attempt.is_some()
        {
            return Ok(false);
        }
        let Some(action) = self.dispatch_snapshot().pending_actions.get(id).cloned() else {
            return Ok(true);
        };
        if action["deadline"].as_u64().is_none_or(|d| d > now) {
            return Ok(false);
        }
        self.reject_action(&action, now, "deadline_exceeded")?;
        Ok(true)
    }

    /// Call last, so only an otherwise dispatchable call spends an approval.
    pub(super) fn check_session_taint(
        &mut self,
        session: &crate::SurfaceSession,
        intent: &Value,
        now: u64,
    ) -> Result<()> {
        let Some(taint) = &mut self.taint else {
            return Ok(());
        };
        let call = taint.call(session.surface(), intent)?;
        let key = (call.adapter.clone(), call.id.clone());
        if taint.refused.contains(&key) {
            return Err(REFUSED.into());
        }
        let owner = intent["coglet"].as_str().ok_or("missing owner")?;
        let static_grant = session
            .authorize(owner, &call.operation, "action", now)
            .is_ok();
        match taint
            .gate
            .intercept(&call, static_grant, &mut taint.journal)
        {
            Ok(_) => Ok(()),
            Err(InterceptError::Rejected(_)) => {
                taint.refused.insert(key);
                Err(REFUSED.into())
            }
            Err(InterceptError::Journal(e)) => Err(format!("session taint audit failed: {e}")),
        }
    }
}

#[cfg(all(test, feature = "device"))]
#[path = "../taint_gate_tests.rs"]
mod tests;
