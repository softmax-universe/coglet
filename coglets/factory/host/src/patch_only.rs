//! Authenticated engineering tickets -> unsigned simulation-tested Candidates; no live authority.
pub use coglet_hub::build::operator::{NativeWorldSuite, WorldCase, WorldDeployment};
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

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Unauthorized,
    Invalid,
    Conflict,
    Full,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Build,
    Simulation,
    Rejected,
}
pub struct Candidate {
    build: Build,
    pub revision: String,
    pub evidence: serde_json::Value,
}
impl Candidate {
    pub fn compiled(&self) -> &Build {
        &self.build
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
/// Bounded session: embedding reconciles original tickets before restart, never retry-to-green.
pub struct PatchOnly {
    owner: String,
    target: String,
    base: String,
    builder: Builder,
    request: BuildRequest,
    simulation: NativeWorldSuite,
    results: BTreeMap<String, (Submission, TicketResult)>,
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl PatchOnly {
    /// Protected build/simulator configuration only; run on a bounded blocking worker.
    pub fn new(
        owner: String,
        base: String,
        target: Target,
        profile: Profile,
        request: BuildRequest,
        simulation: NativeWorldSuite,
    ) -> Result<Self, Refusal> {
        if owner.is_empty() || owner.len() > 1024 || !hex(&base, 64) {
            return Err(Refusal::Invalid);
        }
        Ok(Self {
            owner,
            base,
            target: target.coglet.clone(),
            builder: Builder::new(target, profile).map_err(|_| Refusal::Invalid)?,
            request,
            simulation,
            results: BTreeMap::new(),
        })
    }
    /// `source` is authenticated transport metadata. Goal prose grants no effects.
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
        if method != "ticket.submit" {
            return Err(Refusal::Invalid);
        }
        let s: Submission = serde_json::from_slice(payload).map_err(|_| Refusal::Invalid)?;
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
        Ok(&self.results[&s.ticket].1)
    }
    fn build_and_test(&self) -> Result<Candidate, Failure> {
        let build = self
            .builder
            .compile(&self.request)
            .map_err(|_| Failure::Build)?;
        let revision = build.code_revision().map_err(|_| Failure::Build)?;
        let evidence = self
            .simulation
            .test_candidate(&build)
            .map_err(|_| Failure::Simulation)?;
        if evidence["result"]["passed"] != true {
            return Err(Failure::Rejected);
        }
        Ok(Candidate {
            build,
            revision,
            evidence,
        })
    }
}
