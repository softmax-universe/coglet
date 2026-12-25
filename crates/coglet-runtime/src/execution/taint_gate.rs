//! Opt-in [`SessionTaint`] gate on surface adapter dispatch. Off unless the
//! trusted host calls [`RuntimeService::enable_session_taint`].
//!
//! Gated: the first preparation of a surface dispatch. The session dispatch
//! pump and the browser router's `next_act` hold a refused call; direct
//! preparation, including the browser APIs, returns the refusal. Retained bytes
//! were decided already and are reconciled unchanged. Not gated: hosted
//! `take_dispatches` and receiver actions.
//!
//! Tainting: a successful adapter `read_reply`, an admitted adapter event (or
//! the read it carries) and a successful action outcome.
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
    /// The refused call, so that pump retries are not journaled again. Cleared
    /// by anything that can change the decision.
    held: Option<Call>,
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
            held: None,
        });
        Ok(())
    }

    /// Trusted host access for declassification, approval and mode changes.
    /// Never expose this to a guest or an adapter.
    pub fn session_taint(&mut self) -> Option<&mut SessionTaint> {
        self.taint.as_mut().map(|taint| {
            taint.held = None;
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
            taint.held = None;
        }
    }

    /// Record a successful action result before it reaches the inbox.
    pub(super) fn taint_outcome(&mut self, outcome: &Value, operation: &str) {
        if outcome["status"] == "succeeded" {
            self.taint_observation(operation);
        }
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
        if taint.held.as_ref() == Some(&call) {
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
                taint.held = Some(call);
                Err(REFUSED.into())
            }
            Err(InterceptError::Journal(e)) => Err(format!("session taint audit failed: {e}")),
        }
    }
}
