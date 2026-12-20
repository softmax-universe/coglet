//! Protected local human decision. Neither Factory nor replay can issue consent.
use super::*;
use std::sync::OnceLock;
const DOMAIN: &str = "coglet/optimizer/human-approval/v1";

/// Independent issuer pinned by the embedding, never learned from a certificate.
#[derive(Clone, Debug)]
pub struct ApprovalPin {
    pub issuer: VerifyingKey,
}
/// Exact original-live challenge for a human decision; not a wire request.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDecision {
    pub challenge: String,
    pub scope: BuildScope,
    pub caller: PromotionCaller,
    pub evaluation_sha256: String,
    pub proposal_sha256: String,
    pub proposal_request_id: String,
    pub approval_ref: String,
    pub epoch: u64,
    pub expires_at_ms: u64,
}
/// Invoke only in an independently protected human decision service. Possession
/// of the Factory key or completion of native replay never authorizes this call.
pub fn sign_approval(key: &SigningKey, decision: ApprovalDecision) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&Signed {
        signature: hex::encode(key.sign(&preimage(DOMAIN, &decision)?).to_bytes()),
        statement: decision,
    })?)
}
pub(super) struct ApprovalState {
    challenge: String,
    issuer: Option<VerifyingKey>,
    decision: OnceLock<ApprovalDecision>,
    committed: AtomicBool,
    deadline: AtomicU64,
}
impl ApprovalState {
    pub(super) fn new(issuer: Option<VerifyingKey>, deadline: u64) -> Self {
        Self {
            challenge: hex::encode(iroh::SecretKey::generate().to_bytes()),
            issuer,
            decision: OnceLock::new(),
            committed: AtomicBool::new(false),
            deadline: AtomicU64::new(deadline),
        }
    }
    pub(super) fn deadline(&self) -> u64 {
        // A published but not yet durably audited decision is NEVER live.
        // SQL COMMIT failure may release the writer before returning its error;
        // shared readers must still deny throughout that failure window.
        if self.decision.get().is_some() && !self.committed.load(Ordering::SeqCst) {
            return 0;
        }
        self.deadline.load(Ordering::SeqCst)
    }
    pub(super) fn decision(&self) -> Option<&ApprovalDecision> {
        self.decision.get()
    }
}
impl OperatorAuthority {
    /// Returns a statement for independent human inspection and signing, NOT
    /// consent. The unpredictable challenge belongs only to this live evaluation.
    pub fn approval_challenge(
        &self,
        proposal: &Value,
        expires_at_ms: u64,
    ) -> Result<ApprovalDecision> {
        let now = self.current()?;
        if self.approval.issuer.is_none()
            || self.approval.decision.get().is_some()
            || expires_at_ms <= now
            || expires_at_ms > self.approval.deadline()
            || proposal["op"] != "propose"
            || proposal["coglet"] != self.build.scope.coglet
            || proposal["candidate"] != self.build.scope.candidate
            || proposal["base"] != serde_json::to_value(&self.build.scope.base)?
            || proposal["policy_revision"] != self.build.scope.policy_revision
        {
            return Err(Error::Denied);
        }
        let text = |field: &str| {
            proposal[field]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or(Error::Denied)
        };
        Ok(ApprovalDecision {
            challenge: self.approval.challenge.clone(),
            scope: self.build.scope.clone(),
            caller: PromotionCaller {
                actor: self.pin.actor.clone(),
                ticket: self.pin.ticket.clone(),
            },
            evaluation_sha256: hash(
                &coglet_proto::wire::encode(&serde_json::to_value(
                    self.reports().collect::<Vec<_>>(),
                )?)
                .map_err(|_| Error::Denied)?,
            ),
            proposal_sha256: hash(
                &coglet_proto::wire::encode(proposal).map_err(|_| Error::Denied)?,
            ),
            proposal_request_id: text("correlation_id")?,
            approval_ref: text("approval_ref")?,
            epoch: self.pin.epoch,
            expires_at_ms,
        })
    }
    /// Attach once to the ORIGINAL authority and all previously issued installed
    /// qualifications. Never refresh its clock, epoch, manifest, ticket or expiry.
    pub fn attach_approval(
        &self,
        store: &mut Store,
        proposal: &Value,
        certificate: &[u8],
    ) -> Result<()> {
        if !self.epoch.same_store(store) {
            return Err(Error::Denied);
        }
        // Serialize narrowing with the existing actual-key Store writer, never
        // hold it across human/receiver I/O. Revocation uses this same writer.
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.current()?;
        let decision: ApprovalDecision = authenticate(
            certificate,
            self.approval.issuer.as_ref().ok_or(Error::Denied)?,
            DOMAIN,
        )?;
        if decision != self.approval_challenge(proposal, decision.expires_at_ms)? {
            return Err(Error::Denied);
        }
        // Narrow first: concurrent readers can only lose time, never gain it.
        self.approval
            .deadline
            .fetch_min(decision.expires_at_ms, Ordering::SeqCst);
        self.approval
            .decision
            .set(decision)
            .map_err(|_| Error::Denied)?;
        let committed = (|| {
            crate::audit(
                &tx,
                serde_json::json!({"method":"local.optimizer.approval.attach","approval_ref":self.approval.decision().ok_or(Error::Denied)?.approval_ref}),
            )?;
            tx.commit()?;
            self.approval.committed.store(true, Ordering::SeqCst);
            self.current()?;
            Ok(())
        })();
        if committed.is_err() {
            // Publication is irreversible; any failed audited attachment burns
            // this live authority and ALL preissued qualifications permanently.
            self.approval.deadline.store(0, Ordering::SeqCst);
        }
        committed
    }
    pub(super) fn check_proposal(&self, proposal: &Value) -> Result<()> {
        self.current()?;
        let decision = self.approval.decision.get().ok_or(Error::Denied)?;
        if hash(&coglet_proto::wire::encode(proposal).map_err(|_| Error::Denied)?)
            != decision.proposal_sha256
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uncommitted_consent_never_exposes_live_deadline() {
        let state = ApprovalState::new(None, 1000);
        let decision = ApprovalDecision {
            challenge: "original-live".into(),
            scope: BuildScope {
                coglet: "target".into(),
                repo: "repo".into(),
                candidate: "candidate".into(),
                base: Some("base".into()),
                policy_revision: "policy".into(),
                wasm_sha256: "wasm".into(),
                manifest_sha256: "manifest".into(),
                r3_evidence_sha256: "evidence".into(),
            },
            caller: PromotionCaller {
                actor: "human".into(),
                ticket: None,
            },
            evaluation_sha256: "evaluation".into(),
            proposal_sha256: "proposal".into(),
            proposal_request_id: "request".into(),
            approval_ref: "approval".into(),
            epoch: 1,
            expires_at_ms: 200,
        };
        state.deadline.fetch_min(200, Ordering::SeqCst);
        state.decision.set(decision).unwrap();
        assert_eq!(state.deadline(), 0, "audit/COMMIT pending or failed: deny");
        state.committed.store(true, Ordering::SeqCst);
        assert_eq!(
            state.deadline(),
            200,
            "only the committed decision becomes live"
        );
        state.deadline.store(0, Ordering::SeqCst);
        assert_eq!(state.deadline(), 0, "failure burn cannot be refreshed");
    }
}
