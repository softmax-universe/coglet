//! Opt-in, trusted-local `ticket.submit` -> tested Candidate -> `ticket.result`.
//! Not a router wire implementation or the guest's private factory.ticket reducer.
//! The embedding authenticates source and provisions immutable reviewed source,
//! build pins and an authorized simulator/recorded-input corpus BEFORE admission.
//! No worker, live body, manage client, signing key, Store or provider is accepted.
use coglet_gate::{Attestation, Gate, GateVerdict, prediction::TryPrediction, rehearsal::Episode};
pub use coglet_hub::build::{BuildRequest, Profile, Target};
use coglet_hub::build::{Builder, Candidate as Build};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Submission {
    ticket: String,
    purpose: String,
    target: String,
    base: String,
    goal: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    ticket: String,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Unauthorized,
    Invalid,
    Conflict,
    Full,
    Missing,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Build,
    Rehearsal,
}
/// An unsigned compiled patch candidate with real offline native gate evidence.
/// Neither serializable pass claims nor source-worker reports can construct it.
pub struct Candidate {
    build: Build,
    pub revision: String,
    pub evidence: Attestation,
}
impl Candidate {
    pub fn compiled(&self) -> &Build {
        &self.build
    }
    pub fn provenance(&self) -> &serde_json::Value {
        self.build.provenance()
    }
    pub fn signing_invocations(&self) -> usize {
        self.build.signing_invocations().count()
    }
}
pub type Outcome = Result<Box<Candidate>, Failure>;
pub struct TicketResult {
    pub kind: &'static str,
    pub ticket: String,
    pub target: String,
    pub base: String,
    pub outcome: Outcome,
}
/// One bounded local session, not durable admission/recovery or an enabled host
/// endpoint. Retain/reconcile original ticket custody in the embedding before
/// starting work after restart. Never use a fresh session as retry-to-green.
pub struct PatchOnly {
    owner: String,
    target: String,
    base: String,
    builder: Builder,
    request: BuildRequest,
    gate: Gate,
    prediction: TryPrediction,
    results: BTreeMap<String, (Submission, TicketResult)>,
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl PatchOnly {
    /// Protected configuration only: callers cannot select source paths, tools,
    /// grants, profiles, predictions or corpus. Run on a bounded blocking worker.
    pub fn new(
        owner: String,
        base: String,
        target: Target,
        profile: Profile,
        request: BuildRequest,
        corpus: Vec<Episode>,
        prediction: TryPrediction,
    ) -> Result<Self, Refusal> {
        if owner.is_empty()
            || owner.len() > 1024
            || !hex(&base, 64)
            || corpus.is_empty()
            || corpus.len() > 16
            || corpus.iter().any(|e| {
                e.archive["records"]
                    .as_array()
                    .is_none_or(|r| r.is_empty() || r.len() > 10_000)
            })
            || serde_json::to_vec(&corpus)
                .map_err(|_| Refusal::Invalid)?
                .len()
                > 16 * 1024 * 1024
        {
            return Err(Refusal::Invalid);
        }
        prediction.validate().map_err(|_| Refusal::Invalid)?;
        Ok(Self {
            owner,
            base,
            target: target.coglet.clone(),
            builder: Builder::new(target, profile).map_err(|_| Refusal::Invalid)?,
            request,
            gate: Gate::new(corpus).map_err(|_| Refusal::Invalid)?,
            prediction,
            results: BTreeMap::new(),
        })
    }
    /// `source` must come from authenticated transport metadata, never payload.
    /// Explicit engineering typing is not semantic classification of prose: even
    /// malicious goal text has no actuator or self-apply path here.
    pub fn handle(
        &mut self,
        source: &str,
        method: &str,
        payload: &[u8],
    ) -> Result<&TicketResult, Refusal> {
        if source != self.owner {
            return Err(Refusal::Unauthorized);
        }
        if payload.len() > 8192 {
            return Err(Refusal::Full);
        }
        let ticket = match method {
            "ticket.submit" => {
                let s: Submission =
                    serde_json::from_slice(payload).map_err(|_| Refusal::Invalid)?;
                if !hex(&s.ticket, 32)
                    || s.purpose != "engineering"
                    || s.target != self.target
                    || s.base != self.base
                    || s.goal.trim().is_empty()
                    || s.goal.len() > 1024
                    || s.goal.chars().any(char::is_control)
                {
                    return Err(Refusal::Invalid);
                }
                if let Some((old, _)) = self.results.get(&s.ticket) {
                    if old != &s {
                        return Err(Refusal::Conflict);
                    }
                } else {
                    if self.results.len() >= 16 {
                        return Err(Refusal::Full);
                    }
                    let result = TicketResult {
                        kind: "ticket.result",
                        ticket: s.ticket.clone(),
                        target: s.target.clone(),
                        base: s.base.clone(),
                        outcome: self.build_and_test().map(Box::new),
                    };
                    self.results.insert(s.ticket.clone(), (s.clone(), result));
                }
                s.ticket
            }
            "ticket.result" => {
                serde_json::from_slice::<Query>(payload)
                    .map_err(|_| Refusal::Invalid)?
                    .ticket
            }
            _ => return Err(Refusal::Invalid),
        };
        self.results
            .get(&ticket)
            .map(|(_, r)| r)
            .ok_or(Refusal::Missing)
    }
    fn build_and_test(&self) -> Result<Candidate, Failure> {
        let build = self
            .builder
            .compile(&self.request)
            .map_err(|_| Failure::Build)?;
        let revision = build.code_revision().map_err(|_| Failure::Build)?;
        let rehearsal = self
            .gate
            .rehearse(build.wasm(), &self.prediction)
            .map_err(|_| Failure::Rehearsal)?;
        let GateVerdict::Approved(attestation) =
            self.gate.admit_candidate(coglet_gate::Candidate {
                wasm: build.wasm(),
                prediction: Some(&self.prediction),
                rehearsal: Some(&rehearsal),
            })
        else {
            return Err(Failure::Rehearsal);
        };
        Ok(Candidate {
            build,
            revision,
            evidence: attestation,
        })
    }
}
