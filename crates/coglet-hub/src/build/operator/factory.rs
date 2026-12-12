//! Two-stage trusted-local Factory completion. Never a wire authority import.
use super::*;

mod issuer;
pub use issuer::{FactoryCompletionIssuer, FactoryDeployment};
mod dispatch;
pub use dispatch::LocalFactoryGuest;
#[cfg(feature = "factory-source")]
mod source;
#[cfg(feature = "factory-source")]
pub use source::{FactorySourceDispatcher, FactorySourcePin, FactorySourceRecipe};

/// One burned attempt awaiting exact Factory completion, not a ticket label.
/// No Clone/Deserialize/promotion/installed/signing API; refusal leaves the sole-Store burn.
pub struct PendingFactoryEvaluation {
    authority: OperatorAuthority,
    factory: VerifyingKey,
}
impl Operator {
    /// Evaluate once before Factory signs actual reports; auth/clock/epoch/expiry/burn unchanged.
    pub fn evaluate_pending_factory(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        build: QualifiedBuild,
        suite: NativeReplaySuite,
    ) -> Result<PendingFactoryEvaluation> {
        Ok(PendingFactoryEvaluation {
            authority: self.evaluate_with_factory(
                store,
                peer,
                build,
                suite,
                FactoryStage::Pending,
            )?,
            factory: self.factory,
        })
    }
    /// Fresh native world equivalent of evaluate_pending_factory. Issuer work
    /// occurs outside Store writers, after real independent replay has finished.
    pub fn evaluate_world_pending_factory(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        build: QualifiedBuild,
        suite: NativeWorldSuite,
    ) -> Result<PendingFactoryEvaluation> {
        Ok(PendingFactoryEvaluation {
            authority: self.evaluate_world_with_factory(
                store,
                peer,
                build,
                suite,
                FactoryStage::Pending,
            )?,
            factory: self.factory,
        })
    }
}
impl PendingFactoryEvaluation {
    pub fn reports(&self) -> impl Iterator<Item = &GateReport> {
        self.authority.reports()
    }
    /// Consume the ORIGINAL live evaluated object, never reconstruct from reports.
    /// This authenticates completion, not policy acceptance: Kernel still checks
    /// ticket ceilings, gate status/freshness, approval and full request structure.
    pub fn with_factory_result(
        mut self,
        proposal: &Value,
        signed: &[u8],
    ) -> Result<OperatorAuthority> {
        self.authority.current()?;
        let t: FactoryResult = authenticate(signed, &self.factory, FACTORY_DOMAIN)?;
        self.validate_result(proposal, &t)?;
        self.authority.ticket = Some(t);
        // Keep the same original clock, epoch, fixed expiry and burned attempt.
        self.authority.current()?;
        Ok(self.authority)
    }

    fn validate_result(&self, proposal: &Value, t: &FactoryResult) -> Result<()> {
        self.authority.current()?;
        let a = &self.authority;
        let s = &a.build.scope;
        let fields = [
            "version",
            "correlation_id",
            "op",
            "coglet",
            "candidate",
            "base",
            "expected_generation",
            "policy_revision",
            "gates",
            "approval_ref",
        ];
        let reports = serde_json::to_value(a.reports().collect::<Vec<_>>())?;
        // Do not allow a valid signature over fabricated/foreign report bytes to
        // turn pending evaluation into an authority for another proposal/build.
        // Array order is deliberately exact; the issuer signs these same bytes.
        if a.ticket.is_some()
            || Some(&t.ticket) != a.pin.ticket.as_ref()
            || t.scope != *s
            || t.epoch != a.pin.epoch
            || t.status != "done"
            || proposal
                .as_object()
                .is_none_or(|v| v.keys().any(|k| !fields.contains(&k.as_str())))
            || proposal["version"] != "0.1"
            || proposal["op"] != "propose"
            || proposal["coglet"] != s.coglet
            || proposal["candidate"] != s.candidate
            || proposal.get("base") != Some(&serde_json::to_value(&s.base)?)
            || proposal["policy_revision"] != s.policy_revision
            || proposal["expected_generation"].as_u64().is_none()
            || super::super::checked("correlation-id", &proposal["correlation_id"]).is_err()
            || proposal
                .get("approval_ref")
                .is_some_and(|r| r.as_str().is_none_or(str::is_empty))
            || proposal["gates"] != reports
            || t.proposal_sha256
                != hash(&coglet_proto::wire::encode(proposal).map_err(|_| Error::Invalid)?)
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
