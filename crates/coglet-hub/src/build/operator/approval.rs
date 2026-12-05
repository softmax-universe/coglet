//! Protected human-decision verification for the trusted-local embedding.
//! A Factory flag, operator UID, or approval reference is never human consent.
//! The embedding provisions the human issuer independently of Factory trust.
use super::*;

#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;

const APPROVAL_DOMAIN: &str = "coglet/optimizer/human-approval/v1";
const MAX_APPROVAL_LIFETIME_MS: u64 = 5 * 60 * 1000;

/// Protected configuration, not request-selected trust. The issuer must sign only
/// after independently authenticating the human decision. No UI or network
/// approval endpoint is provided by this library.
#[derive(Clone)]
pub struct HumanApprovalPin {
    key: VerifyingKey,
    max_age_ms: u64,
}
impl HumanApprovalPin {
    pub fn new(key: VerifyingKey, max_age_ms: u64) -> Result<Self> {
        if max_age_ms == 0 || max_age_ms > MAX_APPROVAL_LIFETIME_MS {
            return Err(Error::Invalid);
        }
        Ok(Self { key, max_age_ms })
    }
}

/// Local signed decision, not a wire/schema extension. It binds the original
/// propose correlation ID (promote reloads that exact retained proposal), not a
/// later promote ID. This is not a signature over every proposal byte.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanApproval {
    pub actor: String,
    pub ticket: Option<TicketLink>,
    pub scope: BuildScope,
    pub proposal_request_id: String,
    pub approval_ref: String,
    pub evidence_ref: String,
    pub authority_id: String,
    /// Fresh public challenge of the ORIGINAL live evaluated authority. Prevents
    /// certificate replay into a different Store/Operator with equal labels.
    pub authority_instance: String,
    pub epoch: u64,
    /// Both timestamps use the ORIGINAL Operator's trusted observation domain.
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// For the independently trusted human issuer only; possessing a Factory result
/// signing key must not qualify a human decision. Verification pins another key
/// explicitly and never accepts a key embedded in this statement.
pub fn sign_human_approval(key: &SigningKey, approval: HumanApproval) -> Result<Vec<u8>> {
    let signature = hex::encode(key.sign(&preimage(APPROVAL_DOMAIN, &approval)?).to_bytes());
    Ok(serde_json::to_vec(&Signed {
        statement: approval,
        signature,
    })?)
}

impl Operator {
    /// Protected embedding setup before evaluation. No default approval trust,
    /// key discovery, authority rotation, clock reset or additional Store exists.
    pub fn with_human_approval_pin(mut self, pin: HumanApprovalPin) -> Result<Self> {
        if self.approval_pin.is_some() || pin.key == self.factory {
            return Err(Error::Denied);
        }
        self.approval_pin = Some(pin);
        Ok(self)
    }
}
impl OperatorAuthority {
    /// Public issuer challenge, never a bearer permission or recovery token.
    pub fn human_approval_challenge(&self) -> &str {
        &self.approval_challenge
    }

    /// Attach one immutable decision to the original evaluated authority. Failure
    /// does not rerun evaluation; the durable candidate attempt remains burned.
    pub fn with_human_approval(mut self, signed: &[u8]) -> Result<Self> {
        if self.approval.is_some() || self.report.status != "passed" {
            return Err(Error::Denied);
        }
        let pin = self.approval_pin.as_ref().ok_or(Error::Denied)?;
        let approval: HumanApproval = authenticate(signed, &pin.key, APPROVAL_DOMAIN)?;
        let now = self.current()?;
        let lifetime = approval
            .expires_at_ms
            .checked_sub(approval.issued_at_ms)
            .ok_or(Error::Denied)?;
        super::super::checked(
            "correlation-id",
            &serde_json::json!(approval.proposal_request_id),
        )?;
        if approval.approval_ref.is_empty()
            || approval.approval_ref.len() > 256
            || !approval.approval_ref.is_ascii()
            || approval.actor != self.pin.actor
            || approval.ticket != self.pin.ticket
            || approval.scope != self.build.scope
            || approval.evidence_ref != self.report.evidence_ref
            || approval.authority_id != self.epoch.id
            || approval.authority_instance != self.approval_challenge
            || approval.epoch != self.pin.epoch
            || approval.issued_at_ms < self.report.checked_at_ms
            || approval.issued_at_ms > now
            || now >= approval.expires_at_ms
            || approval.expires_at_ms > self.pin.expires_at_ms
            || lifetime == 0
            || lifetime > pin.max_age_ms
        {
            return Err(Error::Denied);
        }
        // All previously qualified candidates share this deadline too. A signer
        // derived before attachment must not retain the longer operator expiry.
        self.approval_deadline
            .fetch_min(approval.expires_at_ms, Ordering::SeqCst);
        self.approval = Some(approval);
        // Recheck the same clock/epoch after verification, including the narrower
        // approval deadline. Never extend validity by attaching a late decision.
        self.current()?;
        Ok(self)
    }

    pub(super) fn verify_approval(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        request: &str,
        reference: &str,
    ) -> Result<()> {
        self.binding(binding, false)?;
        self.authorize(caller, &binding.coglet, "propose")?;
        let approval = self.approval.as_ref().ok_or(Error::Denied)?;
        if approval.actor != caller.actor
            || approval.ticket != caller.ticket
            || approval.proposal_request_id != request
            || approval.approval_ref != reference
        {
            return Err(Error::Denied);
        }
        self.current()?;
        Ok(())
    }
}
