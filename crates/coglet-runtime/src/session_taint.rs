//! Host-owned, session-local information-flow policy; no wire or Router changes.
//!
//! Construct one gate per session and retain it for the session's entire lifetime.
//! The trusted host classifies reads/sinks, checks static grants, and alone calls
//! `record_sensitive_read`, `declassify`, and `approve_out_of_band`. These APIs
//! are not guest authority and must never be populated from guest assertions.
//! This module does not authenticate approvals, sign events, or provide durable
//! storage: the host supplies its existing authenticated approval and journal
//! boundaries. An `Ok` journal append must mean the event is committed before
//! the host executes a permitted call. No call payload is included in events.

use std::collections::{BTreeMap, BTreeSet};

pub const POLICY_KIND: &str = "session-taint";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Observe,
    Enforce,
}

/// Classification comes from trusted adapter configuration, not call contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sink {
    Internal,
    External,
}

/// Exact host-normalized request. Approvals bind every field, including payload.
/// Keep this unchanged between interception and execution; a permit is not a
/// transferable capability for a different request or a later invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    pub adapter: String,
    pub operation: String,
    pub sink: Sink,
    pub payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Clean,
    InternalSink,
    OutOfBandApproval,
    TaintedExternalWrite,
    StaticGrantDenied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Allowed,
    WouldReject,
    Rejected,
}

/// Journal metadata deliberately excludes payload bytes and sensitive labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEvent {
    pub session: String,
    pub call_id: String,
    pub mode: Mode,
    pub reason: Reason,
    pub outcome: Outcome,
    pub taint_count: usize,
}

/// Implement with the host's append-only journal. Errors always prevent dispatch,
/// including in observe mode; a failed audit must not become an unaudited allow.
pub trait AuditJournal {
    type Error;
    fn append(&mut self, event: &AuditEvent) -> Result<(), Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum InterceptError<E> {
    Rejected(Reason),
    Journal(E),
}

#[derive(Debug, PartialEq, Eq)]
pub struct UnknownPolicyKind(pub String);

/// Sticky taint and one-shot approvals for exactly one session. Not Clone: a
/// forked gate could otherwise replay approvals or forget subsequent reads.
#[derive(Debug)]
pub struct SessionTaint {
    session: String,
    mode: Mode,
    labels: BTreeSet<String>,
    approvals: BTreeMap<String, Call>,
}

impl SessionTaint {
    /// Fail startup on unsupported kinds, even when configured to observe.
    pub fn new(session: String, kind: &str, mode: Mode) -> Result<Self, UnknownPolicyKind> {
        if kind != POLICY_KIND {
            return Err(UnknownPolicyKind(kind.to_owned()));
        }
        Ok(Self {
            session,
            mode,
            labels: BTreeSet::new(),
            approvals: BTreeMap::new(),
        })
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    pub fn taint_labels(&self) -> &BTreeSet<String> {
        &self.labels
    }

    /// Call before exposing a sensitive observation to the guest. Every read
    /// invalidates outstanding approvals, including a reread of the same label.
    pub fn record_sensitive_read(&mut self, label: String) {
        self.labels.insert(label);
        self.approvals.clear();
    }

    /// Trusted explicit declassification only; never inferred from payload text.
    /// Declassifying one source does not clear any other source's taint.
    pub fn declassify(&mut self, label: &str) -> bool {
        self.approvals.clear();
        self.labels.remove(label)
    }

    /// Register an authenticated host approval for this exact request, once.
    /// This does not remove taint or bypass the static-grant check. The host
    /// must obtain fresh out-of-band consent, not a boolean from the guest.
    pub fn approve_out_of_band(&mut self, call: &Call) {
        self.approvals.insert(call.id.clone(), call.clone());
    }

    /// Evaluate and journal before dispatch. Observe relaxes only the taint
    /// policy, never static grants. A matching approval is consumed on attempt,
    /// even if journaling fails. Mismatched requests consume it too, fail closed.
    pub fn intercept<J: AuditJournal>(
        &mut self,
        call: &Call,
        static_grant: bool,
        journal: &mut J,
    ) -> Result<Outcome, InterceptError<J::Error>> {
        let approved = self.approvals.remove(&call.id).as_ref() == Some(call);
        let reason = if !static_grant {
            Reason::StaticGrantDenied
        } else if self.labels.is_empty() {
            Reason::Clean
        } else if call.sink == Sink::Internal {
            Reason::InternalSink
        } else if approved {
            Reason::OutOfBandApproval
        } else {
            Reason::TaintedExternalWrite
        };
        let outcome = match reason {
            Reason::StaticGrantDenied => Outcome::Rejected,
            Reason::TaintedExternalWrite if self.mode == Mode::Enforce => Outcome::Rejected,
            Reason::TaintedExternalWrite => Outcome::WouldReject,
            _ => Outcome::Allowed,
        };
        journal
            .append(&AuditEvent {
                session: self.session.clone(),
                call_id: call.id.clone(),
                mode: self.mode,
                reason,
                outcome,
                taint_count: self.labels.len(),
            })
            .map_err(InterceptError::Journal)?;
        if outcome == Outcome::Rejected {
            Err(InterceptError::Rejected(reason))
        } else {
            Ok(outcome)
        }
    }
}
